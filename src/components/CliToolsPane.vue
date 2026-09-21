<script setup lang="ts">
/**
 * CLI 工具清单视图（模块 G 一期）：自包含容器——网格/列表、详情浮层、
 * 归因修正 sheet 全部内聚，不与项目画廊共享 selection/焦点状态（App.vue
 * 是巨石 + 焦点链四坑，工具域必须独立成盒，见架构设计文档）。
 *
 * 一期只有"看 + 修正"：无更新/卸载动作（二期过判定门再做）。
 * 状态文案与人话原则见产品设计文档 §五；归因展示分级——列表只显高置信，
 * 推断/未知退到详情页。
 */
import { Ban, Copy, Folder, Loader2, Pin, RefreshCw, Sparkles, Wrench } from "@lucide/vue"
import { writeText } from "@tauri-apps/plugin-clipboard-manager"
import { computed, ref } from "vue"
import type { CliEntry, CliSource, CliStatus, CliTool, ManualAttribution } from "@/lib/cliTypes"
import { type MessageKey, t } from "@/lib/i18n"
import { revealInFinder } from "@/lib/opener"
import { useCliToolsStore } from "@/stores/clitools"
import { useToastsStore } from "@/stores/toasts"

const props = defineProps<{
  /** 工具栏搜索词（TitleBar 全局搜索下传；按名称/包名/备注过滤） */
  search: string
  /** 侧栏工具域筛选：all | updatable | ai | src:<tag> */
  filter: string
  /** 视图形态（复用 TitleBar 的全局卡片/列表切换） */
  viewForm: "card" | "list"
}>()

const store = useCliToolsStore()
const toasts = useToastsStore()

// ---------- 选择 ----------
const selectedKey = ref<string | null>(null)
const selected = computed<CliEntry | null>(
  () => store.tools.find((e) => e.tool.key === selectedKey.value) ?? null,
)

// ---------- 来源元数据 ----------
const SOURCE_META: Record<CliSource, { label: string; color: string }> = {
  homebrew: { label: "Homebrew", color: "text-src-brew" },
  npm: { label: "npm", color: "text-src-npm" },
  cargo: { label: "Cargo", color: "text-src-cargo" },
  pipx: { label: "pipx", color: "text-src-plain" },
  go: { label: "Go", color: "text-src-plain" },
  standalone: { label: "独立安装", color: "text-src-plain" },
  unknown: { label: "未知来源", color: "text-src-plain" },
}

// ---------- 状态文案与点色 ----------
const STATUS_META: Record<CliStatus, { label: MessageKey; dot: string; labelCls: string }> = {
  update_available: { label: "cli.statusUpdate", dot: "bg-accent", labelCls: "text-accent" },
  recently_installed: {
    label: "cli.statusRecent",
    dot: "bg-status-running",
    labelCls: "text-status-running-deep",
  },
  rarely_used: { label: "cli.statusRarely", dot: "bg-ink-muted", labelCls: "text-ink-muted" },
  up_to_date: {
    label: "cli.statusLatest",
    dot: "bg-status-running",
    labelCls: "text-status-running-deep",
  },
  not_checked: { label: "cli.statusUnchecked", dot: "bg-ink-muted", labelCls: "text-ink-muted" },
  ignored: { label: "cli.statusIgnored", dot: "bg-ink-muted", labelCls: "text-ink-muted" },
}

// ---------- 过滤 ----------
const filtered = computed(() => {
  let list = store.tools
  if (props.filter === "updatable") list = list.filter((e) => e.status === "update_available")
  else if (props.filter === "ai")
    list = list.filter(
      (e) =>
        e.tool.attribution.kind === "agent" ||
        (e.tool.attribution.kind === "manual" && e.tool.attribution.agent),
    )
  else if (props.filter.startsWith("src:")) {
    const tag = props.filter.slice(4)
    list = list.filter((e) => e.tool.source === tag || sourceTag(e.tool.source) === tag)
  }
  const q = props.search.trim().toLowerCase()
  if (q) {
    list = list.filter(
      (e) =>
        e.tool.name.toLowerCase().includes(q) ||
        (e.tool.package ?? "").toLowerCase().includes(q) ||
        (e.note ?? "").toLowerCase().includes(q),
    )
  }
  return list
})

