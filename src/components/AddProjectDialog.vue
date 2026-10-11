<script setup lang="ts">
import { ChevronRight, FolderOpen, Plus, X } from "@lucide/vue"
import { open } from "@tauri-apps/plugin-dialog"
import { computed, nextTick, onBeforeUnmount, onMounted, reactive, ref, watch } from "vue"
import InfoTip from "@/components/InfoTip.vue"
import SegGroup from "@/components/SegGroup.vue"
import TagInput from "@/components/TagInput.vue"
import { api } from "@/lib/commands"
import { t } from "@/lib/i18n"
import { useModalFocus } from "@/lib/modalA11y"
import type { ProjectConfig, RestartPolicy } from "@/lib/types"

export interface AddProjectForm {
  name: string
  note: string
  path: string
  command: string
  envRaw: string
  url: string
  restart: RestartPolicy
  tags: string[]
  /** 访问方式档位（提交时映射 url/url_auto/no_ui；不随表单外发） */
  openWith: "auto" | "url" | "none"
}

/** 崩溃自动重启的三档策略（产品文档 模块 C） */
const RESTART_OPTIONS: {
  value: RestartPolicy
  labelKey: "dialog.restartNever" | "dialog.restartOnFailure" | "dialog.restartAlways"
}[] = [
  { value: "never", labelKey: "dialog.restartNever" },
  { value: "on_failure", labelKey: "dialog.restartOnFailure" },
  { value: "always", labelKey: "dialog.restartAlways" },
]

/** 常用启动命令快捷片（点击填入；来自原型定稿的三个高频样例） */
const COMMAND_CHIPS = ["npm run dev", "cargo run", "python main.py"]

const props = defineProps<{
  submitting: boolean
  error: string | null
  /** 编辑模式：传入带 id 的配置则预填并切换为"编辑项目"；不带 id 视为模板预填 */
  initial?: ProjectConfig | null
  /** 命令识别来源（"打开已有项目"流程带入），非空时命令下方显示识别标注 */
  commandSource?: string | null
}>()

/** 编辑判定看真实 id：新建/模板/拖入预填的 id 是空串，必须显示"添加项目" */
const isEditing = computed(() => !!props.initial?.id)

/** 识别标注：随"浏览"换目录实时更新 */
const source = ref(props.commandSource ?? null)

const emit = defineEmits<{ close: []; submit: [form: AddProjectForm] }>()

function envToRaw(env: Record<string, string>): string {
  return Object.entries(env)
    .map(([k, v]) => `${k}=${v}`)
    .join("\n")
}

const form = reactive<AddProjectForm>(
  props.initial
    ? {
        name: props.initial.name,
        note: props.initial.note ?? "",
        path: props.initial.path,
        command: props.initial.command,
        envRaw: envToRaw(props.initial.env),
        url: props.initial.url ?? "",
        restart: props.initial.restart ?? "never",
        tags: props.initial.tags ?? [],
        openWith: props.initial.no_ui
          ? "none"
          : props.initial.url_auto
            ? "auto"
            : props.initial.url
              ? "url"
              : "auto",
      }
    : {
        name: "",
        note: "",
        path: "",
        command: "",
        envRaw: "",
        url: "",
        restart: "never",
        tags: [],
        openWith: "auto",
      },
)

// ---------- 访问方式（启动与访问解耦，原型 open_with 三档）----------
// auto = 引擎从服务输出学习（url 保留、url_auto=true，可继续跟踪新端口）；
// url = 手动填写（url_auto=false，永不被学习覆盖）；none = 无界面服务
// （no_ui=true：不学习/不探测，UI 不出「打开」）。
// 编辑态归位：no_ui → none；url_auto → auto；其余（手填/未配）→ url/auto 无值时归 auto
const openWith = computed<"auto" | "url" | "none">({
  get: () => (form.openWith === "url" || form.openWith === "none" ? form.openWith : "auto"),
  set: (v) => {
    form.openWith = v
  },
})

// ---------- 环境变量行编辑器（替代 textarea）：敏感键值打码、.env 整段粘贴
// 导入。行是唯一编辑事实源，序列化回 form.envRaw 供既有提交链路复用 ----------
type EnvRow = { key: string; value: string }
const envRows = ref<EnvRow[]>(parseEnvRows(form.envRaw))

