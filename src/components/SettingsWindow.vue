<script setup lang="ts">
/**
 * Standalone settings window (root component of settings.html). Styled after
 * macOS System Settings (archived settings-native prototype): left sidebar
 * (colored rounded-square icons + system-accent selection state) + right
 * content column (52px title toolbar, separator line appears after
 * scrolling) + native grouped form (white rounded groups, in-row "label
 * left, control right", section titles outside groups, footnote text below).
 * All data is fetched over Tauri commands (zero sharing with the main
 * window — the separate webview is an isolated JS context; language
 * switching follows both ways via the locale-changed event).
 *
 * **Platform extensibility (only the macOS style exists today, but it must
 * not be welded shut)**: platform differences converge on the root
 * element's `data-os` attribute + a little CSS inside the component — macOS
 * uses the Overlay title bar (a 48px strip atop the sidebar yielding to the
 * traffic lights; tauri.conf sets trafficLightPosition y=24); Windows later
 * only needs: drop the overlay trio from tauri.conf (native title bar) +
 * adjust spacing in the `[data-os="win"]` branch, with zero changes to
 * component structure or semantics. Never hardcode macOS-specific elements
 * in the template (like a fixed 80px spacer).
 */
import {
  Check,
  ChevronsUpDown,
  CircleCheck,
  CircleX,
  Copy,
  Eye,
  EyeOff,
  Plug,
  SlidersVertical,
  Terminal,
  Wifi,
  X,
} from "@lucide/vue"
import { getCurrentWindow } from "@tauri-apps/api/window"
import { writeText } from "@tauri-apps/plugin-clipboard-manager"
import { computed, onBeforeUnmount, onMounted, ref, watch } from "vue"
import SegGroup from "@/components/SegGroup.vue"
import {
  api,
  type NetworkSettings,
  type ProxyMode,
  type ProxyTestResult,
  type TerminalApp,
} from "@/lib/commands"
import { type Locale, locale, setLocale, t, tError } from "@/lib/i18n"
import type { McpInfo } from "@/lib/types"

type Pane = "general" | "terminal" | "network" | "ai"

// Pane icons map by semantics (System Settings style colored rounded
// squares): general=sliders (gray), terminal=terminal frame (graphite),
// network=Wi-Fi (blue), MCP access=plug (orange) — gradient values come
// from the archived settings-native prototype; the icon type is anchored
// on SlidersVertical (the other icons are only used in the template/PANES
// data, so anchoring there avoids the "type-only usage" misjudgment)
const PANES: {
  id: Pane
  icon: typeof SlidersVertical
  tile: string
  label: () => string
}[] = [
  {
    id: "general",
    icon: SlidersVertical,
    label: () => t("settings.paneGeneral"),
    tile: "linear-gradient(#a0a0a6,#85858b)",
  },
  {
    id: "terminal",
    icon: Terminal,
    label: () => t("settings.paneTerminal"),
    tile: "linear-gradient(#4a4a4d,#2c2c2e)",
  },
  {
    id: "network",
    icon: Wifi,
    label: () => t("settings.paneNetwork"),
    tile: "linear-gradient(#3b9bff,#0a6cff)",
  },
  {
    id: "ai",
    icon: Plug,
    label: () => t("settings.paneAi"),
    tile: "linear-gradient(#ffad33,#ff8a00)",
  },
]

const activePane = ref<Pane>("general")

/** Pane title (shared by the toolbar h1 and main's aria-label) */
const paneTitle = computed(() => PANES.find((p) => p.id === activePane.value)?.label() ?? "")

/** Platform flag (Windows extension point): the single source of truth; CSS
 *  branches on [data-os]. WKWebView's UA always carries a platform token
 *  (Macintosh/Windows), and the platform field covers unknown environments
 *  (happy-dom in unit tests) — landing in the win branch only loses the
 *  sidebar's top yielding strip, no functional semantics are affected */
const os = /mac/i.test(navigator.userAgent) || /mac/i.test(navigator.platform) ? "mac" : "win"

// Window title follows the locale (shown in the native title bar/task
// manager/⌘Tab switcher; in non-Tauri environments — unit tests/direct
// browser open — getCurrentWindow throws synchronously, so a try guard is
// required)
function syncWindowTitle(): void {
  try {
    void getCurrentWindow()
      .setTitle(t("settings.title"))
      .catch(() => {})
  } catch {
    /* __TAURI_INTERNALS__ missing */
  }
}
watch(
  () => locale.value,
  () => syncWindowTitle(),
  { immediate: true },
)

// Content scroll: the title toolbar grows a bottom separator (native scroll-edge behavior)
const scrollEl = ref<HTMLElement | null>(null)
const scrolled = ref(false)
function onScroll(): void {
  scrolled.value = (scrollEl.value?.scrollTop ?? 0) > 4
}
watch(activePane, () => {
  // Switching panes returns to top: the separator state resets with it (the next frame's scroll event corrects naturally)
  if (scrollEl.value) scrollEl.value.scrollTop = 0
  scrolled.value = false
})

// ---------- General: language ----------
const LOCALE_OPTIONS: { value: Locale; label: string }[] = [
  { value: "en", label: "English" },
  { value: "zh", label: "中文" },
]
const localeModel = computed({
  get: () => locale.value,
  set: (v) => setLocale(v),
})

// ---------- Terminal ----------
const terminals = ref<TerminalApp[]>([])
const terminalModel = ref("")

onMounted(async () => {
  try {
    const list = await api.terminalList()
    terminals.value = list.apps
    terminalModel.value = list.current
  } catch (e) {
    console.error("failed to load terminal list", e)
  }
})

