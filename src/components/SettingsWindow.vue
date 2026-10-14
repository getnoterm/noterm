<script setup lang="ts">
/**
 * 设置独立窗口（settings.html 的根组件，2026-10-05 自主窗口模态迁移）。
 * 形制参照 macOS 系统设置：左侧 pane 导航（图标芯片 + 标签）+ 右侧内容列；
 * 数据全部经 Tauri 命令自取（与主窗口零共享——独立 webview 是隔离的 JS
 * 上下文，语言切换经 locale-changed 事件互相跟随）。
 *
 * **平台扩展性（用户约束：当前只做 macOS 样式，但不得焊死）**：平台差异
 * 全部收敛在根元素 `data-os` 属性 + 组件内少量 CSS——macOS 走 Overlay
 * 标题栏（透明的 44px 拖拽工具条让位红绿灯，tauri.conf 配 trafficLight
 * Position y=24）；Windows 将来只需：tauri.conf 去掉 overlay 三件套（原生
 * 标题栏）+ `[data-os="win"]` 分支调间距，组件结构与语义零改动。禁止在
 * 模板里写死 macOS 专属元素（如固定 80px 让位）。
 */
import {
  Blocks,
  Check,
  ChevronsUpDown,
  Copy,
  Eye,
  EyeOff,
  Globe,
  Plug,
  SlidersVertical,
  SquareTerminal,
  Wifi,
  X,
} from "@lucide/vue"
import { getCurrentWindow } from "@tauri-apps/api/window"
import { writeText } from "@tauri-apps/plugin-clipboard-manager"
import { computed, onBeforeUnmount, onMounted, ref, watch } from "vue"
import InfoTip from "@/components/InfoTip.vue"
import SegGroup from "@/components/SegGroup.vue"
import { api, type NetworkSettings, type ProxyTestResult, type TerminalApp } from "@/lib/commands"
import { type Locale, locale, setLocale, t, tError } from "@/lib/i18n"
import type { McpInfo } from "@/lib/types"

type Pane = "general" | "terminal" | "network" | "ai"

// pane 图标按语义对位（2026-10-05 用户参考图：General=滑杆 / Terminal=终端框 /
// MCP & Integration=插头）——通用调参=SlidersVertical、终端=SquareTerminal、
// AI 接入（接入语义）=Plug。icon 类型锚在 SlidersVertical 而非 Globe：Globe
// 只在模板里用（脚本不可见），锚它会被 Biome 判成"仅类型使用"催促改
// type 导入——照改就踩"模板组件静默渲染为空"的坑（AGENTS.md 已知坑）
const PANES: { id: Pane; icon: typeof SlidersVertical; label: () => string }[] = [
  { id: "general", icon: SlidersVertical, label: () => t("settings.paneGeneral") },
  { id: "terminal", icon: SquareTerminal, label: () => t("settings.paneTerminal") },
  { id: "network", icon: Wifi, label: () => t("settings.paneNetwork") },
  { id: "ai", icon: Plug, label: () => t("settings.paneAi") },
]

const activePane = ref<Pane>("general")

/** 平台标记（Windows 扩展点）：唯一事实源，CSS 按 [data-os] 分支。
 *  WKWebView 的 UA 恒带平台字样（Macintosh/Windows），platform 字段兜底
 *  未知环境（单测的 happy-dom）——归 win 分支只是少了 44px 让位条，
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

// ---------- 网络：代理（0.9.2；懒加载——pane 激活才拉设置） ----------
type ProxyKind = "auto" | "direct" | "custom"

const network = ref<NetworkSettings | null>(null)
const proxyKind = ref<ProxyKind>("auto")
const customUrl = ref("")
const urlError = ref(false)
const testBusy = ref(false)
const testResult = ref<ProxyTestResult | null>(null)

const PROXY_KINDS = computed(() => [
  { value: "auto" as const, label: t("settings.proxyAuto") },
  { value: "direct" as const, label: t("settings.proxyDirect") },
  { value: "custom" as const, label: t("settings.proxyCustom") },
])

async function loadNetwork() {
  try {
    const s = await api.networkSettings()
    network.value = s
    proxyKind.value = s.mode.mode
    if (s.mode.mode === "custom") customUrl.value = s.mode.url
  } catch (e) {
    console.error("网络设置读取失败", e)
  }
}

// pane 激活即加载（不进 onMounted：通用/AI 页用不到，e2e 与单测的 mock
// 也就不必先备这条命令）
watch(activePane, (pane) => {
  if (pane === "network") void loadNetwork()
})

/** 当前生效行：Auto 档的解析结果由 Rust 侧给（含来源与抹凭据地址） */
const effectiveText = computed(() => {
  const s = network.value
  if (!s?.effective_address || s.effective_source === "direct") {
    return t("settings.proxyDirectNow")
  }
  if (s.effective_source === "shell_env") {
    return t("settings.proxyViaShell", { address: s.effective_address })
  }
  if (s.effective_source === "system_proxy") {
    return t("settings.proxyViaSystem", { address: s.effective_address })
  }
  return t("settings.proxyViaCustom", { address: s.effective_address })
})

