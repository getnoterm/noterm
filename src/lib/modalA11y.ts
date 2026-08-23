import { nextTick, onBeforeUnmount, onMounted, type Ref } from "vue"

/**
 * 对话框焦点管理（无障碍基线）：
 * - Tab 循环限制在面板内（焦点陷阱）；
 * - 关闭后焦点归还触发元素；
 * - initial 由调用方提供首焦点（通常是取消键或第一个输入框）。
 *
 * 叠层弹窗用模块级栈仲裁（子项目选择器 → 创建表单会同时挂载两层面板）：
 * 只有最上层弹窗拥有 Tab 陷阱——否则后台层的陷阱会把焦点拽出前台面板，
 * Tab 在表单里"走不动"；isTopmost() 一并导出，供各对话框自己的 Esc 处理
 * 做穿透闸门（一次 Esc 只关最上层）。
 */
const modalStack: number[] = []
let modalSeq = 0

export function useModalFocus(panel: Ref<HTMLElement | null>, initial?: () => void) {
  const id = ++modalSeq
  let prevFocus: Element | null = null

  /** 本弹窗是否为栈顶（叠加时只有最上层响应 Tab 陷阱与 Esc） */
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