function sourceTag(source: CliSource): string {
  // 与侧栏来源分组一致的对齐键（engine 的 source 是 serde snake_case）
  const known: Partial<Record<CliSource, string>> = {
    homebrew: "homebrew",
    npm: "npm",
    cargo: "cargo",
    pipx: "pipx",
    go: "go",
  }
  return known[source] ?? "standalone"
}

// ---------- 相对时间 ----------
function relDate(ms?: number): string {
  if (!ms) return ""
  const now = Date.now()
  const diffDays = Math.floor((now - ms) / 86_400_000)
  if (diffDays <= 0) return "今天"
  if (diffDays === 1) return "昨天"
  if (diffDays < 30) return `${diffDays} 天前`
  const d = new Date(ms)
  const md = `${d.getMonth() + 1} 月 ${d.getDate()} 日`
  return d.getFullYear() === new Date().getFullYear() ? md : `${d.getFullYear()} 年 ${md}`
}

function usedText(tool: CliTool): string {
  if (!tool.last_used_at_ms) return t("cli.lastUsedUnknown")
  const when = relDate(tool.last_used_at_ms)
  // "今天/昨天/N 天前" 表主动使用；更久的日期表"此后未用"
  if (tool.last_used_at_ms > Date.now() - 30 * 86_400_000) return t("cli.usedAgo", { when })
  return t("cli.notUsedSince", { when })
}

// ---------- 归因文案（分级） ----------
function attribCard(tool: CliTool): string {
  if (tool.attribution.kind === "agent")
    return t("cli.attribAgent", { agent: tool.attribution.agent ?? "Agent" })
  if (tool.attribution.kind === "manual" && tool.attribution.agent) return t("cli.attribManualAi")
  if (tool.attribution.kind === "manual") return t("cli.attribMine")
  return "" // 推断/未知不上卡片
}

function attribDetail(tool: CliTool): string {
  const when = tool.attribution.at_ms ? relDate(tool.attribution.at_ms) : ""
  switch (tool.attribution.kind) {
    case "agent":
      return when
        ? `${t("cli.attribDetailAgent", { agent: tool.attribution.agent ?? "Agent" })} · ${when}`
        : t("cli.attribDetailAgent", { agent: tool.attribution.agent ?? "Agent" })
    case "manual":
      return tool.attribution.agent ? t("cli.attribDetailManualAi") : t("cli.attribDetailMine")
    case "inferred":
      return t("cli.attribDetailInferred")
    default:
      return t("cli.attribUnknown")
  }
}

// ---------- 动作 ----------
async function checkAll() {
  toasts.push(t("cli.checking"))
  try {
    await store.checkUpdates()
  } catch {
    toasts.push(t("cli.checking"), "error")
  }
}

async function rescan() {
  await store.rescan()
}

async function copyPath(tool: CliTool) {
  try {
    await writeText(tool.path)
    toasts.push(`${t("cli.copyPath")} ✓`)
  } catch (e) {
    toasts.push(String(e), "error")
  }
}

async function setUser(patch: Parameters<typeof store.setUser>[1]) {
  if (!selectedKey.value) return
  try {
    await store.setUser(selectedKey.value, patch)
  } catch (e) {
    toasts.push(String(e), "error")
  }
}

// ---------- 详情动作 ----------
const detailActions = computed(() => {
  if (!selected.value) return []
  const s = selected.value
  return [
    { id: "check", icon: RefreshCw, label: t("cli.checkUpdates") },
    {
      id: "ignore",
      icon: Ban,
      label: s.status === "ignored" ? t("cli.unignoreUpdates") : t("cli.ignoreUpdates"),
    },
    { id: "pin", icon: Pin, label: s.pinned ? t("cli.unpin") : t("cli.pin") },
    { id: "reveal", icon: Folder, label: t("cli.revealInFinder") },
    { id: "copy", icon: Copy, label: t("cli.copyPath") },
  ] as const
})