function isValidProxyUrl(v: string): boolean {
  return /^(https?|socks4|socks5h?):\/\//.test(v.trim())
}

/** 模式切换即保存（custom 空地址除外——等输入提交再存，不写半截配置） */
async function onProxyKindChange(next: ProxyKind) {
  proxyKind.value = next
  testResult.value = null
  if (next === "custom") {
    if (isValidProxyUrl(customUrl.value)) await persistCustom()
    return
  }
  urlError.value = false
  try {
    await api.networkSet({ mode: next })
    await loadNetwork()
  } catch (e) {
    console.error("代理模式保存失败", e)
  }
}

/** 自定义地址提交（回车/失焦）：形状合法才落盘 */
async function persistCustom() {
  if (!isValidProxyUrl(customUrl.value)) {
    urlError.value = true
    return
  }
  urlError.value = false
  try {
    await api.networkSet({ mode: "custom", url: customUrl.value.trim() })
    await loadNetwork()
  } catch (e) {
    console.error("代理地址保存失败", e)
  }
}

/** 测试连接：对当前候选（含未保存的自定义地址）做真实握手 */
async function runTest() {
  if (testBusy.value) return
  const candidate =
    proxyKind.value === "custom"
      ? { mode: "custom" as const, url: customUrl.value.trim() }
      : { mode: proxyKind.value }
  if (candidate.mode === "custom" && !isValidProxyUrl(candidate.url)) {
    urlError.value = true
    return
  }
  testBusy.value = true
  testResult.value = null
  try {
    testResult.value = await api.networkTestProxy(candidate)
  } catch (e) {
    testResult.value = { ok: false, elapsed_ms: 0, detail: tError(e) }
  } finally {
    testBusy.value = false
  }
}

const testText = computed(() => {
  const r = testResult.value
  if (!r) return ""
  return r.ok
    ? t("settings.proxyTestOk", { ms: r.elapsed_ms })
    : t("settings.proxyTestFail", { detail: r.detail ?? "" })
})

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
})
</script>

