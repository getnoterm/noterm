import { ref } from "vue"

/**
 * 画廊多选状态机（Finder 惯例：Cmd/Ctrl 加减选、Shift 范围选、键盘游标）。
 * 从 App.vue 抽出成纯状态逻辑以便单测；行序经 `orderedIds` 以函数传入，
 * 不与筛选/搜索的具体来源耦合（调用方传当前可见顺序的 getter）。
 */
export function useGallerySelection(orderedIds: () => string[]) {
  /** 多选集合 */
  const selectedIds = ref<string[]>([])
  /** Shift+点选范围基线 */
  const anchorId = ref<string | null>(null)
  /** 键盘游标行（方向键移动的目标） */
  const focusedId = ref<string | null>(null)

  function isSelected(id: string) {
    return selectedIds.value.includes(id)
  }

  function clearSelection() {
    selectedIds.value = []
    anchorId.value = null
  }

  function toggleSelect(id: string) {
    anchorId.value = id
    selectedIds.value = selectedIds.value.includes(id)
      ? selectedIds.value.filter((x) => x !== id)
      : [...selectedIds.value, id]
  }

  /** Shift+点选：从锚点（上次选中项）到当前项的连续范围 */
  function rangeSelectTo(id: string) {
    const order = orderedIds()
    const from = order.indexOf(anchorId.value ?? id)
    const to = order.indexOf(id)
    if (from < 0 || to < 0) {
      toggleSelect(id)
      return
    }
    const [lo, hi] = from < to ? [from, to] : [to, from]
    selectedIds.value = order.slice(lo, hi + 1)
    anchorId.value = id
  }

  function selectAllRows() {
    selectedIds.value = orderedIds()
    anchorId.value = selectedIds.value[0] ?? null
  }

  /** 单选落位（方向键移动、右键未选中行、焦点进区共用）：游标/选中/锚点一起归位 */
  function selectSingle(id: string) {
    focusedId.value = id
    selectedIds.value = [id]
    anchorId.value = id
  }

  return {
    selectedIds,
    anchorId,
    focusedId,
    isSelected,
    clearSelection,
    toggleSelect,
    rangeSelectTo,
    selectAllRows,
    selectSingle,
  }
}
