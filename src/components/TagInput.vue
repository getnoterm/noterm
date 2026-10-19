<script setup lang="ts">
import { X } from "@lucide/vue"
import { ref } from "vue"
import { parseTags } from "@/lib/form"

/** Tag input: pill chips + trailing input box, replacing comma-separated
 * string entry. Commit semantics match parseTags (ASCII/Chinese commas and
 * the enumeration comma as separators, trimmed and deduped); Enter confirms,
 * pastes split automatically, Backspace on empty input deletes the last
 * tag; i18n stays with the caller */
const props = defineProps<{
  modelValue: string[]
  /** The inner input's id: the outer label's for points at it */
  id?: string
  placeholder?: string
  /** The remove button's aria-label template; {tag} is replaced with the tag name */
  removeTemplate?: string
  /** Lighter shade (same semantics as the dialog's .field-input-soft) */
  soft?: boolean
}>()

const emit = defineEmits<{ "update:modelValue": [tags: string[]] }>()

const draft = ref("")
const inputEl = ref<HTMLInputElement | null>(null)
const focused = ref(false)
/** During IME composition (pinyin candidate open): Enter/separators are character-selection actions, not confirmation */
const composing = ref(false)

function addAll(candidates: string[]) {
  const fresh = candidates.filter((tag) => !props.modelValue.includes(tag))
  if (fresh.length) emit("update:modelValue", [...props.modelValue, ...fresh])
}

function commit() {
  if (!draft.value.trim()) return
  addAll(parseTags(draft.value))
  draft.value = ""
}

/** The committed input text (including the final string after IME composition ends): ending with a separator splits and commits in place */
function onInput() {
  if (composing.value) return
  if (/[,，、]$/.test(draft.value)) commit()
}

function onKeydown(e: KeyboardEvent) {
  if (e.isComposing || composing.value) return
  if (e.key === "Enter") {
    e.preventDefault() // don't bubble into a form submit; Enter only confirms the tag
    commit()
  } else if (e.key === "Backspace" && !draft.value && props.modelValue.length) {
    emit("update:modelValue", props.modelValue.slice(0, -1))
  }
}

function onPaste(e: ClipboardEvent) {
  const text = e.clipboardData?.getData("text") ?? ""
  if (!text) return
  // Plain words go through default insertion; batch text with separators/newlines is intercepted and split
  if (!/[,，、\n]/.test(text)) return
  e.preventDefault()
  addAll(parseTags(text))
}

function remove(tag: string) {
  emit(
    "update:modelValue",
    props.modelValue.filter((t) => t !== tag),
  )
  inputEl.value?.focus()
}

function removeLabel(tag: string) {
  return (props.removeTemplate ?? "{tag}").replace("{tag}", tag)
}

function onCompositionEnd() {
  composing.value = false
  onInput()
}

function onBlur() {
  focused.value = false
  commit()
}
</script>

<template>
  <!-- The container replicates .field-input's recessed feel and focus lift
       (gray base with a persistent hairline — a plain gray base vanishes on
       a translucent panel, see the corresponding comment in style.css); the
       focus ring is the same 2px accent halo. The outer overflow container
       already expanded 2px for the ring (AddProjectDialog p-0.5 -m-0.5) -->
  <div
    class="flex min-h-[30px] w-full flex-wrap items-center gap-1.5 rounded-[6px] border-[0.5px] px-2 py-1 transition-colors"
    :class="[
      soft ? 'bg-field-soft' : 'bg-field',
      focused
        ? 'border-transparent bg-field-focus shadow-[0_0_0_2px_var(--nt-accent)]'
        : 'border-hairline',
    ]"
    @click="inputEl?.focus()"
  >
    <!-- chip: white-based tokens floating on the recessed gray base — bg-fill
         chips collide with the bg-field container and melt into one gray
         (found while dogfooding); white base + hairline + primary text color
         make it read as "an object placed in the input" rather than a run of
         disabled text -->
    <span
      v-for="tag in modelValue"
      :key="tag"
      class="flex items-center gap-0.5 rounded-[6px] border-[0.5px] border-hairline bg-card-bg py-[3px] pl-2 pr-1 text-[12px] leading-[16px] font-medium text-ink"
    >
      {{ tag }}
      <button
        type="button"
        class="rounded-[4px] p-0.5 text-ink-muted transition-colors hover:bg-fill-hover hover:text-ink"
        :aria-label="removeLabel(tag)"
        @mousedown.prevent
        @click.stop="remove(tag)"
      >
        <X class="h-3 w-3" aria-hidden="true" />
      </button>
    </span>
    <input
      :id="id"
      ref="inputEl"
      v-model="draft"
      type="text"
      class="min-w-[96px] flex-1 bg-transparent py-0.5 text-[13px] text-ink outline-none placeholder:text-ink-muted"
      :placeholder="placeholder"
      autocomplete="off"
      spellcheck="false"
      @keydown="onKeydown"
      @input="onInput"
      @paste="onPaste"
      @compositionstart="composing = true"
      @compositionend="onCompositionEnd"
      @focus="focused = true"
      @blur="onBlur"
    />
  </div>
</template>
