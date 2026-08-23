import { defineStore } from "pinia"
import { ref } from "vue"

/**
 * 全局 Toast 队列：批量启停、删除等操作结果的可见反馈通道。
 * 日志面板保留完整历史（systemLog），这里只承担"不打开日志也能看见"的告知职责。
 */
export interface ToastItem {
  id: number
  msg: string
  kind: "info" | "error"
}

let seq = 0

export const useToastsStore = defineStore("toasts", () => {
  const items = ref<ToastItem[]>([])

  function push(msg: string, kind: "info" | "error" = "info") {
    const id = ++seq
    items.value.push({ id, msg, kind })
    // 同屏最多 4 条，避免刷屏；错误停留更久（3.2s 给慢读者留余量）
    if (items.value.length > 4) items.value.shift()
    setTimeout(() => dismiss(id), kind === "error" ? 5000 : 3200)
  }

  function dismiss(id: number) {
    items.value = items.value.filter((toast) => toast.id !== id)
  }

  return { items, push, dismiss }
})
