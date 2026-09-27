<script setup lang="ts">
import {
  Blocks,
  Check,
  ChevronDown,
  Copy,
  Cpu,
  Eye,
  EyeOff,
  Globe,
  SquareTerminal,
  X,
} from "@lucide/vue"
import { writeText } from "@tauri-apps/plugin-clipboard-manager"
import { computed, onBeforeUnmount, onMounted, ref } from "vue"
import InfoTip from "@/components/InfoTip.vue"
import SegGroup from "@/components/SegGroup.vue"
import { api, type TerminalApp } from "@/lib/commands"
import { type Locale, locale, setLocale, t } from "@/lib/i18n"
import { useModalFocus } from "@/lib/modalA11y"
import type { McpInfo } from "@/lib/types"

const emit = defineEmits<{ close: [] }>()

const info = ref<McpInfo | null>(null)
const loadError = ref<string | null>(null)

onMounted(async () => {
  try {
    info.value = await api.mcpInfo()
  } catch (e) {
    loadError.value = String(e)
  }
})

// 令牌默认打码；眼睛切换显示全文
const tokenVisible = ref(false)
const tokenDisplay = computed(() => {
  const tok = info.value?.token ?? ""
  if (tokenVisible.value) return tok
  return tok.length > 12 ? `${tok.slice(0, 6)}…${tok.slice(-4)}` : tok
})

// 语言切换：轻量字典 + localStorage 持久化 + set_locale 同步托盘文案；
// 选项用语言原生名（中文 / English），不随界面语言变化
const LOCALE_OPTIONS: { value: Locale; label: string }[] = [
  { value: "zh", label: "中文" },
  { value: "en", label: "English" },
]

/** SegGroup 的 v-model 桥：写入走 setLocale（持久化 + 生效） */
const localeModel = computed({
  get: () => locale.value,
  set: (v) => setLocale(v),
})

// 默认终端（「使用终端打开」动作用）：选项来自壳层检测（Terminal 恒在列），
// 选择即持久化（terminal_set_default 写 app-data/terminal，立即生效）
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

// 接入片段：按 Agent 应用生成（当前提供 stdio 方式，HTTP 方式暂未提供）
type SnippetApp = "claude" | "codex" | "zcode" | "cursor"
const snippetApp = ref<SnippetApp>("claude")
const SNIPPET_APPS: { value: SnippetApp; label: string }[] = [
  { value: "claude", label: "Claude Code" },
  { value: "codex", label: "Codex" },
  { value: "zcode", label: "ZCode" },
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
      return `claude mcp add noterm${portFlag} -- ${bin_path}`
    }
    case "codex":
      return `[mcp_servers.noterm]\ncommand = "${bin_path}"${portEnvToml}`
    case "zcode":
    case "cursor":
      return JSON.stringify({ mcpServers: { noterm: serverJson } }, null, 2)
  }
})

// 复制反馈就地在按钮图标上：成功变对勾 1.5s；失败变红叉 2.5s
// （对话框内不弹 toast——按钮本身就在视线里，原地变化即反馈）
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

function onKeydown(e: KeyboardEvent) {
  if (e.key === "Escape" && isTopmost()) emit("close")
}

// 无障碍基线：role=dialog + 焦点陷阱 + 关闭后焦点归还
const panelRef = ref<HTMLElement | null>(null)
const { isTopmost } = useModalFocus(panelRef, () => panelRef.value?.focus())

onMounted(() => window.addEventListener("keydown", onKeydown))
onBeforeUnmount(() => window.removeEventListener("keydown", onKeydown))
</script>

<template>
  <Teleport to="body">
    <div
      class="fixed inset-0 z-50 flex items-center justify-center bg-overlay p-6 backdrop-blur-[2px]"
    >
      <div
        ref="panelRef"
        tabindex="-1"
        class="modal-panel flex max-h-full w-[620px] flex-col rounded-[12px] border-[0.5px] border-hairline bg-card-bg p-6 shadow-[var(--nt-shadow-float)] focus:outline-none"
        role="dialog"
        aria-modal="true"
        :aria-label="t('settings.title')"
      >
        <div class="mb-5 flex shrink-0 items-center justify-between">
          <div class="text-[15px] font-semibold text-ink">{{ t("settings.title") }}</div>
          <button type="button" class="icon-btn" :title="t('common.close')" @click="emit('close')">
            <X class="h-4 w-4" />
          </button>
        </div>

        <div class="flex min-h-0 flex-1 flex-col gap-3.5 overflow-y-auto">
          <!-- 语言：section 分区（bg-panel + 图标芯片节标题，settings.html 形制） -->
          <section class="rounded-[12px] bg-panel-bg p-4">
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
          </section>

          <!-- 默认终端：ⓘ 说明 + 下拉单选（settings-terminal.html 定稿形制） -->
          <section class="rounded-[12px] bg-panel-bg p-4">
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
              <select
                v-model="terminalModel"
                class="field-input cursor-pointer appearance-none pr-9"
                :aria-label="t('settings.terminal')"
                @change="onTerminalChange"
              >
                <option v-for="opt in terminals" :key="opt.id" :value="opt.id">
                  {{ opt.name }}
                </option>
              </select>
              <ChevronDown
                class="pointer-events-none absolute top-1/2 right-2.5 h-3.5 w-3.5 -translate-y-1/2 text-ink-muted"
                aria-hidden="true"
              />
            </div>
          </section>

          <!-- MCP 信息：kv 行（bg-field 字段容器 + 内联按钮） -->
          <section class="rounded-[12px] bg-panel-bg p-4">
            <div class="mb-3 flex items-center gap-2">
              <span
                class="flex h-[22px] w-[22px] shrink-0 items-center justify-center rounded-[6px] bg-fill-active text-ink-secondary"
              >
                <Cpu class="h-[13px] w-[13px]" />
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
                  class="flex min-w-0 flex-1 items-center gap-2 rounded-[6px] bg-field px-2.5 py-[7px] font-mono text-[12px] text-ink"
                >
                  <span class="min-w-0 flex-1 overflow-hidden text-ellipsis whitespace-nowrap select-text">
                    {{ info ? `127.0.0.1:${info.port}` : "—" }}
                  </span>
                  <button
                    type="button"
                    class="shrink-0 text-ink-muted transition-colors hover:text-ink"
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
                  class="flex min-w-0 flex-1 items-center gap-2 rounded-[6px] bg-field px-2.5 py-[7px] font-mono text-[12px] text-ink"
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
          </section>

          <!-- 接入配置：全宽分段 + 代码块（bg-field + 右上复制） -->
          <section class="rounded-[12px] bg-panel-bg p-4">
            <div class="mb-3 flex items-center gap-2">
              <span
                class="flex h-[22px] w-[22px] shrink-0 items-center justify-center rounded-[6px] bg-fill-active text-ink-secondary"
              >
                <Blocks class="h-[13px] w-[13px]" />
              </span>
              <p class="text-[12.5px] font-semibold text-ink">{{ t("settings.snippets") }}</p>
            </div>
            <SegGroup
              v-model="snippetApp"
              fill
              item-class="px-2.5 py-1.5 text-[11px] whitespace-nowrap"
              :options="SNIPPET_APPS"
            />
            <div class="relative mt-3">
              <!-- 固定高度：切换应用 tab 时面板不跳动 -->
              <pre
                class="h-36 overflow-y-auto rounded-[6px] bg-field p-3 pr-12 font-mono text-[11.5px] leading-relaxed break-all whitespace-pre-wrap text-ink select-text"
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
          </section>
        </div>
      </div>
    </div>
  </Teleport>
</template>