function runAction(id: string) {
  const entry = selected.value
  if (!entry) return
  if (id === "check") checkAll()
  else if (id === "ignore") setUser({ ignored: entry.status !== "ignored" })
  else if (id === "pin") setUser({ pinned: !entry.pinned })
  else if (id === "reveal" && entry.tool.path) revealInFinder(entry.tool.path)
  else if (id === "copy") copyPath(entry.tool)
}

// ---------- 备注 ----------
const noteEditing = ref(false)
const noteDraft = ref("")

function startNoteEdit(entry: CliEntry) {
  noteDraft.value = entry.note ?? ""
  noteEditing.value = true
}

async function saveNote() {
  await setUser({ note: noteDraft.value.trim() || null })
  noteEditing.value = false
}

// ---------- 归因修正 sheet ----------
const attrFixOpen = ref(false)
const attrChoice = ref<"mine" | "ai" | "unknown">("mine")
const attrAgentName = ref("")

function openAttrFix(tool: CliTool) {
  if (
    tool.attribution.kind === "agent" ||
    (tool.attribution.kind === "manual" && tool.attribution.agent)
  ) {
    attrChoice.value = "ai"
  } else if (tool.attribution.kind === "unknown") {
    attrChoice.value = "unknown"
  } else {
    attrChoice.value = "mine"
  }
  attrAgentName.value = tool.attribution.agent ?? ""
  attrFixOpen.value = true
}

async function saveAttrFix() {
  let attribution: ManualAttribution | null
  if (attrChoice.value === "mine") attribution = "mine"
  else if (attrChoice.value === "ai")
    attribution = { ai: { agent: attrAgentName.value.trim() || undefined } }
  else attribution = null
  await setUser({ attribution })
  attrFixOpen.value = false
}

function openDetail(key: string) {
  selectedKey.value = key
  noteEditing.value = false
}

function closeDetail() {
  selectedKey.value = null
  noteEditing.value = false
}

function onPaneKeydown(ev: KeyboardEvent) {
  if (ev.key !== "Escape" || noteEditing.value) return
  if (attrFixOpen.value) attrFixOpen.value = false
  else if (selectedKey.value) closeDetail()
}

defineExpose({ checkAll, rescan })
</script>

