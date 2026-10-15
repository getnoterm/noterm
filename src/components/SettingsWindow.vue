<script setup lang="ts">
/**
 * 设置独立窗口（settings.html 的根组件，2026-10-05 自主窗口模态迁移）。
 * 形制参照 macOS 系统设置（2026-10-15 定稿 docs/design/settings-native.html）：
 * 左侧栏（彩色圆角方块图标 + 系统强调色选中态）+ 右侧内容列（52px 标题
 * 工具栏，滚动后出现分隔线）+ 原生 grouped form（白色圆角分组、行内
 * 「标签在左、控件在右」、组外节标题、组下说明文字）。
 * 数据全部经 Tauri 命令自取（与主窗口零共享——独立 webview 是隔离的 JS
 * 上下文，语言切换经 locale-changed 事件互相跟随）。
 *
 * **平台扩展性（用户约束：当前只做 macOS 样式，但不得焊死）**：平台差异
 * 全部收敛在根元素 `data-os` 属性 + 组件内少量 CSS——macOS 走 Overlay
 * 标题栏（侧栏顶部 48px 让位红绿灯，tauri.conf 配 trafficLight
 * Position y=24）；Windows 将来只需：tauri.conf 去掉 overlay 三件套（原生
 * 标题栏）+ `[data-os="win"]` 分支调间距，组件结构与语义零改动。禁止在
 * 模板里写死 macOS 专属元素（如固定 80px 让位）。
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
  SquareTerminal,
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

// pane 图标按语义对位（系统设置式彩色圆角方块）：通用=滑杆（灰）、终端=
// 终端框（石墨）、网络=Wi-Fi（蓝）、MCP 接入=插头（橙）——渐变值取自
// settings-native.html 原型；icon 类型锚在 SlidersVertical（其余图标只在
// 模板/PANES 数据里用，锚它即可避免"仅类型使用"的误判）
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
    icon: SquareTerminal,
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

/** pane 标题（工具栏 h1 与 main 的 aria-label 共用） */
const paneTitle = computed(() => PANES.find((p) => p.id === activePane.value)?.label() ?? "")

/** 平台标记（Windows 扩展点）：唯一事实源，CSS 按 [data-os] 分支。
 *  WKWebView 的 UA 恒带平台字样（Macintosh/Windows），platform 字段兜底
 *  未知环境（单测的 happy-dom）——归 win 分支只是少了侧栏顶部让位条，
 *  不影响任何功能语义 */
const os = /mac/i.test(navigator.userAgent) || /mac/i.test(navigator.platform) ? "mac" : "win"

// 窗口标题随语言走（原生标题栏/任务栏/⌘Tab 切换器显示；非 Tauri 环境——
// 单测/浏览器直开——getCurrentWindow 同步抛错，须 try 兜底）
function syncWindowTitle(): void {
  try {
    void getCurrentWindow()
      .setTitle(t("settings.title"))
      .catch(() => {})
  } catch {
    /* __TAURI_INTERNALS__ 缺失 */
  }
}
watch(
  () => locale.value,
  () => syncWindowTitle(),
  { immediate: true },
)

// 内容区滚动：标题工具栏出现底部分隔线（原生 scroll-edge 行为）
const scrollEl = ref<HTMLElement | null>(null)
const scrolled = ref(false)
function onScroll(): void {
  scrolled.value = (scrollEl.value?.scrollTop ?? 0) > 4
}
watch(activePane, () => {
  // 切 pane 回顶：分隔线状态随之一并复位（下一帧 scroll 事件自然校正）
  if (scrollEl.value) scrollEl.value.scrollTop = 0
  scrolled.value = false
})

// ---------- 通用：语言 ----------
const LOCALE_OPTIONS: { value: Locale; label: string }[] = [
  { value: "zh", label: "中文" },
  { value: "en", label: "English" },
]
const localeModel = computed({
  get: () => locale.value,
  set: (v) => setLocale(v),
})