async function onTerminalChange() {
  try {
    await api.terminalSetDefault(terminalModel.value)
  } catch (e) {
    console.error("failed to set default terminal", e)
  }
}

// ---------- Network: proxy / bypass / services (lazy — settings are fetched only when the pane activates) ----------
type ProxyKind = "auto" | "direct" | "custom"

const network = ref<NetworkSettings | null>(null)
const proxyKind = ref<ProxyKind>("auto")
const customUrl = ref("")
const urlBad = ref(false)
const bypassModel = ref<string[]>([])
const bypassInput = ref("")
const svcModel = ref(false)
const runningCount = ref(0)
/** The mode currently persisted on disk (persistNetwork's fallback while a
 *  custom URL awaits validation): when the address hasn't been submitted,
 *  the other fields (bypass/toggle) still save while the mode keeps its
 *  last saved value — otherwise sending a pending-invalid Custom would be
 *  rejected wholesale by Rust's address validation and the other fields'
 *  saves would all be lost */
const savedMode = ref<ProxyMode>({ mode: "auto" })
/** Post-change restart hint: null=none; need=a restart is required to apply
 *  the new config; keep=the toggle was turned off and running services keep
 *  the old proxy environment until restarted */
const noteKind = ref<"need" | "keep" | null>(null)
const testing = ref(false)
const testRes = ref<ProxyTestResult | null>(null)

const PROXY_KINDS = computed(() => [
  { value: "auto" as const, label: t("settings.proxyAuto") },
  { value: "direct" as const, label: t("settings.proxyDirect") },
  { value: "custom" as const, label: t("settings.proxyCustom") },
])

async function loadNetwork() {
  try {
    const s = await api.networkSettings()
    network.value = s
    proxyKind.value = s.config.mode
    // config.mode is a literal union (the NetworkConfig intersection shape); construct the on-disk mode object explicitly
    savedMode.value =
      s.config.mode === "custom" ? { mode: "custom", url: s.config.url } : { mode: s.config.mode }
    if (s.config.mode === "custom") customUrl.value = s.config.url
    bypassModel.value = [...s.config.bypass]
    svcModel.value = s.config.pass_to_services
    noteKind.value = null
  } catch (e) {
    console.error("failed to load network settings", e)
  }
  // Running service count (restart hint and button copy); a read failure counts as 0 (the hint doesn't appear)
  try {
    const projects = await api.listProjects()
    runningCount.value = projects.filter((p) => p.state.status === "running").length
  } catch {
    runningCount.value = 0
  }
}

// Load on pane activation (not in onMounted: visitors of other panes don't pay for this command)
watch(activePane, (pane) => {
  if (pane === "network") void loadNetwork()
})

