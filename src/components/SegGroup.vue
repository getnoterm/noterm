<script setup lang="ts" generic="T extends string">
import { nextTick, onBeforeUnmount, onBeforeUpdate, onMounted, ref, watch } from "vue"

/** Segmented control (gray track + white thumb): the thumb slides to the
 *  active item on click. The thumb is positioned from the active item's
 *  measured geometry (uneven item widths supported), re-measured on
 *  mount/resize/option changes; tablist mode provides ARIA tab semantics
 *  and cyclic arrow navigation */
const props = withDefaults(
  defineProps<{
    options: { value: T; label: string }[]
    modelValue: T
    /** Give every item equal width (flex-1); default sizes to content (track is w-fit, not stretched by the parent) */
    fill?: boolean
    /** ARIA tablist semantics + arrow navigation (for detail-page tabs) */
    tablist?: boolean
    ariaLabel?: string
    /** Utility classes appended to each button (size/font-size etc.) */
    itemClass?: string
  }>(),
  { fill: false, tablist: false, ariaLabel: undefined, itemClass: "" },
)

const emit = defineEmits<{ "update:modelValue": [value: T] }>()

const trackRef = ref<HTMLElement | null>(null)
const btnRefs = ref<HTMLElement[]>([])
/** Thumb geometry (relative to the track); transitions stay off until ready, avoiding a first-frame slide-in */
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

// After the active item/options change (including locale-driven label changes), reposition the thumb from the new geometry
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