// ---------- 终端 ----------
const terminals = ref<TerminalApp[]>([])
const terminalModel = ref("")

onMounted(async () => {
  try {
    const list = await api.terminalList()
    terminals.value = list.apps
    terminalModel.value = list.current
  } catch (e) {
    console.error("终端清单读取失败", e)
  }
})

async function onTerminalChange() {
  try {
    await api.terminalSetDefault(terminalModel.value)
  } catch (e) {
    console.error("默认终端设置失败", e)
  }
}

// ---------- 网络：代理 / 绕过 / 服务（0.9.2；懒加载——pane 激活才拉设置） ----------
type ProxyKind = "auto" | "direct" | "custom"

const network = ref<NetworkSettings | null>(null)
const proxyKind = ref<ProxyKind>("auto")
const customUrl = ref("")
const urlBad = ref(false)
const bypassModel = ref<string[]>([])
const bypassInput = ref("")
const svcModel = ref(false)
const runningCount = ref(0)
/** 盘上已落盘的模式（persistNetwork 的 custom 待有效兜底）：地址未提交时
 *  绕过/开关等其余字段照存、模式保持上次保存值——否则把待有效的 Custom
 *  发过去会被 Rust 的地址校验整体拒绝，其他字段的保存全部落空 */
const savedMode = ref<ProxyMode>({ mode: "auto" })
/** 变更后的重启提示：null=无；need=需要重启应用新配置；keep=关闭开关，
 *  运行中的服务重启前仍带旧代理环境 */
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
    // config.mode 是字面量联合（NetworkConfig 交集形态），显式构造盘上模式对象
    savedMode.value =
      s.config.mode === "custom" ? { mode: "custom", url: s.config.url } : { mode: s.config.mode }
    if (s.config.mode === "custom") customUrl.value = s.config.url
    bypassModel.value = [...s.config.bypass]
    svcModel.value = s.config.pass_to_services
    noteKind.value = null
  } catch (e) {
    console.error("网络设置读取失败", e)
  }
  // 运行中服务数（重启提示与按钮文案）；读失败按 0 处理（提示不出现）
  try {
    const projects = await api.listProjects()
    runningCount.value = projects.filter((p) => p.state.status === "running").length
  } catch {
    runningCount.value = 0
  }
}

// pane 激活即加载（不进 onMounted：其它 pane 的访客不付这条命令的钱）
watch(activePane, (pane) => {
  if (pane === "network") void loadNetwork()
})