/** URL → display host:port (strips the scheme and trailing slash) */
function hostOf(url: string): string {
  return url.replace(/^[a-z0-9]+:\/\//i, "").replace(/\/$/, "")
}
const isValidProxyUrl = (v: string) => /^(https?|socks4|socks5h?):\/\//.test(v.trim())

/** Locally derived status line (no server round-trip: mode switches reflect
 *  immediately, no resolution wait). Dot semantics: blue=proxy active,
 *  gray=direct, amber=custom with no committed address */
const statusInfo = computed(() => {
  const kind = proxyKind.value
  if (kind === "direct") {
    return { dot: "", main: t("settings.noProxy"), small: t("settings.directConn") }
  }
  if (kind === "custom") {
    if (isValidProxyUrl(customUrl.value)) {
      return {
        dot: "g",
        main: t("settings.statusUsing", { host: hostOf(customUrl.value.trim()) }),
        small: t("settings.fromCustom"),
      }
    }
    return { dot: "a", main: t("settings.noProxyYet"), small: t("settings.directUntilSave") }
  }
  const host = network.value?.auto_shell ?? network.value?.auto_system
  if (host) {
    const from = network.value?.auto_shell ? t("settings.fromShell") : t("settings.fromSystem")
    return { dot: "g", main: t("settings.statusUsing", { host: hostOf(host) }), small: from }
  }
  return { dot: "", main: t("settings.noProxy"), small: t("settings.directConn") }
})

/** Footnote under the group: switches with mode/input state */
const proxyFooter = computed(() => {
  if (proxyKind.value === "auto") return { err: false, text: t("settings.proxyFtAuto") }
  if (proxyKind.value === "direct") return { err: false, text: t("settings.proxyFtDirect") }
  if (urlBad.value) return { err: true, text: t("settings.addrIncomplete") }
  return { err: false, text: t("settings.proxyFtHelp") }
})

/** Persist the current local state (mode/bypass/service toggle all land on
 *  disk; flat shape see NetworkConfig). When the custom address isn't
 *  submitted (empty/malformed) the mode keeps its on-disk value — the other
 *  half of the "empty address never persists" contract; bypass/toggle saves
 *  must not be rejected along with address validation */
async function persistNetwork() {
  const mode =
    proxyKind.value === "custom"
      ? isValidProxyUrl(customUrl.value)
        ? { mode: "custom" as const, url: customUrl.value.trim() }
        : savedMode.value
      : { mode: proxyKind.value }
  const config = {
    ...mode,
    bypass: [...bypassModel.value],
    pass_to_services: svcModel.value,
  }
  try {
    await api.networkSet(config)
    savedMode.value = mode
  } catch (e) {
    showToast(tError(e))
  }
}

/** Post-change restart hint: service toggle on (the change carries into the next launch) → "restart required" */
function markProxyChanged() {
  testRes.value = null
  noteKind.value = svcModel.value && runningCount.value > 0 ? "need" : null
}

async function onProxyKindChange(next: ProxyKind) {
  if (proxyKind.value === next) return
  proxyKind.value = next
  urlBad.value = false
  // An empty custom address isn't persisted yet (Rust validation would reject it); it saves together with the address submission
  if (next !== "custom" || isValidProxyUrl(customUrl.value)) {
    await persistNetwork()
  }
  markProxyChanged()
}

/** Custom address submission (Enter/blur): empty=clears local state without persisting; malformed=red border + error explanation */
async function saveCustomUrl() {
  const v = customUrl.value.trim()
  if (!v) {
    urlBad.value = false
    return
  }
  if (!isValidProxyUrl(v)) {
    urlBad.value = true
    return
  }
  urlBad.value = false
  await persistNetwork()
  markProxyChanged()
}

const testDisabled = computed(
  () => testing.value || (proxyKind.value === "custom" && !isValidProxyUrl(customUrl.value)),
)

async function runTest() {
  if (testDisabled.value) return
  const candidate =
    proxyKind.value === "custom"
      ? { mode: "custom" as const, url: customUrl.value.trim() }
      : { mode: proxyKind.value }
  testing.value = true
  testRes.value = null
  try {
    testRes.value = await api.networkTestProxy(candidate)
  } catch (e) {
    testRes.value = { ok: false, elapsed_ms: 0, detail: tError(e) }
  } finally {
    testing.value = false
  }
}

const testHost = computed(() => {
  if (proxyKind.value === "custom") return hostOf(customUrl.value.trim())
  return hostOf(network.value?.auto_shell ?? network.value?.auto_system ?? "")
})

// ---------- Bypass list (tag editor; the localhost trio is always engine-appended, shown read-only) ----------
const LOCKED_BYPASS = ["localhost", "127.0.0.1", "::1"]

async function addBypass() {
  const v = bypassInput.value.trim().replace(/,$/, "")
  if (!v || /\s/.test(v)) return
  if (bypassModel.value.includes(v) || LOCKED_BYPASS.includes(v)) {
    bypassInput.value = ""
    return
  }
  bypassModel.value.push(v)
  bypassInput.value = ""
  await persistNetwork()
  markProxyChanged()
}

async function removeBypass(i: number) {
  bypassModel.value.splice(i, 1)
  await persistNetwork()
  markProxyChanged()
}

async function onBypassBackspace() {
  if (bypassInput.value === "" && bypassModel.value.length > 0) {
    bypassModel.value.pop()
    await persistNetwork()
    markProxyChanged()
  }
}

// ---------- Service toggle + batch restart ----------
async function onSvcToggle() {
  svcModel.value = !svcModel.value
  await persistNetwork()
  // The toggle's own semantics: on=carried into the next launch (restart
  // required to apply); off=running services keep the old proxy environment
  // until restarted — both hints only matter while services are running
  noteKind.value = runningCount.value > 0 ? (svcModel.value ? "need" : "keep") : null
}

async function restartRunning() {
  const n = runningCount.value
  noteKind.value = null
  showToast(t("settings.restartingN", { n }))
  try {
    await api.networkRestartRunning()
  } catch (e) {
    showToast(tError(e))
  }
}

// ---------- In-place toast (the settings window has no global toast channel; bottom pill as in the prototype) ----------
const toastText = ref("")
const toastOn = ref(false)
let toastTimer: ReturnType<typeof setTimeout> | null = null
function showToast(text: string) {
  toastText.value = text
  toastOn.value = true
  if (toastTimer) clearTimeout(toastTimer)
  toastTimer = setTimeout(() => (toastOn.value = false), 1800)
}

// ---------- AI access: MCP info + integration config ----------
const info = ref<McpInfo | null>(null)
const loadError = ref<string | null>(null)

onMounted(async () => {
  try {
    info.value = await api.mcpInfo()
  } catch (e) {
    loadError.value = tError(e)
  }
})

// Token masked by default; the eye toggles the full text
const tokenVisible = ref(false)
const tokenDisplay = computed(() => {
  const tok = info.value?.token ?? ""
  if (tokenVisible.value) return tok
  return tok.length > 12 ? `${tok.slice(0, 6)}…${tok.slice(-4)}` : tok
})

// Integration snippets: only three representative Agent config forms —
// Claude Code (CLI add command), Codex (TOML), the rest via JSON
// mcpServers (Cursor as the representative); individual Agents aren't
// enumerated one by one (stdio is currently provided; HTTP is not yet)
type SnippetApp = "claude" | "codex" | "cursor"
const snippetApp = ref<SnippetApp>("claude")
const SNIPPET_APPS: { value: SnippetApp; label: string }[] = [
  { value: "claude", label: "Claude Code" },
  { value: "codex", label: "Codex" },
  { value: "cursor", label: "Cursor" },
]

const snippet = computed(() => {
  const { port = 19858, bin_path = "" } = info.value ?? {}
  const portEnvToml =
    port === 19858 ? "" : `\n\n[mcp_servers.noterm.env]\nNOTERM_API_PORT = "${port}"`
  const serverJson = { command: bin_path, env: { NOTERM_API_PORT: String(port) } }
  switch (snippetApp.value) {
    case "claude": {
      const portFlag = port === 19858 ? "" : ` --env NOTERM_API_PORT=${port}`
      // bin_path can contain spaces (e.g. ~/Library/Application Support/...)
      // — the shell form must wrap it in quotes, otherwise claude mcp add
      // splits the path into multiple arguments; the quotes in the
      // toml/json forms stand on their own, leave them alone
      return `claude mcp add noterm${portFlag} -- "${bin_path}"`
    }
    case "codex":
      return `[mcp_servers.noterm]\ncommand = "${bin_path}"${portEnvToml}`
    case "cursor":
      return JSON.stringify({ mcpServers: { noterm: serverJson } }, null, 2)
  }
})

/** Per-client post-integration note (under the snippet group, switching with the client) */
const snippetFooter = computed(() => {
  if (snippetApp.value === "claude") return t("settings.snipFtClaude")
  if (snippetApp.value === "codex") return t("settings.snipFtCodex")
  return t("settings.snipFtCursor")
})

// Copy feedback lives on the button icon: success turns into a check for
// 1.5s; failure turns into a red X for 2.5s (no toast channel in this
// window — the button is already in view, the in-place change is the
// feedback)
const copiedKey = ref<string | null>(null)
const failedKey = ref<string | null>(null)
let copiedTimer: ReturnType<typeof setTimeout> | null = null
let failedTimer: ReturnType<typeof setTimeout> | null = null

async function copyText(text: string, key: string) {
  try {
    await writeText(text)
    failedKey.value = null
    copiedKey.value = key
    if (copiedTimer) clearTimeout(copiedTimer)
    copiedTimer = setTimeout(() => (copiedKey.value = null), 1500)
  } catch (e) {
    copiedKey.value = null
    failedKey.value = key
    if (failedTimer) clearTimeout(failedTimer)
    failedTimer = setTimeout(() => (failedKey.value = null), 2500)
    console.error("copy failed", e)
  }
}

onBeforeUnmount(() => {
  if (copiedTimer) clearTimeout(copiedTimer)
  if (failedTimer) clearTimeout(failedTimer)
  if (toastTimer) clearTimeout(toastTimer)
})
</script>

<template>
  <div
    :data-os="os"
    class="settings-root flex h-screen w-screen flex-col overflow-hidden bg-app-bg text-ink"
  >
    <div class="flex min-h-0 flex-1">
      <!-- Sidebar (System Settings style): colored rounded-square icons + selected item in system accent fill with white text -->
      <nav
        data-parity="settings-sidebar"
        class="flex w-[200px] shrink-0 flex-col gap-px border-r-[0.5px] border-hairline bg-sidebar-bg p-[10px]"
        :aria-label="t('settings.title')"
      >
        <!-- macOS: traffic-light yielding strip (Overlay title bar, light
             positions live in tauri.conf); Windows with a native title bar
             doesn't render it ([data-os="win"] branch) -->
        <div data-tauri-drag-region class="settings-traffic" aria-hidden="true" />
        <button
          v-for="pane in PANES"
          :key="pane.id"
          type="button"
          class="set-nav focus-ring"
          :class="activePane === pane.id ? 'on' : ''"
          :aria-current="activePane === pane.id ? 'true' : undefined"
          @click="activePane = pane.id"
        >
          <span class="set-nav-tile" :style="{ background: pane.tile }">
            <component :is="pane.icon" class="h-[12px] w-[12px]" aria-hidden="true" />
          </span>
          {{ pane.label() }}
        </button>
      </nav>

      <!-- Content column: 52px title toolbar (separator after scroll) + grouped-form scroll area -->
      <section
        data-parity="settings-content"
        class="flex min-w-0 flex-1 flex-col"
        :aria-label="paneTitle"
      >
        <header
          data-tauri-drag-region
          class="set-tb flex h-[52px] shrink-0 items-center px-[22px]"
          :class="scrolled ? 'scrolled' : ''"
          aria-hidden="true"
        >
          <h1 class="text-[15px] font-semibold text-ink">{{ paneTitle }}</h1>
        </header>
        <div ref="scrollEl" class="min-h-0 flex-1 overflow-y-auto px-5 pb-6" @scroll="onScroll">
          <!-- General -->
          <div v-if="activePane === 'general'" class="mx-auto w-full max-w-[560px] pt-1">
            <div class="set-grp">
              <div class="set-row">
                <span class="set-k" id="locale-label">{{ t("settings.language") }}</span>
                <SegGroup
                  v-model="localeModel"
                  :options="LOCALE_OPTIONS"
                  fill
                  item-class="h-[22px] px-[14px] text-[13px] leading-none"
                  style="width: 200px"
                  :aria-label="t('settings.language')"
                />
              </div>
            </div>
            <p class="set-ft">{{ t("settings.languageFt") }}</p>
          </div>

          <!-- Terminal -->
          <div v-else-if="activePane === 'terminal'" class="mx-auto w-full max-w-[560px] pt-1">
            <div class="set-grp">
              <div class="set-row">
                <label class="set-k" for="terminal-select">{{ t("settings.terminal") }}</label>
                <!-- Same .nt-select as the detail page's auto-restart:
                     borderless at rest, double arrows on a gray pill,
                     whole-control gray on hover; system-hosted menu.
                     .nt-select removes the native appearance — without it
                     two sets of arrows stack -->
                <div class="relative w-fit">
                  <select
                    id="terminal-select"
                    v-model="terminalModel"
                    class="nt-select w-[150px] text-[13px]"
                    :aria-label="t('settings.terminal')"
                    @change="onTerminalChange"
                  >
                    <option v-for="opt in terminals" :key="opt.id" :value="opt.id">
                      {{ opt.name }}
                    </option>
                  </select>
                  <span class="nt-select-pill" aria-hidden="true">
                    <ChevronsUpDown class="h-3 w-3 text-ink-secondary" />
                  </span>
                </div>
              </div>
            </div>
            <p class="set-ft">{{ t("settings.terminalFt") }}</p>
          </div>

          <!-- Network -->
          <div v-else-if="activePane === 'network'" class="mx-auto w-full max-w-[560px] pt-1">
            <!-- Change hint: an in-place "restart N" action strip while services are running -->
            <div v-if="noteKind" class="set-grp set-note mb-3">
              <div class="set-row">
                <span class="set-k">
                  <span class="set-dot a" aria-hidden="true" />
                  {{
                    t(
                      noteKind === "need"
                        ? "settings.noteNeedRestart"
                        : "settings.noteKeepOld",
                      { n: runningCount },
                    )
                  }}
                </span>
                <button type="button" class="set-pb pri focus-ring" @click="restartRunning">
                  {{ t("settings.restartN", { n: runningCount }) }}
                </button>
              </div>
            </div>

            <div class="set-sh">{{ t("settings.proxy") }}</div>
            <div class="set-grp">
              <div class="set-row">
                <span class="set-k" id="proxy-mode-label">{{ t("settings.mode") }}</span>
                <SegGroup
                  :model-value="proxyKind"
                  :options="PROXY_KINDS"
                  fill
                  style="width: 230px"
                  item-class="h-[22px] px-[14px] text-[13px] leading-none"
                  :aria-label="t('settings.mode')"
                  @update:model-value="onProxyKindChange"
                />
              </div>

              <!-- Auto source transparency: two rows each state their detection result, dimmed when unset -->
              <template v-if="proxyKind === 'auto'">
                <div class="set-row" :class="network?.auto_shell ? '' : 'off'">
                  <span class="set-k">{{ t("settings.autoShellRow") }}</span>
                  <span class="set-v">{{
                    network?.auto_shell ? hostOf(network.auto_shell) : t("settings.notSet")
                  }}</span>
                </div>
                <div class="set-row" :class="network?.auto_system ? '' : 'off'">
                  <span class="set-k">{{ t("settings.autoSystemRow") }}</span>
                  <span class="set-v">{{
                    network?.auto_system ? hostOf(network.auto_system) : t("settings.notSet")
                  }}</span>
                </div>
              </template>

              <div v-if="proxyKind === 'custom'" class="set-row">
                <label class="set-k" for="proxy-url">{{ t("settings.address") }}</label>
                <input
                  id="proxy-url"
                  v-model="customUrl"
                  type="text"
                  class="set-fld"
                  :class="urlBad ? 'bad' : ''"
                  :placeholder="t('settings.proxyUrlPlaceholder')"
                  autocomplete="off"
                  spellcheck="false"
                  @keydown.enter.prevent="saveCustomUrl"
                  @blur="saveCustomUrl"
                />
              </div>

              <!-- Status row: color dot + main statement + source small print + test connection -->
              <div class="set-row">
                <span class="set-k">{{ t("settings.status") }}</span>
                <span class="set-v">
                  <span class="set-dot" :class="statusInfo.dot" aria-hidden="true" />
                  {{ statusInfo.main }}
                  <small>{{ statusInfo.small }}</small>
                </span>
                <button
                  type="button"
                  class="set-pb focus-ring"
                  :disabled="testDisabled"
                  :title="testDisabled ? t('settings.enterAddrFirst') : ''"
                  @click="runTest"
                >
                  <span v-if="testing" class="set-spin" aria-hidden="true" />
                  {{ testing ? t("settings.testing") : t("settings.testConn") }}
                </button>
              </div>

              <!-- Test result: expands in place inside the group; any change clears it -->
              <div v-if="testRes" class="set-row rs" :class="testRes.ok ? 'ok' : 'no'" role="status">
                <CircleCheck v-if="testRes.ok" class="h-3.5 w-3.5" aria-hidden="true" />
                <CircleX v-else class="h-3.5 w-3.5" aria-hidden="true" />
                <span class="set-k">
                  {{
                    testRes.ok
                      ? proxyKind === "direct" || !testHost
                        ? t("settings.reachDirect")
                        : t("settings.connVia", { host: testHost })
                      : t("settings.cantReach")
                  }}
                  <small v-if="testRes.ok">{{ t("settings.msAgo", { ms: testRes.elapsed_ms }) }}</small>
                  <small v-else>{{ testRes.detail }}</small>
                </span>
              </div>
            </div>
            <p class="set-ft" :class="proxyFooter.err ? 'err' : ''">{{ proxyFooter.text }}</p>

            <div class="set-sh">{{ t("settings.bypass") }}</div>
            <div class="set-grp">
              <div class="set-row set-tg">
                <span v-for="lock in LOCKED_BYPASS" :key="lock" class="set-tok lock">
                  {{ lock }}
                </span>
                <span v-for="(b, i) in bypassModel" :key="b" class="set-tok">
                  {{ b }}
                  <button
                    type="button"
                    :aria-label="t('settings.bypassRemove', { host: b })"
                    @click="removeBypass(i)"
                  >
                    <X class="h-2.5 w-2.5" aria-hidden="true" />
                  </button>
                </span>
                <input
                  v-model="bypassInput"
                  type="text"
                  class="focus-ring rounded-[6px]"
                  :placeholder="t('settings.bypassAdd')"
                  autocomplete="off"
                  spellcheck="false"
                  :aria-label="t('settings.bypassAdd')"
                  @keydown.enter.prevent="addBypass"
                  @keydown.backspace="onBypassBackspace"
                />
              </div>
            </div>
            <p class="set-ft">{{ t("settings.bypassFt") }}</p>

            <div class="set-sh">{{ t("settings.services") }}</div>
            <div class="set-grp">
              <div class="set-row">
                <span class="set-k" id="svc-label">{{ t("settings.passToServices") }}</span>
                <button
                  type="button"
                  class="set-sw focus-ring"
                  role="switch"
                  :aria-checked="svcModel"
                  aria-labelledby="svc-label"
                  @click="onSvcToggle"
                />
              </div>
            </div>
            <p class="set-ft">{{ t("settings.passFt") }}</p>
          </div>

          <!-- AI access -->
          <div v-else class="mx-auto w-full max-w-[560px] pt-1">
            <div class="set-sh">{{ t("settings.mcpInfo") }}</div>
            <div class="set-grp">
              <p v-if="loadError" class="set-row text-[12px] text-status-error-deep">
                {{ t("settings.loadFailed", { error: loadError }) }}
              </p>
              <template v-else>
                <div class="set-row">
                  <span class="set-k">{{ t("settings.port") }}</span>
                  <span class="set-mv">{{ info ? `127.0.0.1:${info.port}` : "—" }}</span>
                  <button
                    type="button"
                    class="set-ic focus-ring"
                    :disabled="!info"
                    :aria-label="t('settings.copyPort')"
                    @click="copyText(`127.0.0.1:${info?.port}`, 'port')"
                  >
                    <Check v-if="copiedKey === 'port'" class="h-3.5 w-3.5 text-status-running" />
                    <X v-else-if="failedKey === 'port'" class="h-3.5 w-3.5 text-status-error" />
                    <Copy v-else class="h-3.5 w-3.5" />
                  </button>
                </div>
                <div class="set-row">
                  <span class="set-k">{{ t("settings.accessToken") }}</span>
                  <span class="set-mv select-text">{{ tokenDisplay }}</span>
                  <button
                    type="button"
                    class="set-ic focus-ring"
                    :title="tokenVisible ? t('settings.hide') : t('settings.show')"
                    :aria-label="tokenVisible ? t('settings.hide') : t('settings.show')"
                    @click="tokenVisible = !tokenVisible"
                  >
                    <Eye v-if="tokenVisible" class="h-3.5 w-3.5" />
                    <EyeOff v-else class="h-3.5 w-3.5" />
                  </button>
                  <button
                    type="button"
                    class="set-ic focus-ring"
                    :aria-label="t('settings.copyToken')"
                    @click="copyText(info?.token ?? '', 'token')"
                  >
                    <Check v-if="copiedKey === 'token'" class="h-3.5 w-3.5 text-status-running" />
                    <X v-else-if="failedKey === 'token'" class="h-3.5 w-3.5 text-status-error" />
                    <Copy v-else class="h-3.5 w-3.5" />
                  </button>
                </div>
              </template>
            </div>
            <p class="set-ft">{{ t("settings.mcpFt") }}</p>

            <div class="set-sh">{{ t("settings.integration") }}</div>
            <div class="set-grp">
              <!-- When bin_ready=false (staging not in place, e.g. dev
                   without a built mcp), don't hand out a fake path — a
                   human-readable hint replaces the snippet area -->
              <p v-if="info && !info.bin_ready" class="set-row text-[12px] leading-relaxed text-ink-muted">
                {{ t("settings.mcpBinPending") }}
              </p>
              <template v-else>
                <div class="set-row">
                  <span class="set-k" id="snippet-client-label">{{ t("settings.client") }}</span>
                  <SegGroup
                    v-model="snippetApp"
                    :options="SNIPPET_APPS"
                    item-class="h-[22px] px-[14px] text-[13px] leading-none whitespace-nowrap"
                    :aria-label="t('settings.client')"
                  />
                </div>
                <div class="set-row set-code relative">
                  <!-- pr-10 yields to the copy button floating at the top
                       right: when a long path wraps to the tail of the first
                       line it must not slip under the button (overlap
                       verified on a real 720px window) -->
                  <pre class="flex-1 overflow-x-hidden pr-10 font-mono text-[12px] leading-relaxed break-all whitespace-pre-wrap text-ink select-text">{{ snippet }}</pre>
                  <button
                    type="button"
                    class="set-ic focus-ring absolute top-2.5 right-2.5"
                    :aria-label="t('settings.copySnippet')"
                    @click="copyText(snippet ?? '', 'snippet')"
                  >
                    <Check v-if="copiedKey === 'snippet'" class="h-3.5 w-3.5 text-status-running" />
                    <X v-else-if="failedKey === 'snippet'" class="h-3.5 w-3.5 text-status-error" />
                    <Copy v-else class="h-3.5 w-3.5" />
                  </button>
                </div>
              </template>
            </div>
            <p class="set-ft">{{ snippetFooter }}</p>
          </div>
        </div>
      </section>
    </div>

    <!-- In-place toast (bottom pill as in the prototype) -->
    <div class="set-toast" :class="toastOn ? 'on' : ''" role="status">{{ toastText }}</div>
  </div>
</template>

<style scoped>
/* ===== Theme-dependent native-feel variables (group ring/separator/focus ring/button base) ===== */
.settings-root {
  --set-ring: 0 0 0 0.5px rgba(0, 0, 0, 0.06), 0 1px 2px rgba(0, 0, 0, 0.03);
  --set-btn-ring: 0 0 0 0.5px rgba(0, 0, 0, 0.18), 0 1px 1px rgba(0, 0, 0, 0.08);
  --set-sep: rgba(0, 0, 0, 0.07);
  --set-hover: rgba(0, 0, 0, 0.05);
  --set-focus-ring: rgba(0, 122, 255, 0.4);
  --set-fld-border: rgba(0, 0, 0, 0.14);
  --set-press: #ececec;
  --set-token: rgba(0, 0, 0, 0.06);
  --set-switch-track: rgba(0, 0, 0, 0.16);
}
@media (prefers-color-scheme: dark) {
  .settings-root {
    --set-ring: 0 0 0 0.5px rgba(255, 255, 255, 0.08), 0 1px 2px rgba(0, 0, 0, 0.3);
    --set-btn-ring: 0 0 0 0.5px rgba(255, 255, 255, 0.16), 0 1px 1px rgba(0, 0, 0, 0.3);
    --set-sep: rgba(255, 255, 255, 0.09);
    --set-hover: rgba(255, 255, 255, 0.06);
    --set-focus-ring: rgba(10, 132, 255, 0.45);
    --set-fld-border: rgba(255, 255, 255, 0.18);
    --set-press: #3a3a3c;
    --set-token: rgba(255, 255, 255, 0.1);
    --set-switch-track: rgba(255, 255, 255, 0.22);
  }
}

/* ===== Sidebar navigation: System Settings style colored square icons + accent selection ===== */
.settings-traffic {
  display: none;
}
[data-os="mac"] .settings-traffic {
  display: block;
  height: 48px;
}
.set-nav {
  display: flex;
  align-items: center;
  gap: 8px;
  height: 30px;
  padding: 0 8px;
  border: 0;
  border-radius: 8px;
  background: none;
  text-align: left;
  font-size: 13px;
  color: inherit;
  transition: background-color 0.15s var(--nt-ease, cubic-bezier(0.2, 0.8, 0.2, 1));
}
.set-nav:hover {
  background: var(--set-hover);
}
.set-nav.on {
  background: var(--nt-accent);
  color: #fff;
  font-weight: 500;
}
.set-nav-tile {
  position: relative;
  width: 22px;
  height: 22px;
  flex-shrink: 0;
  border-radius: 6px;
  color: #fff;
  box-shadow: inset 0 0 0 0.5px rgba(0, 0, 0, 0.12);
}
/* Icon absolutely positioned + four-way inset:0 + margin:auto — pure
   geometric centering. WKWebView's flex line box has engine ambiguity
   centering svg children (the icon sits high on device, centered in
   Chromium); inset/margin math doesn't depend on line-box semantics, both
   engines agree. Size is 12px: the gap inside a 22px square is a whole 5px
   — 13px would produce a 4.5px half-pixel gap, and WebKit at DPR=2 snaps
   half-pixel positions asymmetrically (measured ~0.5 logical px low on
   device, see the pixel-level edge measurement); meanwhile lucide's 2/24
   stroke at 12px is exactly 1 whole logical px, keeping the stroke free of
   subpixel blur too */
.set-nav-tile :is(svg, .lucide) {
  position: absolute;
  inset: 0;
  margin: auto;
  width: 12px;
  height: 12px;
}

/* ===== Content column: title toolbar (separator after scroll) ===== */
.set-tb {
  transition: box-shadow 0.2s var(--nt-ease, cubic-bezier(0.2, 0.8, 0.2, 1));
}
.set-tb.scrolled {
  box-shadow: 0 1px 0 var(--set-sep);
}

/* ===== Grouped form: white rounded groups, in-row label left control right, separators between rows ===== */
.set-sh {
  margin: 20px 14px 6px;
  font-size: 12px;
  font-weight: 600;
  color: var(--nt-ink-secondary);
}
.set-grp {
  position: relative;
  border-radius: 12px;
  background: var(--nt-bg-card);
  box-shadow: var(--set-ring);
}
.set-row {
  position: relative;
  display: flex;
  min-height: 40px;
  align-items: center;
  gap: 12px;
  padding: 8px 14px;
}
.set-row + .set-row::before {
  content: "";
  position: absolute;
  top: 0;
  right: 0;
  left: 14px;
  height: 1px;
  background: var(--set-sep);
}
.set-k {
  flex: 1;
  font-size: 13px;
}
.set-v {
  color: var(--nt-ink-secondary);
  text-align: right;
  font-size: 13px;
}
.set-v small {
  display: block;
  font-size: 11px;
  color: var(--nt-ink-muted);
}
.set-row.off .set-k,
.set-row.off .set-v {
  color: rgba(0, 0, 0, 0.4);
}
@media (prefers-color-scheme: dark) {
  .set-row.off .set-k,
  .set-row.off .set-v {
    color: rgba(255, 255, 255, 0.4);
  }
}
.set-ft {
  margin: 6px 14px 0;
  font-size: 12px;
  line-height: 1.4;
  color: var(--nt-ink-secondary);
}
.set-ft.err {
  color: var(--nt-status-error-deep);
}
.set-note {
  margin-bottom: 4px;
  box-shadow:
    var(--set-ring),
    0 0 0 2px rgba(255, 149, 0, 0.18);
}

/* ===== Status dot ===== */
.set-dot {
  display: inline-block;
  width: 8px;
  height: 8px;
  margin-right: 6px;
  vertical-align: 1px;
  border-radius: 50%;
  background: rgba(0, 0, 0, 0.3);
}
@media (prefers-color-scheme: dark) {
  .set-dot {
    background: rgba(255, 255, 255, 0.3);
  }
}
.set-dot.g {
  background: var(--nt-accent);
}
.set-dot.a {
  background: #ff9500;
}

/* ===== In-group text field (custom proxy address): borderless right-aligned, lifts on focus ===== */
.set-fld {
  width: 270px;
  height: 26px;
  margin-right: -8px;
  border: 1px solid transparent;
  border-radius: 6px;
  background: transparent;
  padding: 0 8px;
  text-align: right;
  font-size: 13px;
  color: var(--nt-ink);
  transition:
    background-color 0.15s var(--nt-ease, cubic-bezier(0.2, 0.8, 0.2, 1)),
    border-color 0.15s var(--nt-ease, cubic-bezier(0.2, 0.8, 0.2, 1)),
    box-shadow 0.15s var(--nt-ease, cubic-bezier(0.2, 0.8, 0.2, 1));
}
.set-fld::placeholder {
  color: rgba(0, 0, 0, 0.3);
}
@media (prefers-color-scheme: dark) {
  .set-fld::placeholder {
    color: rgba(255, 255, 255, 0.3);
  }
}
.set-fld:focus {
  outline: none;
  background: var(--nt-bg-card);
  border-color: var(--set-fld-border);
  box-shadow: 0 0 0 3.5px var(--set-focus-ring);
}
.set-fld.bad {
  border-color: var(--nt-status-error);
  color: var(--nt-status-error-deep);
}

/* ===== Native push button (test connection / restart N services) ===== */
.set-pb {
  display: inline-flex;
  height: 22px;
  flex-shrink: 0;
  align-items: center;
  gap: 6px;
  padding: 0 10px;
  border: 0;
  border-radius: 6px;
  background: var(--nt-bg-card);
  font-size: 13px;
  white-space: nowrap;
  color: var(--nt-ink);
  box-shadow: var(--set-btn-ring);
  transition: background-color 0.15s var(--nt-ease, cubic-bezier(0.2, 0.8, 0.2, 1));
}
.set-pb:active {
  background: var(--set-press);
}
.set-pb:disabled {
  opacity: 0.4;
}
.set-pb.pri {
  background: var(--nt-accent);
  color: #fff;
}
.set-spin {
  width: 11px;
  height: 11px;
  border: 1.5px solid var(--set-switch-track);
  border-top-color: currentColor;
  border-radius: 50%;
  animation: set-spin 0.7s linear infinite;
}
@keyframes set-spin {
  to {
    transform: rotate(360deg);
  }
}

/* ===== Test result row ===== */
.set-row.rs {
  align-items: flex-start;
}
.set-row.rs svg {
  margin-top: 3px;
}
.set-row.rs.ok {
  color: var(--nt-status-running-deep);
}
.set-row.rs.no {
  color: var(--nt-status-error-deep);
}
.set-row.rs .set-k small {
  display: block;
  font-size: 12px;
  color: var(--nt-ink-secondary);
}

/* ===== Bypass list tag editor ===== */
.set-tg {
  flex-wrap: wrap;
  gap: 6px;
}
.set-tok {
  display: inline-flex;
  height: 22px;
  align-items: center;
  gap: 4px;
  border-radius: 6px;
  background: var(--set-token);
  padding: 0 8px;
  font-size: 12px;
}
.set-tok.lock {
  background: transparent;
  color: rgba(0, 0, 0, 0.4);
  padding-right: 4px;
}
@media (prefers-color-scheme: dark) {
  .set-tok.lock {
    color: rgba(255, 255, 255, 0.4);
  }
}
.set-tok button {
  display: flex;
  width: 16px;
  height: 16px;
  margin-right: -4px;
  align-items: center;
  justify-content: center;
  border: 0;
  border-radius: 4px;
  background: none;
  color: rgba(0, 0, 0, 0.4);
}
@media (prefers-color-scheme: dark) {
  .set-tok button {
    color: rgba(255, 255, 255, 0.4);
  }
}
.set-tok button:hover {
  background: var(--set-hover);
  color: var(--nt-ink);
}
.set-tg input {
  flex: 1;
  min-width: 150px;
  height: 22px;
  border: 0;
  background: none;
  font-size: 13px;
  color: var(--nt-ink);
  outline: none;
}
.set-tg input::placeholder {
  color: rgba(0, 0, 0, 0.3);
}
@media (prefers-color-scheme: dark) {
  .set-tg input::placeholder {
    color: rgba(255, 255, 255, 0.3);
  }
}

/* ===== Toggle (pass proxy to services) ===== */
.set-sw {
  position: relative;
  width: 38px;
  height: 22px;
  flex-shrink: 0;
  border: 0;
  border-radius: 99px;
  background: var(--set-switch-track);
  transition: background-color 0.2s var(--nt-ease, cubic-bezier(0.2, 0.8, 0.2, 1));
}
.set-sw::after {
  content: "";
  position: absolute;
  top: 2px;
  left: 2px;
  width: 18px;
  height: 18px;
  border-radius: 50%;
  background: #fff;
  box-shadow: 0 1px 3px rgba(0, 0, 0, 0.25);
  transition: transform 0.2s var(--nt-ease, cubic-bezier(0.2, 0.8, 0.2, 1));
}
.set-sw[aria-checked="true"] {
  background: var(--nt-accent);
}
.set-sw[aria-checked="true"]::after {
  transform: translateX(16px);
}

/* ===== MCP rows: monospace value + icon buttons ===== */
.set-mv {
  max-width: 320px;
  overflow-wrap: anywhere;
  font-family: var(--nt-mono, "SF Mono", ui-monospace, Menlo, monospace);
  font-size: 12px;
  color: var(--nt-ink-secondary);
  text-align: right;
}
.set-ic {
  display: flex;
  width: 24px;
  height: 24px;
  flex-shrink: 0;
  align-items: center;
  justify-content: center;
  border: 0;
  border-radius: 6px;
  background: none;
  color: var(--nt-ink-secondary);
  transition: background-color 0.15s var(--nt-ease, cubic-bezier(0.2, 0.8, 0.2, 1));
}
.set-ic:hover {
  background: var(--set-hover);
  color: var(--nt-ink);
}
.set-code {
  align-items: flex-start;
  padding: 12px 14px;
}

/* ===== In-place toast (bottom pill) ===== */
.set-toast {
  position: fixed;
  bottom: 24px;
  left: 50%;
  padding: 8px 16px;
  border-radius: 99px;
  background: rgba(40, 40, 42, 0.9);
  color: #fff;
  font-size: 12.5px;
  opacity: 0;
  pointer-events: none;
  transform: translate(-50%, 12px);
  transition:
    opacity 0.25s var(--nt-ease, cubic-bezier(0.2, 0.8, 0.2, 1)),
    transform 0.25s var(--nt-ease, cubic-bezier(0.2, 0.8, 0.2, 1));
}
.set-toast.on {
  opacity: 1;
  transform: translate(-50%, 0);
}
</style>
