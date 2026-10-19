import { nextTick, onBeforeUnmount, onMounted, type Ref } from "vue"

/**
 * Dialog focus management (accessibility baseline):
 * - Tab cycling is trapped inside the panel (focus trap);
 * - Focus is returned to the trigger element on close;
 * - initial lets the caller provide the first focus (usually the cancel
 *   button or the first input).
 *
 * Stacked dialogs are arbitrated by a module-level stack (the sub-project
 * picker → creation form mounts two panels at once): only the topmost dialog
 * owns the Tab trap — otherwise the background layer's trap would drag focus
 * out of the foreground panel and Tab would get stuck in the form. isTopmost()
 * is exported too, so each dialog's own Esc handling can use it as a
 * pass-through gate (one Esc closes only the topmost).
 */
const modalStack: number[] = []
let modalSeq = 0

export function useModalFocus(panel: Ref<HTMLElement | null>, initial?: () => void) {
  const id = ++modalSeq
  let prevFocus: Element | null = null

  /** Whether this dialog is the top of the stack (when stacked, only the topmost responds to the Tab trap and Esc) */
  function isTopmost(): boolean {
    return modalStack[modalStack.length - 1] === id
  }

  function onKeydown(e: KeyboardEvent) {
    if (e.key !== "Tab" || !isTopmost()) return
    const node = panel.value
    if (!node) return
    const focusables = Array.from(
      node.querySelectorAll<HTMLElement>(
        'button, [href], input, select, textarea, [tabindex]:not([tabindex="-1"])',
      ),
    ).filter((el) => !el.hasAttribute("disabled"))
    if (focusables.length === 0) return
    const first = focusables[0]
    const last = focusables[focusables.length - 1]
    const active = document.activeElement
    if (e.shiftKey && (active === first || !node.contains(active))) {
      last.focus()
      e.preventDefault()
    } else if (!e.shiftKey && (active === last || !node.contains(active))) {
      first.focus()
      e.preventDefault()
    }
  }

  onMounted(() => {
    modalStack.push(id)
    prevFocus = document.activeElement
    window.addEventListener("keydown", onKeydown, true)
    nextTick(() => initial?.())
  })

  onBeforeUnmount(() => {
    window.removeEventListener("keydown", onKeydown, true)
    const i = modalStack.indexOf(id)
    if (i >= 0) modalStack.splice(i, 1)
    if (prevFocus instanceof HTMLElement) prevFocus.focus()
  })

  return { isTopmost }
}