function parseEnvRows(raw: string): EnvRow[] {
  return raw
    .split("\n")
    .filter((l) => l.trim() && l.includes("="))
    .map((l) => {
      const eq = l.indexOf("=")
      return { key: l.slice(0, eq), value: l.slice(eq + 1) }
    })
}

watch(
  envRows,
  (rows) => {
    form.envRaw = rows
      .filter((r) => r.key.trim())
      .map((r) => `${r.key}=${r.value}`)
      .join("\n")
  },
  { deep: true },
)

/** 敏感键（KEY/TOKEN/SECRET/PASSWORD 命中）值打码——本地 JSON 明文存储，
 *  UI 至少遮盖（原型批注同口径） */
function isSensitive(key: string): boolean {
  return /key|token|secret|password/i.test(key)
}

const envKeyInput = ref<HTMLInputElement | null>(null)

function addEnvRow() {
  envRows.value.push({ key: "", value: "" })
  nextTick(() => envKeyInput.value?.focus())
}

/** 整段 .env 粘贴进 Key 即批量导入：跳过空行/注释/无 = 行，剥 export 前缀、
 *  去包裹引号；首行填当前空行，其余追加 */
function onEnvKeyPaste(row: EnvRow, e: ClipboardEvent) {
  const text = e.clipboardData?.getData("text") ?? ""
  if (!text || (!text.includes("\n") && !text.includes("="))) return
  const parsed: EnvRow[] = []
  for (const line of text.split("\n")) {
    const l = line.trim()
    if (!l || l.startsWith("#") || !l.includes("=")) continue
    const stripped = l.startsWith("export ") ? l.slice(7) : l
    const eq = stripped.indexOf("=")
    const key = stripped.slice(0, eq).trim()
    if (!key) continue
    let value = stripped.slice(eq + 1).trim()
    if (
      (value.startsWith('"') && value.endsWith('"')) ||
      (value.startsWith("'") && value.endsWith("'"))
    ) {
      value = value.slice(1, -1)
    }
    parsed.push({ key, value })
  }
  if (parsed.length === 0) return
  e.preventDefault()
  if (!row.key.trim()) envRows.value.splice(envRows.value.indexOf(row), 1)
  envRows.value.push(...parsed)
}

// ---------- 路径失焦校验：非空但不像绝对路径时给一句修正提示 ----------
const pathInvalid = ref(false)

function checkPath() {
  const v = form.path.trim()
  pathInvalid.value = v.length > 0 && !/^(\/|~\/)/.test(v)
}

const pathHint = computed(() => {
  if (pathInvalid.value) return t("dialog.pathInvalid")
  if (source.value) return t("dialog.detected", { source: source.value })
  return t("dialog.pathHint")
})

// ---------- More options 折叠 + 右侧摘要 ----------
// 编辑态有内容（标签/环境变量）才默认展开；`?.length !== 0` 在 undefined 时
// 恒真（2026-10-11 审查抓到：无标签无环境变量的项目编辑时折叠区错误展开）
const moreOpen = ref(
  props.initial
    ? (props.initial.tags?.length ?? 0) > 0 || Object.keys(props.initial.env).length > 0
    : false,
)

const moreSummary = computed(() => {
  const parts: string[] = []
  if (form.restart === "never") parts.push(t("dialog.sumNoRestart"))
  else if (form.restart === "on_failure") parts.push(t("dialog.sumRestartFailure"))
  else parts.push(t("dialog.sumRestartAlways"))
  if (form.tags.length > 0) parts.push(t("dialog.sumTags", { n: form.tags.length }))
  const envCount = envRows.value.filter((r) => r.key.trim()).length
  if (envCount > 0) parts.push(t("dialog.sumVars", { n: envCount }))
  if (form.note.trim()) parts.push(t("dialog.sumNote"))
  return parts.join(" · ")
})

/** 主按钮门控（原型）：路径与启动命令就绪前保持灰 */
const canSubmit = computed(() => form.path.trim().length > 3 && form.command.trim().length > 0)

const pathInput = ref<HTMLInputElement | null>(null)

