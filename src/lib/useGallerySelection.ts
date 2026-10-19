import { ref } from "vue"

/**
 * Gallery multi-selection state machine (Finder conventions: Cmd/Ctrl
 * toggles, Shift range-selects, keyboard cursor). Extracted from App.vue as
 * pure state logic for unit testing; row order comes in as a function via
 * `orderedIds`, decoupled from any specific filter/search source (the caller
 * passes a getter for the currently visible order).
 */
export function useGallerySelection(orderedIds: () => string[]) {
  /** The multi-selection set */
  const selectedIds = ref<string[]>([])
  /** Shift+click range anchor */
  const anchorId = ref<string | null>(null)
  /** Keyboard cursor row (target of arrow-key movement) */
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

  /** Shift+click: the contiguous range from the anchor (last selected item)
   *  to the current item */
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

  /** Land a single selection (shared by arrow-key movement, right-click on
   *  an unselected row, focus entering the area): cursor/selection/anchor
   *  all settle together */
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
