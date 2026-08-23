<script setup lang="ts" generic="T extends string">
import { nextTick, onBeforeUnmount, onBeforeUpdate, onMounted, ref, watch } from "vue"

/** 分段切换组（v5 §6 灰轨 + 白块）：点击后白块滑动到活动项。
 *  白块按活动项实测几何定位（支持不等宽项），挂载/尺寸/选项变化时重测；
 *  tablist 模式提供 ARIA tab 语义与方向键循环导航 */
const props = withDefaults(
  defineProps<{
    options: { value: T; label: string }[]
    modelValue: T
    /** 各项均分宽度（flex-1）；默认按内容自适应（轨道 w-fit，不被父容器拉伸） */
    fill?: boolean
    /** ARIA tablist 语义 + 方向键导航（详情页页签用） */
    tablist?: boolean
    ariaLabel?: string
    /** 追加到每个按钮的工具类（尺寸/字号等） */
    itemClass?: string
  }>(),
  { fill: false, tablist: false, ariaLabel: undefined, itemClass: "" },
)

const emit = defineEmits<{ "update:modelValue": [value: T] }>()

const trackRef = ref<HTMLElement | null>(null)
const btnRefs = ref<HTMLElement[]>([])
/** 滑块几何（相对轨道）；ready 前不启用过渡，避免首帧滑入 */
const thumb = ref({ left: 0, width: 0 })
const ready = ref(false)

onBeforeUpdate(() => {
  btnRefs.value = []
})

function setBtnRef(el: unknown, i: number) {
  if (el) btnRefs.value[i] = el as HTMLElement
}

function measure() {
  const i = props.options.findIndex((o) => o.value === props.modelValue)
  const el = btnRefs.value[i]
  if (!el) return
  thumb.value = { left: el.offsetLeft, width: el.offsetWidth }
}

function onKeydown(e: KeyboardEvent) {
  if (!props.tablist) return
  if (e.key !== "ArrowLeft" && e.key !== "ArrowRight") return
  const current = props.options.findIndex((o) => o.value === props.modelValue)
  const dir = e.key === "ArrowRight" ? 1 : -1
  const next = (current + dir + props.options.length) % props.options.length
  e.preventDefault()
  btnRefs.value[next]?.focus()
  emit("update:modelValue", props.options[next].value)
}

let ro: ResizeObserver | undefined

onMounted(() => {
  measure()
  nextTick(() => (ready.value = true))
  ro = new ResizeObserver(() => measure())
  if (trackRef.value) ro.observe(trackRef.value)
})
onBeforeUnmount(() => ro?.disconnect())

// 活动项/选项变化（含 locale 换文案）后按新几何定位滑块
watch([() => props.modelValue, () => props.options], () => nextTick(measure))
</script>

<template>
  <div
    ref="trackRef"
    class="seg-track"
    :class="fill ? '' : 'w-fit'"
    :role="tablist ? 'tablist' : undefined"
    :aria-label="ariaLabel"
    @keydown="onKeydown"
  >
    <span
      aria-hidden="true"
      class="seg-thumb"
      :class="{ 'seg-thumb-ready': ready }"
      :style="{ left: `${thumb.left}px`, width: `${thumb.width}px` }"
    />
    <button
      v-for="(opt, i) in options"
      :key="opt.value"
      :ref="(el) => setBtnRef(el, i)"
      type="button"
      :role="tablist ? 'tab' : undefined"
      class="seg-item"
      :class="[itemClass, fill ? 'flex-1' : '', modelValue === opt.value ? 'is-active' : '']"
      :aria-selected="tablist ? modelValue === opt.value : undefined"
      @click="emit('update:modelValue', opt.value)"
    >
      {{ opt.label }}
    </button>
  </div>
</template>