/** 系统目录选择器：选定目录后顺手带出项目名（目录名），
 * 并重新识别启动命令（识别到才覆盖并标注来源，识别不到清掉旧标注） */
async function pickDirectory() {
  const selected = await open({ directory: true, multiple: false, title: t("dialog.pickDir") })
  if (typeof selected !== "string") return
  form.path = selected
  pathInvalid.value = false
  if (!form.name.trim()) {
    form.name = selected.split("/").filter(Boolean).pop() ?? ""
  }
  const detected = await api.detectProjectCommand(selected).catch(() => null)
  if (detected) {
    form.command = detected.command
    source.value = detected.source
  } else {
    source.value = null
  }
  pathInput.value?.focus()
}

function onSubmit() {
  if (!canSubmit.value) return
  // openWith 档位随表单外发，validateForm 映射 url/url_auto/no_ui：
  // auto 保留预填的已学 url（url_auto=true 继续跟踪）；url 手填；none 整档无访问
  emit("submit", { ...form })
}

function onKeydown(e: KeyboardEvent) {
  // 叠层闸门：子项目选择器仍在底层挂载时，Esc 只关最上层的表单
  if (e.key === "Escape" && isTopmost()) emit("close")
}

// 校验错误出现在可滚动区末尾：出现时滚入视野，否则用户以为"点了没反应"
const errorRef = ref<HTMLElement | null>(null)

watch(
  () => props.error,
  async (has) => {
    if (!has) return
    await nextTick()
    errorRef.value?.scrollIntoView({ block: "nearest", behavior: "smooth" })
  },
)

// 无障碍基线：role=dialog + 焦点陷阱 + 关闭后焦点归还；首焦点落在路径输入框
const panelRef = ref<HTMLElement | null>(null)
const nameInput = ref<HTMLInputElement | null>(null)
const firstFieldInput = ref<HTMLInputElement | null>(null)