<template>
  <div class="relative flex min-h-0 min-w-0 flex-1 flex-col focus:outline-none" tabindex="0" @keydown="onPaneKeydown">
    <!-- 工具详情：与清单互斥渲染（对齐 App 画廊↔ServiceDetail 模式）——
         内容层 token 是 vibrancy 半透明色，叠加式浮层会把清单透出来叠字，
         必须让清单卸载、详情独占文档流 -->
    <div
      v-if="selected"
      class="flex min-h-0 min-w-0 flex-1 flex-col"
      role="dialog"
      :aria-label="selected.tool.name"
    >
      <div class="flex shrink-0 items-center gap-2.5 border-b-[0.5px] border-hairline px-5 py-3">
        <button
          type="button"
          class="icon-btn -ml-1.5"
          :aria-label="t('title.backToGallery')"
          @click="closeDetail"
        >
          <svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round" class="h-4 w-4" aria-hidden="true"><polyline points="15 18 9 12 15 6" /></svg>
        </button>
        <p class="flex min-w-0 items-center gap-1.5 text-[15px] font-bold text-ink">
          <span class="inline-flex h-[14px] w-[14px] shrink-0 items-center justify-center">
            <Pin v-if="selected.pinned" class="h-[13px] w-[13px] text-ink-muted" aria-hidden="true" />
          </span>
          <span class="truncate">{{ selected.tool.name }}</span>
        </p>
        <!-- 详情页头允许胶囊（DESIGN-SPEC：单页最重要状态的唯一位置）；规格对齐 StatusBadge -->
        <span
          class="inline-flex shrink-0 items-center gap-[6px] rounded-full py-[4px] pl-[8px] pr-[10px] text-[12.5px] font-semibold"
          :class="[
            STATUS_META[selected.status].dot === 'bg-accent'
              ? 'bg-accent-wash text-accent'
              : STATUS_META[selected.status].dot === 'bg-status-running'
                ? 'bg-running-wash text-status-running-deep'
                : 'bg-fill-active text-ink-muted',
          ]"
        >
          <span class="h-[7px] w-[7px] rounded-full" :class="STATUS_META[selected.status].dot" />
          {{ t(STATUS_META[selected.status].label) }}
        </span>
        <span class="ml-auto shrink-0 whitespace-nowrap font-mono text-[12px] text-ink-muted">
          <template v-if="selected.status === 'update_available' && selected.tool.latest">
            {{ selected.tool.version }} → <span class="font-semibold text-accent">{{ selected.tool.latest }}</span>
          </template>
          <template v-else>{{ selected.tool.version ?? t("cli.versionUnknown") }}</template>
        </span>
      </div>

      <div class="flex min-h-0 flex-1 items-start gap-8 overflow-y-auto px-6 py-5">
        <!-- 左：基本信息（ServiceDetail 同款扁平 divide 行：130px 标签列 + 值列） -->
        <div class="min-w-0 max-w-[700px] flex-1">
          <p class="mb-1.5 text-[12px] font-semibold text-ink-secondary">{{ t("cli.basicInfo") }}</p>
          <div class="divide-y divide-[0.5px] divide-hairline">
            <div class="grid grid-cols-[130px_1fr] items-baseline gap-5 py-[9px]">
              <span class="text-[12.5px] text-ink-muted">{{ t("cli.infoSource") }}</span>
              <span class="break-all text-[13px] font-medium" :class="SOURCE_META[selected.tool.source].color">
                {{ SOURCE_META[selected.tool.source].label }}
              </span>
            </div>
            <div class="grid grid-cols-[130px_1fr] items-baseline gap-5 py-[9px]">
              <span class="text-[12.5px] text-ink-muted">{{ t("cli.infoPackage") }}</span>
              <span v-if="selected.tool.package" class="break-all font-mono text-[12.5px] text-ink">{{ selected.tool.package }}</span>
              <span v-else class="text-[12.5px] text-ink-muted">—（独立二进制）</span>
            </div>
            <div class="grid grid-cols-[130px_1fr] items-baseline gap-5 py-[9px]">
              <span class="text-[12.5px] text-ink-muted">{{ t("cli.infoPath") }}</span>
              <button
                type="button"
                class="w-fit min-w-0 break-all text-left font-mono text-[12.5px] text-ink transition-colors hover:underline hover:decoration-hairline-strong hover:underline-offset-[3px]"
                :title="t('cli.copyPath')"
                @click="copyPath(selected.tool)"
              >
                {{ selected.tool.path || "—" }}
              </button>
            </div>
            <div class="grid grid-cols-[130px_1fr] items-baseline gap-5 py-[9px]">
              <span class="text-[12.5px] text-ink-muted">{{ t("cli.infoVersion") }}</span>
              <span class="break-all font-mono text-[12.5px] text-ink">{{ selected.tool.version ?? t("cli.versionUnknown") }}</span>
            </div>
            <div class="grid grid-cols-[130px_1fr] items-baseline gap-5 py-[9px]">
              <span class="text-[12.5px] text-ink-muted">{{ t("cli.infoLatest") }}</span>
              <span v-if="selected.tool.latest" class="break-all font-mono text-[12.5px]" :class="selected.status === 'update_available' ? 'font-semibold text-accent' : 'text-ink'">{{ selected.tool.latest }}</span>
              <span v-else class="text-[12.5px] text-ink-muted">{{ t("cli.notChecked") }}</span>
            </div>
            <div class="grid grid-cols-[130px_1fr] items-baseline gap-5 py-[9px]">
              <span class="text-[12.5px] text-ink-muted">{{ t("cli.infoInstalled") }}</span>
              <span class="text-[13px] text-ink">{{ relDate(selected.tool.installed_at_ms) || t("cli.lastUsedUnknown") }}</span>
            </div>
            <div class="grid grid-cols-[130px_1fr] items-baseline gap-5 py-[9px]">
              <span class="text-[12.5px] text-ink-muted">{{ t("cli.infoLastUsed") }}</span>
              <span class="text-[13px] text-ink">{{ usedText(selected.tool) }}</span>
            </div>
            <div class="grid grid-cols-[130px_1fr] items-baseline gap-5 py-[9px]">
              <span class="text-[12.5px] text-ink-muted">{{ t("cli.infoAttrib") }}</span>
              <span class="flex min-w-0 flex-wrap items-baseline gap-2">
                <span class="text-[13px] text-ink">{{ attribDetail(selected.tool) }}</span>
                <button type="button" class="btn-secondary h-6 px-2 text-[11.5px]" @click="openAttrFix(selected.tool)">
                  {{ t("cli.fixAttrib") }}
                </button>
              </span>
            </div>
            <div class="grid grid-cols-[130px_1fr] items-baseline gap-5 py-[9px]">
              <span class="text-[12.5px] text-ink-muted">{{ t("cli.infoNote") }}</span>
              <span v-if="!noteEditing" class="text-[13px] text-ink">
                <template v-if="selected.note">{{ selected.note }}</template>
                <button v-else type="button" class="focus-ring rounded-[6px] text-[12px] text-accent transition-opacity hover:opacity-80" @click="startNoteEdit(selected)">
                  {{ t("cli.noteHint") }}
                </button>
              </span>
              <span v-else class="flex min-w-0 flex-1 items-center gap-2">
                <input
                  v-model="noteDraft"
                  type="text"
                  class="field-input h-7 flex-1 text-[12px]"
                  :placeholder="t('cli.notePlaceholder')"
                  @keydown.enter.prevent="saveNote"
                  @keydown.esc.stop="noteEditing = false"
                />
                <button type="button" class="focus-ring rounded-[6px] text-[11.5px] text-accent hover:opacity-80" @click="saveNote">
                  {{ t("cli.noteSave") }}
                </button>
              </span>
            </div>
          </div>
        </div>

        <!-- 右：操作（扁平 hover 行，备忘录语言；标题栏集成列下轮 IA） -->
        <div class="w-[220px] shrink-0">
          <p class="mb-1.5 px-2 text-[12px] font-semibold text-ink-secondary">{{ t("cli.actions") }}</p>
          <div class="flex flex-col gap-px">
            <button
              v-for="action in detailActions"
              :key="action.id"
              type="button"
              class="flex w-full items-center gap-2.5 rounded-[6px] px-2 py-[7px] text-left text-[12.5px] text-ink transition-colors hover:bg-fill-active"
              @click="runAction(action.id)"
            >
              <component :is="action.icon" class="h-3.5 w-3.5 shrink-0 text-ink-muted" aria-hidden="true" />
              {{ action.label }}
            </button>
          </div>
        </div>
      </div>
    </div>

    <!-- 扫描中（首次清单未就绪 ≠ 空结果，不能闪"未发现工具"误导） -->
    <div
      v-else-if="store.tools.length === 0 && (store.scanning || !store.loaded)"
      class="flex flex-1 items-center justify-center p-8"
    >
      <div class="flex flex-col items-center gap-2 text-center">
        <Loader2 class="h-6 w-6 animate-spin text-ink-muted" :stroke-width="1.5" />
        <div class="text-[13px] font-medium text-ink-secondary">{{ t("cli.scanning") }}</div>
        <p class="text-[12px] text-ink-muted">{{ t("cli.scanningHint") }}</p>
      </div>
    </div>

    <!-- 空结果（扫完仍空）或筛选/搜索无命中 -->
    <div v-else-if="filtered.length === 0" class="flex flex-1 items-center justify-center p-8">
      <div class="flex flex-col items-center gap-1.5 text-center">
        <div class="mb-3 flex h-12 w-12 items-center justify-center rounded-[12px] bg-fill-active text-ink-muted">
          <Wrench class="h-6 w-6" :stroke-width="1.5" />
        </div>
        <div class="text-[13px] font-medium text-ink-secondary">
          {{ store.tools.length === 0 ? t("cli.emptyTitle") : t("app.noMatch", { query: search }) }}
        </div>
        <p v-if="store.tools.length === 0" class="text-[12px] text-ink-muted">{{ t("cli.emptyHint") }}</p>
      </div>
    </div>

    <!-- 卡片网格（规格对齐 ProjectCard：150px 等高、hairline、hover 只加阴影加深边） -->
    <div
      v-else-if="props.viewForm === 'card'"
      class="@container min-h-0 flex-1 overflow-y-auto p-3 [mask-image:linear-gradient(to_bottom,transparent_0,black_10px,black_calc(100%-10px),transparent)]"
    >
      <div class="grid grid-cols-1 gap-3.5 @[460px]:grid-cols-2 @[720px]:grid-cols-3">
        <article
          v-for="entry in filtered"
          :key="entry.tool.key"
          class="flex min-h-[150px] cursor-pointer flex-col justify-between overflow-hidden rounded-[12px] border-[0.5px] border-hairline bg-card-bg p-4 transition-[box-shadow,border-color] duration-150 hover:border-hairline-strong hover:shadow-[var(--nt-shadow-card-hover)] focus-visible:border-hairline-strong focus-visible:shadow-[var(--nt-shadow-card-hover)] focus-visible:ring-2 focus-visible:ring-accent focus-visible:outline-none"
          :class="entry.status === 'ignored' ? 'opacity-55' : ''"
          :aria-label="entry.tool.name"
          tabindex="0"
          @click="openDetail(entry.tool.key)"
          @keydown.enter.self="openDetail(entry.tool.key)"
        >
          <div>
            <div class="mb-3 flex items-start justify-between gap-2">
              <p class="flex min-w-0 items-center gap-[5px] text-[14px] font-semibold text-ink" :title="entry.tool.path">
                <!-- 置顶槽位：固定宽度，未置顶保留空位，名称不跳动 -->
                <span class="inline-flex h-3.5 w-3.5 shrink-0 items-center justify-center">
                  <Pin v-if="entry.pinned" class="h-[11px] w-[11px] text-ink-muted" aria-hidden="true" />
                </span>
                <span class="truncate">{{ entry.tool.name }}</span>
              </p>
              <span class="inline-flex shrink-0 items-center gap-[5px] whitespace-nowrap text-[11px] font-medium" :class="STATUS_META[entry.status].labelCls">
                <span class="h-[7px] w-[7px] shrink-0 rounded-full" :class="STATUS_META[entry.status].dot" />
                {{ t(STATUS_META[entry.status].label) }}
              </span>
            </div>
            <!-- 来源 + 版本：label 12px secondary、值 mono 11.5 semibold（项目卡片字段行同规格） -->
            <div class="space-y-1 text-[12px] text-ink-secondary">
              <div class="flex items-center gap-2 overflow-hidden whitespace-nowrap">
                <span class="shrink-0">{{ SOURCE_META[entry.tool.source].label }}</span>
                <template v-if="entry.status === 'update_available' && entry.tool.latest">
                  <span class="font-mono text-[11.5px] font-semibold text-ink">{{ entry.tool.version ?? t("cli.versionUnknown") }}</span>
                  <span class="shrink-0 text-ink-muted">→</span>
                  <span class="font-mono text-[11.5px] font-semibold text-accent">{{ entry.tool.latest }}</span>
                </template>
                <template v-else-if="entry.tool.version">
                  <span class="font-mono text-[11.5px] font-semibold text-ink">{{ entry.tool.version }}</span>
                  <span v-if="!entry.tool.latest" class="shrink-0 text-[11px] text-ink-muted">{{ t("cli.notChecked") }}</span>
                </template>
                <span v-else class="shrink-0 text-[11px] text-ink-muted">{{ t("cli.versionUnknown") }}</span>
              </div>
              <div class="truncate text-[11px] leading-[16px] text-ink-muted" :title="entry.note">
                {{ usedText(entry.tool) }} · {{ t("cli.installedOn", { when: relDate(entry.tool.installed_at_ms) || t("cli.lastUsedUnknown") }) }}
              </div>
            </div>
          </div>

          <!-- 操作行：共享 .control-btn（v5 §6 中性钮）+ 归因（推断/未知不上卡） -->
          <div class="flex items-center gap-2 pt-2.5">
            <button
              type="button"
              class="control-btn"
              :disabled="store.checking"
              :title="t('cli.checkAllUpdates')"
              tabindex="-1"
              @click.stop="checkAll()"
            >
              <RefreshCw class="h-3.5 w-3.5" aria-hidden="true" />
            </button>
            <span class="flex min-w-0 items-center gap-1 truncate text-[11px] text-ink-muted">
              <Sparkles v-if="entry.tool.attribution.kind === 'agent'" class="h-[11px] w-[11px] shrink-0" aria-hidden="true" />
              {{ attribCard(entry.tool) }}
            </span>
          </div>
        </article>
      </div>
    </div>

    <!-- 列表形态：备忘录式行（圆角 hover 填充、无行间分隔线，对齐项目列表） -->
    <div v-else class="flex min-h-0 min-w-0 flex-1 flex-col">
      <div class="mx-3 flex shrink-0 items-center gap-4 border-b-[0.5px] border-hairline py-[9px] pl-3 pr-4 text-[11px] font-semibold tracking-[0.2px] text-ink-muted">
        <span class="flex w-[14px] shrink-0 justify-center" aria-hidden="true" />
        <span class="min-w-0 flex-[1.5] truncate">{{ t("cli.colName") }}</span>
        <span class="w-[88px] shrink-0">{{ t("cli.colSource") }}</span>
        <span class="w-[165px] shrink-0">{{ t("cli.colVersion") }}</span>
        <span class="w-[100px] shrink-0">{{ t("cli.colLastUsed") }}</span>
        <span class="w-[110px] shrink-0">{{ t("cli.colInstaller") }}</span>
      </div>
      <div class="min-h-0 flex-1 overflow-y-auto [mask-image:linear-gradient(to_bottom,transparent_0,black_10px,black_calc(100%-10px),transparent)]">
        <div
          v-for="entry in filtered"
          :key="entry.tool.key"
          class="mx-3 my-[2px] flex cursor-pointer items-center gap-4 rounded-[8px] py-[10px] pl-3 pr-4 hover:bg-fill-active"
          :class="entry.status === 'ignored' ? 'opacity-55' : ''"
          role="button"
          :aria-label="entry.tool.name"
          tabindex="0"
          @click="openDetail(entry.tool.key)"
          @keydown.enter.self="openDetail(entry.tool.key)"
        >
          <span class="flex w-[14px] shrink-0 justify-center" aria-hidden="true">
            <Pin v-if="entry.pinned" class="h-3 w-3 self-center text-ink-muted" />
          </span>
          <span class="flex min-w-0 flex-[1.5] flex-col">
            <span class="flex items-center gap-2 overflow-hidden whitespace-nowrap">
              <span class="truncate text-[12.5px] font-semibold text-ink">{{ entry.tool.name }}</span>
              <span class="shrink-0 text-[11px] font-medium" :class="STATUS_META[entry.status].labelCls">{{ t(STATUS_META[entry.status].label) }}</span>
            </span>
            <span class="mt-px h-[13px] truncate text-[11px] leading-[13px] text-ink-muted" :class="entry.note ? '' : 'font-mono'">
              {{ entry.note ?? (entry.tool.package && entry.tool.package !== entry.tool.name ? entry.tool.package : "") }}
            </span>
          </span>
          <span class="w-[88px] shrink-0 truncate text-[12px] text-ink-secondary">{{ SOURCE_META[entry.tool.source].label }}</span>
          <span class="w-[165px] shrink-0 truncate font-mono text-[11.5px] text-ink-secondary">
            <template v-if="entry.status === 'update_available' && entry.tool.latest">
              {{ entry.tool.version }} → <span class="font-semibold text-accent">{{ entry.tool.latest }}</span>
            </template>
            <template v-else-if="entry.tool.version">{{ entry.tool.version }}<span v-if="!entry.tool.latest"> · {{ t("cli.notChecked") }}</span></template>
            <template v-else>{{ t("cli.versionUnknown") }}</template>
          </span>
          <span class="w-[100px] shrink-0 truncate text-[11.5px] text-ink-muted">{{ relDate(entry.tool.last_used_at_ms) || t("cli.lastUsedUnknown") }}</span>
          <span class="flex w-[110px] shrink-0 items-center gap-1 truncate text-[11px] text-ink-muted">
            <Sparkles v-if="entry.tool.attribution.kind === 'agent'" class="h-[11px] w-[11px] shrink-0" aria-hidden="true" />
            {{ attribCard(entry.tool) }}
          </span>
        </div>
      </div>
    </div>

    <!-- 归因修正 sheet -->
    <Teleport to="body">
      <div
        v-if="attrFixOpen"
        class="fixed inset-0 z-50 flex items-start justify-center bg-[var(--nt-overlay)] pt-[76px]"
        role="dialog"
        :aria-label="t('cli.attrFixTitle')"
        @click.self="attrFixOpen = false"
      >
        <div class="w-[430px] max-w-[88vw] rounded-[12px] border-[0.5px] border-hairline-strong bg-card-bg p-5 shadow-[var(--nt-shadow-float)]">
          <p class="mb-0.5 text-[15px] font-bold text-ink">{{ t("cli.attrFixTitle") }}</p>
          <p class="mb-4 text-[12px] leading-relaxed text-ink-muted">{{ t("cli.attrFixDesc") }}</p>
          <label class="mb-2 flex cursor-pointer items-center gap-2.5 rounded-[6px] border-[0.5px] border-hairline-strong px-3 py-2 text-[12.5px] text-ink transition-colors hover:bg-fill">
            <input v-model="attrChoice" type="radio" value="mine" style="accent-color: var(--nt-accent)" />
            {{ t("cli.attrMine") }}
            <span class="ml-auto text-[11px] text-ink-muted">{{ t("cli.attrMineDesc") }}</span>
          </label>
          <label class="mb-2 flex cursor-pointer items-center gap-2.5 rounded-[6px] border-[0.5px] border-hairline-strong px-3 py-2 text-[12.5px] text-ink transition-colors hover:bg-fill">
            <input v-model="attrChoice" type="radio" value="ai" style="accent-color: var(--nt-accent)" />
            {{ t("cli.attrAi") }}
            <span class="ml-auto text-[11px] text-ink-muted">{{ t("cli.attrAiDesc") }}</span>
          </label>
          <div v-if="attrChoice === 'ai'" class="mb-2 ml-1 mr-1">
            <input v-model="attrAgentName" type="text" class="field-input h-8 text-[12.5px]" :placeholder="t('cli.attrAgentPlaceholder')" :aria-label="t('cli.attrAgentName')" />
          </div>
          <label class="flex cursor-pointer items-center gap-2.5 rounded-[6px] border-[0.5px] border-hairline-strong px-3 py-2 text-[12.5px] text-ink transition-colors hover:bg-fill">
            <input v-model="attrChoice" type="radio" value="unknown" style="accent-color: var(--nt-accent)" />
            {{ t("cli.attrUnknown") }}
            <span class="ml-auto text-[11px] text-ink-muted">{{ t("cli.attrUnknownDesc") }}</span>
          </label>
          <div class="mt-4 flex justify-end gap-2">
            <button type="button" class="btn-secondary h-8" @click="attrFixOpen = false">{{ t("common.cancel") }}</button>
            <button type="button" class="btn-primary h-8 px-4" @click="saveAttrFix">{{ t("cli.save") }}</button>
          </div>
        </div>
      </div>
    </Teleport>
  </div>
</template>
