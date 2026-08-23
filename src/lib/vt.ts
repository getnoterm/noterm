/**
 * View Transitions 包装：不支持时直接执行更新，支持时走浏览器形变动画。
 * 卡片 ↔ 详情页共用 view-transition-name "active-project-card"，CSS 规则见 style.css。
 *
 * 编排契约（对齐原型 v4）：
 * 1. 调用方须在进入本函数**之前**把锚点类打到旧视图元素上（浏览器先截旧
 *    快照、后执行回调）；本函数返回的 Promise 在动画结束后才 resolve，
 *    调用方在其 then 中清理锚点，避免残留导致下次形变起点错乱。
 * 2. 回调引起的状态切换必须**瞬时落位**——被切换元素不得携带 CSS/Vue 过渡：
 *    形变期间真实 DOM 被快照覆盖，在途过渡不可见，且新快照会截到过渡起点，
 *    揭幕瞬间必然硬切（形变尾部 pop 的根因）。动画一律由快照承担。
 */
import { nextTick } from "vue"

type ViewTransitionCapableDocument = Document & {
  startViewTransition?: (update: () => void | Promise<void>) => { finished: Promise<unknown> }
}

export async function withViewTransition(update: () => void | Promise<void>): Promise<void> {
  const doc = document as ViewTransitionCapableDocument
  // 前庭敏感用户（prefers-reduced-motion）跳过形变动画，只做内容切换
  if (!doc.startViewTransition || window.matchMedia("(prefers-reduced-motion: reduce)").matches) {
    await update()
    await nextTick()
    return
  }
  const transition = doc.startViewTransition(async () => {
    await update()
    // 等 Vue 完成渲染再让浏览器截取新快照，否则快照里还是旧 DOM
    await nextTick()
  })
  // 被跳过的过渡（如动画中重复触发）会 reject，按正常结束处理
  await transition.finished.catch(() => {})
}