const { isTopmost } = useModalFocus(panelRef, () =>
  (props.initial ? nameInput.value : firstFieldInput.value)?.focus(),
)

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
        class="modal-panel flex max-h-full w-[480px] flex-col rounded-[16px] border-[0.5px] border-hairline bg-card-bg p-6 shadow-[var(--nt-shadow-float)]"
        role="dialog"
        aria-modal="true"
        :aria-label="isEditing ? t('dialog.editTitle') : t('dialog.addTitle')"
      >
        <!-- 无 X 关闭钮（2026-10-09 用户裁定：对齐原生 sheet 惯例，关闭只走
             「提交 / 取消」双钮；Esc 同取消语义，模态焦点陷阱内建） -->
        <div class="mb-4 text-[15px] font-semibold text-ink">
          {{ isEditing ? t("dialog.editTitle") : t("dialog.addTitle") }}
        </div>

        <form class="flex min-h-0 flex-1 flex-col" @submit.prevent="onSubmit">
          <!-- p-0.5 -m-0.5：字段聚焦环（2px accent 外圈）向四方出界 2px，
               而 overflow 容器会在内容盒边缘裁切——等量负外边距把裁切边界
               外扩 2px，内容位置不变，环有处可画 -->
          <div class="min-h-0 flex-1 space-y-4 overflow-y-auto p-0.5 -m-0.5">
            <!-- 字段顺序面向"不懂终端"的用户（原型定稿）：先说在哪里（路径，
                 选完自动带出名称）、怎么跑（命令 + 快捷片）；访问方式独立成
                 段（启动与访问解耦）；低频的备注/重启/标签/环境变量收进折叠 -->
            <div>
              <label class="field-label" for="np-path">{{ t("dialog.path") }}</label>
              <div class="flex gap-2">
                <input
                  id="np-path"
                  ref="firstFieldInput"
                  v-model="form.path"
                  type="text"
                  class="field-input field-input-soft min-w-0 flex-1 font-mono text-[12px]"
                  :class="pathInvalid ? 'border-status-error/55 bg-status-error/5' : ''"
                  placeholder="/Users/you/Projects/awesome-app"
                  autocomplete="off"
                  spellcheck="false"
                  @blur="checkPath"
                  @input="pathInvalid = false"
                />
                <button
                  type="button"
                  class="btn-secondary flex h-auto shrink-0 items-center gap-1.5"
                  :title="t('dialog.pickDir')"
                  @click="pickDirectory"
                >
                  <FolderOpen class="h-3.5 w-3.5" /> {{ t("dialog.browse") }}
                </button>
              </div>
              <p class="mt-1.5 text-[11.5px]" :class="pathInvalid ? 'text-status-error-deep' : 'text-ink-muted'">
                {{ pathHint }}
              </p>
            </div>

            <div>
              <label class="field-label" for="np-name">{{ t("dialog.name") }}</label>
              <input
                id="np-name"
                ref="nameInput"
                v-model="form.name"
                type="text"
                class="field-input"
                :placeholder="t('dialog.namePh2')"
                autocomplete="off"
                spellcheck="false"
              />
            </div>

            <div>
              <div class="mb-1.5 flex items-center gap-1">
                <label class="text-[12px] font-medium text-ink-secondary" for="np-command">{{
                  t("dialog.command")
                }}</label>
                <InfoTip :text="t('dialog.commandHint')" />
              </div>
              <input
                id="np-command"
                v-model="form.command"
                type="text"
                class="field-input field-input-soft font-mono text-[12px]"
                placeholder="npm run dev"
                autocomplete="off"
                spellcheck="false"
              />
              <div class="mt-2 flex flex-wrap gap-1.5">
                <button
                  v-for="chip in COMMAND_CHIPS"
                  :key="chip"
                  type="button"
                  class="rounded-full bg-fill px-[9px] py-[2px] font-mono text-[12px] text-ink-secondary transition-colors hover:bg-fill-hover hover:text-ink"
                  @click="form.command = chip"
                >
                  {{ chip }}
                </button>
              </div>
              <p class="mt-1.5 text-[11.5px] text-ink-muted">{{ t("dialog.commandHint2") }}</p>
            </div>

            <div>
              <div class="mb-1.5 flex items-center gap-1">
                <label class="text-[12px] font-medium text-ink-secondary" for="np-url">{{
                  t("dialog.openWith")
                }}</label>
                <InfoTip :text="t('dialog.openWithHint')" />
              </div>
              <SegGroup
                v-model="openWith"
                fill
                item-class="h-7 text-center"
                :options="[
                  { value: 'auto', label: t('dialog.openAuto') },
                  { value: 'url', label: t('dialog.openUrlOpt') },
                  { value: 'none', label: t('dialog.openNone') },
                ]"
              />
              <input
                v-if="openWith === 'url'"
                v-model="form.url"
                type="text"
                class="field-input field-input-soft mt-2 font-mono text-[12px]"
                placeholder="http://localhost:5173"
                autocomplete="off"
                spellcheck="false"
                :aria-label="t('dialog.urlLabel')"
              />
              <p class="mt-1.5 text-[11.5px] text-ink-muted">
                {{
                  openWith === "url"
                    ? t("dialog.openUrlHint")
                    : openWith === "none"
                      ? t("dialog.openNoneHint")
                      : t("dialog.openAutoHint")
                }}
              </p>
            </div>

            <!-- More options 折叠：备注/自动重启/标签/环境变量；行右侧摘要 -->
            <div class="border-t-[0.5px] border-hairline pt-1">
              <button
                type="button"
                class="flex w-full items-center gap-1.5 py-2 text-left text-[12.5px] font-medium text-ink-secondary transition-colors hover:text-ink"
                :aria-expanded="moreOpen"
                @click="moreOpen = !moreOpen"
              >
                <ChevronRight
                  class="h-3.5 w-3.5 shrink-0 transition-transform duration-200 ease-smooth"
                  :class="moreOpen ? 'rotate-90' : ''"
                  aria-hidden="true"
                />
                {{ t("dialog.moreOptions") }}
                <span class="ml-auto pr-0.5 text-[12px] font-normal text-ink-muted">
                  {{ moreSummary }}
                </span>
              </button>
              <div
                class="grid transition-[grid-template-rows] duration-200 ease-smooth"
                :class="moreOpen ? 'grid-rows-[1fr]' : 'grid-rows-[0fr]'"
              >
                <div class="min-h-0 overflow-hidden">
                  <div class="space-y-4 px-0.5 pb-1">
                    <div>
                      <label class="field-label" for="np-note">{{ t("dialog.noteLabel") }}</label>
                      <input
                        id="np-note"
                        v-model="form.note"
                        type="text"
                        class="field-input"
                        :placeholder="t('dialog.notePh')"
                        autocomplete="off"
                        spellcheck="false"
                      />
                    </div>

                    <div>
                      <label class="field-label">{{ t("dialog.restartLabel") }}</label>
                      <SegGroup
                        v-model="form.restart"
                        fill
                        item-class="h-7 text-center"
                        :options="RESTART_OPTIONS.map((o) => ({ value: o.value, label: t(o.labelKey) }))"
                      />
                      <p class="mt-1.5 text-[11.5px] text-ink-muted">{{ t("dialog.restartHint") }}</p>
                    </div>

                    <div>
                      <div class="mb-1.5 flex items-center gap-1">
                        <label class="text-[12px] font-medium text-ink-secondary" for="np-tags">{{
                          t("dialog.tagsLabel")
                        }}</label>
                        <InfoTip :text="t('dialog.tagsHint')" />
                      </div>
                      <TagInput
                        id="np-tags"
                        v-model="form.tags"
                        soft
                        :placeholder="t('dialog.tagsPh')"
                        :remove-template="t('dialog.tagsRemove')"
                      />
                    </div>

                    <div>
                      <div class="mb-1.5 flex items-center gap-1">
                        <label class="text-[12px] font-medium text-ink-secondary">{{
                          t("dialog.envLabel")
                        }}</label>
                        <InfoTip :text="t('dialog.envPasteHint')" />
                      </div>
                      <div
                        v-for="(row, i) in envRows"
                        :key="i"
                        class="mb-1.5 grid grid-cols-[1fr_1.3fr_28px] items-center gap-1.5"
                      >
                        <input
                          v-model="row.key"
                          type="text"
                          class="field-input field-input-soft font-mono text-[11.5px]"
                          placeholder="KEY"
                          autocomplete="off"
                          spellcheck="false"
                          :ref="(el) => { if (i === envRows.length - 1) envKeyInput = el as HTMLInputElement | null }"
                          @paste="onEnvKeyPaste(row, $event)"
                        />
                        <input
                          v-model="row.value"
                          :type="isSensitive(row.key) ? 'password' : 'text'"
                          class="field-input field-input-soft font-mono text-[11.5px]"
                          placeholder="value"
                          autocomplete="off"
                          spellcheck="false"
                        />
                        <button
                          type="button"
                          class="flex h-[30px] items-center justify-center rounded-[6px] text-ink-muted transition-colors hover:bg-fill-hover hover:text-ink"
                          :aria-label="t('dialog.removeVariable')"
                          @click="envRows.splice(i, 1)"
                        >
                          <X class="h-3.5 w-3.5" />
                        </button>
                      </div>
                      <button
                        type="button"
                        class="mt-0.5 flex items-center gap-1 text-[12.5px] font-medium text-ink-muted transition-colors hover:text-ink"
                        @click="addEnvRow"
                      >
                        <Plus class="h-3.5 w-3.5" aria-hidden="true" />
                        {{ t("dialog.addVariable") }}
                      </button>
                    </div>
                  </div>
                </div>
              </div>
            </div>

            <!-- 错误条：role=alert 保证读屏播报；出现在滚动区内，watch 里滚动定位避免"点了没反应" -->
            <p
              v-if="error"
              ref="errorRef"
              role="alert"
              class="rounded-[8px] bg-status-error/10 px-3 py-2 text-[12px] text-status-error-deep"
            >
              {{ error }}
            </p>
          </div>

          <div class="flex shrink-0 items-center justify-end gap-2 pt-4">
            <button type="button" class="btn-secondary h-8" :disabled="submitting" @click="emit('close')">
              {{ t("common.cancel") }}
            </button>
            <button
              type="submit"
              class="btn-primary px-5"
              :disabled="submitting || !canSubmit"
              :title="canSubmit ? undefined : t('dialog.needPathAndCommand')"
            >
              {{ submitting ? (isEditing ? t("dialog.saving") : t("dialog.adding")) : isEditing ? t("dialog.save") : t("dialog.add") }}
            </button>
          </div>
        </form>
      </div>
    </div>
  </Teleport>
</template>
