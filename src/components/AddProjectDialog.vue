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
  /** Access-mode choice (mapped to url/url_auto/no_ui on submit; not sent with the form) */
  openWith: "auto" | "url" | "none"
}

/** The three crash-restart policies (product doc, module C) */
const RESTART_OPTIONS: {
  value: RestartPolicy
  labelKey: "dialog.restartNever" | "dialog.restartOnFailure" | "dialog.restartAlways"
}[] = [
  { value: "never", labelKey: "dialog.restartNever" },
  { value: "on_failure", labelKey: "dialog.restartOnFailure" },
  { value: "always", labelKey: "dialog.restartAlways" },
]

/** Common start-command chips (click to fill in; three high-frequency samples from the finalized prototype) */
const COMMAND_CHIPS = ["npm run dev", "cargo run", "python main.py"]

const props = defineProps<{
  submitting: boolean
  error: string | null
  /** Edit mode: a config with an id prefills and switches to "edit project"; without an id it's treated as a template prefill */
  initial?: ProjectConfig | null
  /** Command detection source (brought in by the "open existing project" flow); when non-null an annotation shows under the command */
  commandSource?: string | null
}>()

/** Edit detection uses the real id: new/template/drag-prefilled entries have an empty id and must show "add project" */
const isEditing = computed(() => !!props.initial?.id)

/** Detection annotation: updates live as "Browse" changes the directory */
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

// ---------- Access mode (launch and access decoupled; three open_with tiers) ----------
// auto = the engine learns from service output (url kept, url_auto=true, keeps
// tracking new ports); url = manual entry (url_auto=false, never overwritten
// by learning); none = no-UI service (no_ui=true: no learning/probing, no
// "Open" in the UI). Edit-state mapping: no_ui → none; url_auto → auto; the
// rest (manual/unset) → url, or auto when empty
const openWith = computed<"auto" | "url" | "none">({
  get: () => (form.openWith === "url" || form.openWith === "none" ? form.openWith : "auto"),
  set: (v) => {
    form.openWith = v
  },
})

// ---------- Env-var row editor (replaces a textarea): sensitive values masked,
// whole .env blocks import via paste. Rows are the single editing source of
// truth, serialized back into form.envRaw for the existing submit pipeline ----------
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

/** Sensitive keys (matching KEY/TOKEN/SECRET/PASSWORD) get masked values —
 *  storage is plain local JSON, so the UI should at least hide them */
function isSensitive(key: string): boolean {
  return /key|token|secret|password/i.test(key)
}

const envKeyInput = ref<HTMLInputElement | null>(null)

function addEnvRow() {
  envRows.value.push({ key: "", value: "" })
  nextTick(() => envKeyInput.value?.focus())
}

/** Pasting a whole .env into a Key cell imports it in bulk: skips blank
 *  lines/comments/lines without =, strips the export prefix and wrapping
 *  quotes; the first entry fills the current empty row, the rest append */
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

// ---------- Path blur validation: non-empty but not absolute-path-shaped gets a one-line correction hint ----------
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

// ---------- More options fold + right-side summary ----------
// Edit mode expands by default only when there's content (tags/env vars);
// `?.length !== 0` is always true for undefined (a review caught it: editing
// a project with no tags and no env vars wrongly expanded the section)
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

/** Primary button gating: stays disabled until path and start command are ready */
const canSubmit = computed(() => form.path.trim().length > 3 && form.command.trim().length > 0)

const pathInput = ref<HTMLInputElement | null>(null)

/** System directory picker: after choosing, carry over the project name
 * (directory name) and re-detect the start command (overwrite and annotate
 * the source only on a hit; clear the old annotation on a miss) */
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
  // The openWith tier goes out with the form; validateForm maps it to
  // url/url_auto/no_ui: auto keeps the prefilled learned url (url_auto=true
  // keeps tracking); url is manual; none means no access at all
  emit("submit", { ...form })
}

function onKeydown(e: KeyboardEvent) {
  // Layering gate: while the subproject picker is still mounted underneath, Esc closes only the topmost form
  if (e.key === "Escape" && isTopmost()) emit("close")
}

// Validation errors appear at the end of the scrollable area: scroll them into view, otherwise users think "clicking did nothing"
const errorRef = ref<HTMLElement | null>(null)

watch(
  () => props.error,
  async (has) => {
    if (!has) return
    await nextTick()
    errorRef.value?.scrollIntoView({ block: "nearest", behavior: "smooth" })
  },
)

// Accessibility baseline: role=dialog + focus trap + focus returned on close; initial focus lands on the path input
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
        <!-- No X close button (native sheet convention: closing goes through
             the "Submit / Cancel" pair only; Esc means cancel; the modal focus
             trap is built in) -->
        <div class="mb-4 text-[15px] font-semibold text-ink">
          {{ isEditing ? t("dialog.editTitle") : t("dialog.addTitle") }}
        </div>

        <form class="flex min-h-0 flex-1 flex-col" @submit.prevent="onSubmit">
          <!-- p-0.5 -m-0.5: the field focus ring (2px accent halo) bleeds
               2px on all sides while the overflow container clips at the
               content-box edge — the equal negative margin pushes the clip
               boundary out 2px without moving the content, giving the ring
               room to draw -->
          <div class="min-h-0 flex-1 space-y-4 overflow-y-auto p-0.5 -m-0.5">
            <!-- Field order targets non-terminal users: first where (path,
                 auto-carrying the name), then how to run (command + chips);
                 the access mode is its own section (launch and access
                 decoupled); low-frequency note/restart/tags/env vars fold away -->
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
                class="field-input field-input-soft"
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

            <!-- More options fold: note/auto-restart/tags/env vars; summary on the row's right -->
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
                        class="field-input field-input-soft"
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

            <!-- Error strip: role=alert ensures screen reader announcement; it appears inside the scroll area, and the watch scrolls to it to avoid "clicking did nothing" -->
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
