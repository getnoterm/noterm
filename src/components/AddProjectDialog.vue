<script setup lang="ts">
import { FolderOpen, X } from "@lucide/vue"
import { open } from "@tauri-apps/plugin-dialog"
import { computed, nextTick, onBeforeUnmount, onMounted, reactive, ref, watch } from "vue"
import InfoTip from "@/components/InfoTip.vue"
import SegGroup from "@/components/SegGroup.vue"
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
  tagsRaw: string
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
        tagsRaw: (props.initial.tags ?? []).join(", "),
      }
    : {
        name: "",
        note: "",
        path: "",
        command: "",
        envRaw: "",
        url: "",
        restart: "never",
        tagsRaw: "",
      },
)

const pathInput = ref<HTMLInputElement | null>(null)

/** 系统目录选择器：选定目录后顺手带出项目名（目录名），
 * 并重新识别启动命令（识别到才覆盖并标注来源，识别不到清掉旧标注） */
async function pickDirectory() {
  const selected = await open({ directory: true, multiple: false, title: t("dialog.pickDir") })
  if (typeof selected !== "string") return
  form.path = selected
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
  emit("submit", {
    name: form.name,
    note: form.note,
    path: form.path,
    command: form.command,
    envRaw: form.envRaw,
    url: form.url,
    restart: form.restart,
    tagsRaw: form.tagsRaw,
  })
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

// 无障碍基线：role=dialog + 焦点陷阱 + 关闭后焦点归还；首焦点落在名称输入框
const panelRef = ref<HTMLElement | null>(null)
const nameInput = ref<HTMLInputElement | null>(null)

const { isTopmost } = useModalFocus(panelRef, () => nameInput.value?.focus())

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
        class="modal-panel flex max-h-full w-[460px] flex-col rounded-[16px] border-[0.5px] border-hairline bg-card-bg p-6 shadow-[var(--nt-shadow-float)]"
        role="dialog"
        aria-modal="true"
        :aria-label="isEditing ? t('dialog.editTitle') : t('dialog.addTitle')"
      >
        <div class="mb-5 flex shrink-0 items-center justify-between">
          <div class="text-[15px] font-semibold text-ink">
            {{ isEditing ? t("dialog.editTitle") : t("dialog.addTitle") }}
          </div>
          <button type="button" class="icon-btn" :title="t('common.close')" :aria-label="t('common.close')" @click="emit('close')">
            <X class="h-4 w-4" />
          </button>
        </div>

        <form class="flex min-h-0 flex-1 flex-col" @submit.prevent="onSubmit">
          <!-- p-0.5 -m-0.5：字段聚焦环（2px accent 外圈）向四方出界 2px，
               而 overflow 容器会在内容盒边缘裁切（输入框 w-full 铺满宽度，
               环的左右两端被剪成直线）——等量负外边距把裁切边界外扩 2px，
               内容位置不变，环有处可画 -->
          <div class="min-h-0 flex-1 space-y-4 overflow-y-auto p-0.5 -m-0.5">
          <!-- 字段顺序面向"不懂终端"的用户：先说这是什么（名称）、在哪里（路径）、怎么打开（URL），
               需要终端知识的启动命令后置并标注可留空 -->
          <div>
            <label class="field-label" for="np-name">{{ t("dialog.name") }}</label>
            <input
              id="np-name"
              ref="nameInput"
              v-model="form.name"
              type="text"
              class="field-input"
              :placeholder="t('dialog.namePh')"
              autocomplete="off"
              spellcheck="false"
            />
          </div>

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
            <label class="field-label" for="np-path">{{ t("dialog.path") }}</label>
            <div class="flex gap-2">
              <input
                id="np-path"
                ref="pathInput"
                v-model="form.path"
                type="text"
                class="field-input min-w-0 flex-1 font-mono text-[12px]"
                :placeholder="t('dialog.pathPh')"
                autocomplete="off"
                spellcheck="false"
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
          </div>

          <div>
            <div class="mb-1.5 flex items-center gap-1">
              <label class="text-[12px] font-medium text-ink-secondary" for="np-url">{{
                t("dialog.urlLabel")
              }}</label>
              <InfoTip :text="t('dialog.urlHint')" />
            </div>
            <input
              id="np-url"
              v-model="form.url"
              type="text"
              class="field-input font-mono text-[12px]"
              placeholder="http://localhost:5173"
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
              class="field-input font-mono text-[12px]"
              :placeholder="t('dialog.commandPh')"
              autocomplete="off"
              spellcheck="false"
            />
            <p v-if="source" class="mt-1 text-[11px] text-ink-muted">
              {{ t("dialog.detected", { source }) }}
            </p>
          </div>

          <div>
            <label class="field-label">{{ t("dialog.restartLabel") }}</label>
            <SegGroup
              v-model="form.restart"
              fill
              item-class="h-7 text-center"
              :options="RESTART_OPTIONS.map((o) => ({ value: o.value, label: t(o.labelKey) }))"
            />
          </div>

          <div>
            <div class="mb-1.5 flex items-center gap-1">
              <label class="text-[12px] font-medium text-ink-secondary" for="np-tags">{{
                t("dialog.tagsLabel")
              }}</label>
              <InfoTip :text="t('dialog.tagsHint')" />
            </div>
            <input
              id="np-tags"
              v-model="form.tagsRaw"
              type="text"
              class="field-input"
              :placeholder="t('dialog.tagsPh')"
              autocomplete="off"
              spellcheck="false"
            />
          </div>

          <div>
            <div class="mb-1.5 flex items-center gap-1">
              <label class="text-[12px] font-medium text-ink-secondary" for="np-env">{{
                t("dialog.envLabel")
              }}</label>
              <InfoTip :text="t('dialog.envHint')" />
            </div>
            <textarea
              id="np-env"
              v-model="form.envRaw"
              rows="3"
              class="field-input resize-none font-mono text-[11px]"
              :placeholder="t('dialog.envPh')"
              spellcheck="false"
            />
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
            <button type="submit" class="btn-primary px-5" :disabled="submitting">
              {{ submitting ? (isEditing ? t("dialog.saving") : t("dialog.adding")) : isEditing ? t("dialog.save") : t("dialog.add") }}
            </button>
          </div>
        </form>
      </div>
    </div>
  </Teleport>
</template>