/** URL → 展示用 host:port（去协议与尾斜杠） */
function hostOf(url: string): string {
  return url.replace(/^[a-z0-9]+:\/\//i, "").replace(/\/$/, "")
}
const isValidProxyUrl = (v: string) => /^(https?|socks4|socks5h?):\/\//.test(v.trim())

/** 本地推导的状态行（不回查服务端：模式切换即时反映，不等解析）。
 *  dot 语义：蓝=代理生效、灰=直连、琥珀=自定义未落地址 */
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

/** 组下说明文字：随模式/输入态切换（原型语义） */
const proxyFooter = computed(() => {
  if (proxyKind.value === "auto") return { err: false, text: t("settings.proxyFtAuto") }
  if (proxyKind.value === "direct") return { err: false, text: t("settings.proxyFtDirect") }
  if (urlBad.value) return { err: true, text: t("settings.addrIncomplete") }
  return { err: false, text: t("settings.proxyFtHelp") }
})

/** 保存当前本地态（模式/绕过/服务开关一并落盘；扁平形态见 NetworkConfig）。
 *  custom 地址未提交（空/畸形）时模式保持盘上值——「空地址不落盘」契约的
 *  另一半，绕过/开关的保存不能被地址校验连带拒绝 */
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

/** 变更后的重启提示：服务开关开着（变更会传给下次启动）→「需要重启」 */
function markProxyChanged() {
  testRes.value = null
  noteKind.value = svcModel.value && runningCount.value > 0 ? "need" : null
}

async function onProxyKindChange(next: ProxyKind) {
  if (proxyKind.value === next) return
  proxyKind.value = next
  urlBad.value = false
  // custom 空地址先不落盘（Rust 校验会拒），等地址提交一起存
  if (next !== "custom" || isValidProxyUrl(customUrl.value)) {
    await persistNetwork()
  }
  markProxyChanged()
}

/** 自定义地址提交（回车/失焦）：空=清本地态不落盘；畸形=红框+错误说明 */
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

// ---------- 绕过列表（tag 编辑器；localhost 三件套引擎恒补，只读展示） ----------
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

// ---------- 服务开关 + 批量重启 ----------
async function onSvcToggle() {
  svcModel.value = !svcModel.value
  await persistNetwork()
  // 开关本身的语义：开着=下次启动带上（需重启应用）；关掉=运行中的仍带
  // 旧代理环境直到重启——两种提示都在有运行中服务时才有意义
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

// ---------- 就地 toast（设置窗无全局 toast 通道；原型同款底部胶囊） ----------
const toastText = ref("")
const toastOn = ref(false)
let toastTimer: ReturnType<typeof setTimeout> | null = null
function showToast(text: string) {
  toastText.value = text
  toastOn.value = true
  if (toastTimer) clearTimeout(toastTimer)
  toastTimer = setTimeout(() => (toastOn.value = false), 1800)
}

// ---------- AI 接入：MCP 信息 + 接入配置 ----------
const info = ref<McpInfo | null>(null)
const loadError = ref<string | null>(null)

onMounted(async () => {
  try {
    info.value = await api.mcpInfo()
  } catch (e) {
    loadError.value = tError(e)
  }
})

// 令牌默认打码；眼睛切换显示全文
const tokenVisible = ref(false)
const tokenDisplay = computed(() => {
  const tok = info.value?.token ?? ""
  if (tokenVisible.value) return tok
  return tok.length > 12 ? `${tok.slice(0, 6)}…${tok.slice(-4)}` : tok
})

// 接入片段：只列代表性 Agent 的三种配置形态——Claude Code（CLI add 命令）、
// Codex（TOML）、其余走 JSON mcpServers（以 Cursor 为代表）；不逐一罗列
// 各家 Agent（当前提供 stdio 方式，HTTP 方式暂未提供）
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
      // bin_path 含空格（如 ~/Library/Application Support/...）——shell 形态必须引号包裹，
      // 否则 claude mcp add 把路径劈成多个参数；toml/json 形态的引号各自成立，不动
      return `claude mcp add noterm${portFlag} -- "${bin_path}"`
    }
    case "codex":
      return `[mcp_servers.noterm]\ncommand = "${bin_path}"${portEnvToml}`
    case "cursor":
      return JSON.stringify({ mcpServers: { noterm: serverJson } }, null, 2)
  }
})

/** 各客户端的接入后说明（原型：片段组下随客户端切换） */
const snippetFooter = computed(() => {
  if (snippetApp.value === "claude") return t("settings.snipFtClaude")
  if (snippetApp.value === "codex") return t("settings.snipFtCodex")
  return t("settings.snipFtCursor")
})