<template>
  <div :data-os="os" class="flex h-screen w-screen flex-col overflow-hidden bg-app-bg text-ink">
    <!-- macOS：透明拖拽工具条（44px，红绿灯悬左上 16/24；数据-os 分支显示）。
         Windows：原生标题栏，此条不渲染（将来 [data-os="win"] 如需自绘
         标题条也在此槽位扩展） -->
    <div data-tauri-drag-region class="settings-toolbar shrink-0" aria-hidden="true" />
    <div class="flex min-h-0 flex-1">
      <!-- pane 导航（macOS 系统设置的左列）：图标芯片沿用主窗口设置节的
           22px 形制；选中态遵循侧栏裁定（弱底 + accent 文字，永不实心） -->
      <nav
        data-parity="settings-sidebar"
        class="flex w-[204px] shrink-0 flex-col gap-px border-r-[0.5px] border-hairline bg-sidebar-bg p-2"
        :aria-label="t('settings.title')"
      >
        <button
          v-for="pane in PANES"
          :key="pane.id"
          type="button"
          class="focus-ring flex items-center gap-2.5 rounded-[8px] px-2.5 py-[7px] text-left text-[13px] transition-colors"
          :class="
            activePane === pane.id
              ? 'bg-[var(--nt-selected)] font-medium text-accent'
              : 'text-ink-secondary hover:bg-fill-hover hover:text-ink'
          "
          :aria-current="activePane === pane.id ? 'true' : undefined"
          @click="activePane = pane.id"
        >
          <span
            class="flex h-[22px] w-[22px] shrink-0 items-center justify-center rounded-[6px]"
            :class="activePane === pane.id ? 'bg-accent-wash' : 'bg-fill-active'"
          >
            <component :is="pane.icon" class="h-[13px] w-[13px]" aria-hidden="true" />
          </span>
          {{ pane.label() }}
        </button>
      </nav>

      <!-- 内容列：pane 标题 + 分组卡（bg-panel 卡形沿用主窗口设置节语言） -->
      <main
        data-parity="settings-content"
        class="min-w-0 flex-1 overflow-y-auto px-6 py-5"
        :aria-label="PANES.find((p) => p.id === activePane)?.label()"
      >
        <!-- 通用 -->
        <section v-if="activePane === 'general'" class="mx-auto max-w-[520px]">
          <h1 class="mb-4 text-[15px] font-semibold text-ink">{{ t("settings.paneGeneral") }}</h1>
          <div class="rounded-[10px] bg-panel-bg p-4">
            <div class="mb-3 flex items-center gap-2">
              <span
                class="flex h-[22px] w-[22px] shrink-0 items-center justify-center rounded-[6px] bg-fill-active text-ink-secondary"
              >
                <Globe class="h-[13px] w-[13px]" />
              </span>
              <p class="text-[12.5px] font-semibold text-ink">{{ t("settings.language") }}</p>
            </div>
            <SegGroup
              v-model="localeModel"
              :options="LOCALE_OPTIONS"
              item-class="px-3.5 py-1.5"
              :aria-label="t('settings.language')"
            />
          </div>
        </section>

        <!-- 终端 -->
        <section v-else-if="activePane === 'terminal'" class="mx-auto max-w-[520px]">
          <h1 class="mb-4 text-[15px] font-semibold text-ink">{{ t("settings.paneTerminal") }}</h1>
          <div class="rounded-[10px] bg-panel-bg p-4">
            <div class="mb-3 flex items-center gap-2">
              <span
                class="flex h-[22px] w-[22px] shrink-0 items-center justify-center rounded-[6px] bg-fill-active text-ink-secondary"
              >
                <SquareTerminal class="h-[13px] w-[13px]" />
              </span>
              <p class="text-[12.5px] font-semibold text-ink">{{ t("settings.terminal") }}</p>
              <InfoTip :text="t('settings.terminalTip')" />
            </div>
            <div class="relative">
              <!-- 系统设置风格下拉（.nt-select，2026-10-12 用户基准图定案，
                   与详情页自动重启同形制）：常态无框、箭头坐灰药丸、hover
                   整体灰底；菜单系统接管 -->
              <select
                v-model="terminalModel"
                class="nt-select w-full text-[13px]"
                :aria-label="t('settings.terminal')"
                @change="onTerminalChange"
              >
                <option v-for="opt in terminals" :key="opt.id" :value="opt.id">
                  {{ opt.name }}
                </option>
              </select>
              <span class="nt-select-pill" aria-hidden="true">
                <ChevronsUpDown class="h-3.5 w-3.5 text-ink-secondary" />
              </span>
            </div>
          </div>
        </section>

        <!-- 网络 -->
        <section v-else-if="activePane === 'network'" class="mx-auto max-w-[520px]">
          <h1 class="mb-4 text-[15px] font-semibold text-ink">{{ t("settings.paneNetwork") }}</h1>
          <div class="rounded-[10px] bg-panel-bg p-4">
            <div class="mb-3 flex items-center gap-2">
              <span
                class="flex h-[22px] w-[22px] shrink-0 items-center justify-center rounded-[6px] bg-fill-active text-ink-secondary"
              >
                <Wifi class="h-[13px] w-[13px]" />
              </span>
              <p class="text-[12.5px] font-semibold text-ink">{{ t("settings.proxy") }}</p>
              <InfoTip :text="t('settings.proxyTip')" />
            </div>
            <SegGroup
              :model-value="proxyKind"
              :options="PROXY_KINDS"
              fill
              item-class="px-3 py-1.5"
              :aria-label="t('settings.proxy')"
              @update:model-value="onProxyKindChange"
            />
            <!-- 当前生效行（Rust 侧解析，地址已抹凭据）：让"代理有没有被认出来"
                 一眼可见，比任何报错文案都减少困惑 -->
            <p class="mt-3 text-[12px] text-ink-muted">
              {{ t("settings.proxyEffective", { value: effectiveText }) }}
            </p>
            <div v-if="proxyKind === 'custom'" class="mt-3">
              <input
                v-model="customUrl"
                type="text"
                class="focus-ring min-w-0 flex-1 rounded-[6px] border-[0.5px] border-hairline bg-card-bg px-2.5 py-[7px] font-mono text-[12px] text-ink transition-colors placeholder:text-ink-muted focus:border-hairline-strong focus:outline-none"
                :placeholder="t('settings.proxyUrlPlaceholder')"
                :aria-label="t('settings.proxyUrlLabel')"
                @keydown.enter.prevent="persistCustom"
                @blur="persistCustom"
              />
              <p
                class="mt-1.5 text-[12px]"
                :class="urlError ? 'text-status-error-deep' : 'text-ink-muted'"
              >
                {{ urlError ? t("settings.proxyUrlInvalid") : t("settings.proxySaveHint") }}
              </p>
            </div>
            <!-- 测试连接（就地反馈：成功绿字带耗时；失败红字带原因） -->
            <div class="mt-3 flex items-center gap-2.5">
              <button
                type="button"
                class="focus-ring shrink-0 rounded-[6px] border-[0.5px] border-hairline px-3 py-[5px] text-[12px] text-ink-secondary transition-colors hover:bg-fill-hover hover:text-ink disabled:pointer-events-none disabled:opacity-40"
                :disabled="testBusy"
                @click="runTest"
              >
                {{ testBusy ? t("settings.proxyTesting") : t("settings.proxyTest") }}
              </button>
              <span
                v-if="testResult"
                class="min-w-0 flex-1 truncate text-[12px]"
                :class="testResult.ok ? 'text-status-running-deep' : 'text-status-error-deep'"
              >
                {{ testText }}
              </span>
            </div>
          </div>
        </section>

        <!-- AI 接入 -->
        <section v-else class="mx-auto max-w-[520px]">
          <h1 class="mb-4 text-[15px] font-semibold text-ink">{{ t("settings.paneAi") }}</h1>
          <div class="flex flex-col gap-3.5">
            <!-- MCP 信息：kv 行（白底值容器，灰卡内浮起——常用指令卡同款语言）；芯片=Plug
                 与 pane 导航同形（接入语义），Cpu 已让位 -->
            <div class="rounded-[10px] bg-panel-bg p-4">
              <div class="mb-3 flex items-center gap-2">
                <span
                  class="flex h-[22px] w-[22px] shrink-0 items-center justify-center rounded-[6px] bg-fill-active text-ink-secondary"
                >
                  <Plug class="h-[13px] w-[13px]" />
                </span>
                <p class="text-[12.5px] font-semibold text-ink">{{ t("settings.mcpInfo") }}</p>
                <InfoTip :text="t('settings.mcpExplain')" />
              </div>
              <p v-if="loadError" class="text-[12px] text-status-error-deep">
                {{ t("settings.loadFailed", { error: loadError }) }}
              </p>
              <div v-else class="flex flex-col gap-2.5">
                <div class="flex items-center gap-2.5">
                  <span class="w-[90px] shrink-0 text-[12.5px] text-ink-secondary">{{
                    t("settings.port")
                  }}</span>
                  <div
                    class="flex min-w-0 flex-1 items-center gap-2 rounded-[6px] bg-card-bg px-2.5 py-[7px] font-mono text-[12px] text-ink"
                  >
                    <span class="min-w-0 flex-1 overflow-hidden text-ellipsis whitespace-nowrap select-text">
                      {{ info ? `127.0.0.1:${info.port}` : "—" }}
                    </span>
                    <button
                      type="button"
                      class="shrink-0 text-ink-muted transition-colors hover:text-ink disabled:pointer-events-none disabled:opacity-40"
                      :disabled="!info"
                      :title="t('settings.copyPort')"
                      :aria-label="t('settings.copyPort')"
                      @click="copyText(`127.0.0.1:${info?.port}`, 'port')"
                    >
                      <Check v-if="copiedKey === 'port'" class="h-3.5 w-3.5 text-status-running" />
                      <X v-else-if="failedKey === 'port'" class="h-3.5 w-3.5 text-status-error" />
                      <Copy v-else class="h-3.5 w-3.5" />
                    </button>
                  </div>
                </div>
                <div class="flex items-center gap-2.5">
                  <span class="w-[90px] shrink-0 text-[12.5px] text-ink-secondary">{{
                    t("settings.token")
                  }}</span>
                  <div
                    class="flex min-w-0 flex-1 items-center gap-2 rounded-[6px] bg-card-bg px-2.5 py-[7px] font-mono text-[12px] text-ink"
                  >
                    <span class="min-w-0 flex-1 overflow-hidden text-ellipsis whitespace-nowrap select-text">
                      {{ tokenVisible ? (info?.token ?? "") : tokenDisplay }}
                    </span>
                    <button
                      type="button"
                      class="shrink-0 text-ink-muted transition-colors hover:text-ink"
                      :title="tokenVisible ? t('settings.hide') : t('settings.show')"
                      :aria-label="tokenVisible ? t('settings.hide') : t('settings.show')"
                      @click="tokenVisible = !tokenVisible"
                    >
                      <Eye v-if="tokenVisible" class="h-3.5 w-3.5" />
                      <EyeOff v-else class="h-3.5 w-3.5" />
                    </button>
                    <button
                      type="button"
                      class="shrink-0 text-ink-muted transition-colors hover:text-ink"
                      :title="t('settings.copyToken')"
                      :aria-label="t('settings.copyToken')"
                      @click="copyText(info?.token ?? '', 'token')"
                    >
                      <Check v-if="copiedKey === 'token'" class="h-3.5 w-3.5 text-status-running" />
                      <X v-else-if="failedKey === 'token'" class="h-3.5 w-3.5 text-status-error" />
                      <Copy v-else class="h-3.5 w-3.5" />
                    </button>
                  </div>
                </div>
              </div>
            </div>

            <!-- 接入配置：分段 + 代码块（白底值容器 + 右上复制）。
                 bin_ready=false（staging 未落位，如 dev 未构建 mcp）时不给
                 假路径——人话提示替代片段区（2026-10-09 分发定稿） -->
            <div class="rounded-[10px] bg-panel-bg p-4">
              <div class="mb-3 flex items-center gap-2">
                <span
                  class="flex h-[22px] w-[22px] shrink-0 items-center justify-center rounded-[6px] bg-fill-active text-ink-secondary"
                >
                  <Blocks class="h-[13px] w-[13px]" />
                </span>
                <p class="text-[12.5px] font-semibold text-ink">{{ t("settings.snippets") }}</p>
              </div>
              <p v-if="info && !info.bin_ready" class="text-[12px] leading-relaxed text-ink-muted">
                {{ t("settings.mcpBinPending") }}
              </p>
              <template v-else>
              <SegGroup
                v-model="snippetApp"
                fill
                item-class="px-2.5 py-1.5 text-[11px] whitespace-nowrap"
                :options="SNIPPET_APPS"
              />
              <div class="relative mt-3">
                <!-- 固定高度：切换应用 tab 时面板不跳动 -->
                <pre
                  class="h-36 overflow-y-auto rounded-[6px] bg-card-bg p-3 pr-12 font-mono text-[11.5px] leading-relaxed break-all whitespace-pre-wrap text-ink select-text"
                  >{{ snippet }}</pre>
                <button
                  type="button"
                  class="focus-ring absolute top-2.5 right-2.5 text-ink-muted transition-colors hover:text-ink"
                  :title="t('settings.copySnippet')"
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
          </div>
        </section>
      </main>
    </div>
  </div>
</template>

<style scoped>
/* 平台分支唯一落点：macOS 的 Overlay 标题栏需要 44px 透明拖拽条让位红绿灯
   （位置在 tauri.conf：trafficLightPosition y=24 = 44/2+2，改高度须同步重算，
   见 AGENTS.md 红绿灯漂移坑）；Windows 走原生标题栏，此条不占位——
   将来 Windows 自绘标题条也在这一处分支扩展，不动模板结构 */
.settings-toolbar {
  display: none;
}
[data-os="mac"] .settings-toolbar {
  display: block;
  height: 44px;
}
</style>
