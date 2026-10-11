<script setup lang="ts">
import { X } from "@lucide/vue"
import { ref } from "vue"
import { parseTags } from "@/lib/form"

/** 标签输入：胶囊 chips + 尾随输入框，替代逗号分隔字符串输入。
 * 提交语义与 parseTags 一致（中英文逗号/顿号分隔、去空白去重），
 * Enter 确认、粘贴自动切分、空输入 Backspace 删末位；i18n 留在调用方 */
const props = defineProps<{
  modelValue: string[]
  /** 内层 input 的 id：外层 label 的 for 指向它 */
  id?: string
  placeholder?: string
  /** 移除按钮的 aria-label 模板，{tag} 替换为标签名 */
  removeTemplate?: string
  /** 浅底档（弹窗输入同款 .field-input-soft 语义） */
  soft?: boolean
}>()

const emit = defineEmits<{ "update:modelValue": [tags: string[]] }>()

const draft = ref("")
const inputEl = ref<HTMLInputElement | null>(null)
const focused = ref(false)
/** IME 组合期（拼音候选中）：Enter/分隔符是选字动作，不是确认 */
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

/** 输入落盘文本（含 IME 组合结束后的最终串）：以分隔符收尾即就地切分提交 */
function onInput() {
  if (composing.value) return
  if (/[,，、]$/.test(draft.value)) commit()
}

function onKeydown(e: KeyboardEvent) {
  if (e.isComposing || composing.value) return
  if (e.key === "Enter") {
    e.preventDefault() // 不冒泡成表单提交；回车只确认标签
    commit()
  } else if (e.key === "Backspace" && !draft.value && props.modelValue.length) {
    emit("update:modelValue", props.modelValue.slice(0, -1))
  }
}

function onPaste(e: ClipboardEvent) {
  const text = e.clipboardData?.getData("text") ?? ""
  if (!text) return
  // 纯单词走默认插入；带分隔符/换行的批量文本接管切分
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
  <!-- 容器复刻 .field-input 的凹陷质感与聚焦浮起（灰底常驻 hairline——半透明
       面板上纯灰底会隐形，见 style.css 2026-09-17 注）；聚焦环 2px accent 外圈
       同款。外层 overflow 容器已为聚焦环外扩 2px（AddProjectDialog p-0.5 -m-0.5） -->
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
    <!-- chip：白底 token 浮在凹陷灰底上——bg-fill 芯片会撞上 bg-field 容器
         融成一片灰（2026-10-10 dogfood），白底 + hairline + 主文本色让它读作
         「放在输入框里的对象」而不是一段禁用文字 -->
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