// 复制反馈就地在按钮图标上：成功变对勾 1.5s；失败变红叉 2.5s（窗口内无
// toast 通道——按钮本身就在视线里，原地变化即反馈）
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
    console.error("复制失败", e)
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
      <!-- 侧栏（系统设置式）：彩色圆角方块图标 + 选中项系统强调色填充白字 -->
      <nav
        data-parity="settings-sidebar"
        class="flex w-[200px] shrink-0 flex-col gap-px border-r-[0.5px] border-hairline bg-sidebar-bg p-[10px]"
        :aria-label="t('settings.title')"
      >
        <!-- macOS：红绿灯让位条（Overlay 标题栏，灯位在 tauri.conf）；Windows
             原生标题栏不渲染（[data-os="win"] 分支） -->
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

      <!-- 内容列：52px 标题工具栏（滚动后出分隔线）+ 分组表单滚动区 -->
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
          <!-- 通用 -->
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

          <!-- 终端 -->
          <div v-else-if="activePane === 'terminal'" class="mx-auto w-full max-w-[560px] pt-1">
            <div class="set-grp">
              <div class="set-row">
                <label class="set-k" for="terminal-select">{{ t("settings.terminal") }}</label>
                <!-- 与详情页自动重启同款 .nt-select（2026-10-12 用户基准图）：
                     常态无框、双箭头坐灰药丸、hover 整体灰底；菜单系统接管。
                     原生 appearance 由 .nt-select 摘除——此前漏配叠加了两个箭头 -->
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

          <!-- 网络 -->
          <div v-else-if="activePane === 'network'" class="mx-auto w-full max-w-[560px] pt-1">
            <!-- 变更提示：有运行中服务时的「重启 N 个」就地行动条 -->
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

              <!-- Auto 来源透明化：两行各自陈述检出结果，未设置置灰 -->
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

              <!-- 状态行：色点 + 主陈述 + 来源小字 + 测试连接 -->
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

              <!-- 测试结果：组内就近展开；任何改动即清除 -->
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

          <!-- AI 接入 -->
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
              <!-- bin_ready=false（staging 未落位，如 dev 未构建 mcp）时不给
                   假路径——人话提示替代片段区（2026-10-09 分发定稿） -->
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
                  <!-- pr-10 给右上角悬浮的复制按钮让位：路径长文本换行到首行
                       尾部时不能钻到按钮底下（真机 720 窗口实测重叠） -->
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

    <!-- 就地 toast（原型同款底部胶囊） -->
    <div class="set-toast" :class="toastOn ? 'on' : ''" role="status">{{ toastText }}</div>
  </div>
</template>

<style scoped>
/* ===== 主题相关的原生质感变量（分组环/分隔线/焦点环/按钮底） ===== */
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

/* ===== 侧栏导航：系统设置式彩色方块图标 + 强调色选中 ===== */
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
/* 图标绝对定位 + 四向 inset:0 + margin:auto——纯几何居中。WKWebView 的
   flex 行盒对 svg 子项的居中有引擎歧义（真机图标偏上，Chromium 实测居中），
   inset/margin 计算不依赖行盒语义，两个引擎结果一致。
   尺寸取 12px：22px 方块里间隙 = 5px 整数——13px 会产生 4.5px 半像素间隙，
   WebKit 在 DPR=2 下对半像素位置 snap 不对称（真机实测偏下 ~0.5 逻辑 px，
   见像素级边缘测量）；同时 lucide 的 2/24 描边在 12px 下恰为 1 逻辑 px 整，
   描边也免去亚像素模糊 */
.set-nav-tile :is(svg, .lucide) {
  position: absolute;
  inset: 0;
  margin: auto;
  width: 12px;
  height: 12px;
}

/* ===== 内容列：标题工具栏（滚动后出分隔线） ===== */
.set-tb {
  transition: box-shadow 0.2s var(--nt-ease, cubic-bezier(0.2, 0.8, 0.2, 1));
}
.set-tb.scrolled {
  box-shadow: 0 1px 0 var(--set-sep);
}

/* ===== 分组表单：白色圆角分组、行内左标签右控件、行间分隔线 ===== */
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

/* ===== 状态点 ===== */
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

/* ===== 分组内文本框（自定义代理地址）：无边框右对齐，聚焦浮起 ===== */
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

/* ===== 原生 push button（测试连接 / 重启 N 个服务） ===== */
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

/* ===== 测试结果行 ===== */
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

/* ===== 绕过列表 tag 编辑器 ===== */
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

/* ===== 开关（将代理传递给服务） ===== */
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

/* ===== MCP 行：等宽值 + 图标按钮 ===== */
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

/* ===== 就地 toast（底部胶囊） ===== */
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
