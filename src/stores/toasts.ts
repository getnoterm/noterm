import { defineStore } from "pinia"
import { ref } from "vue"

/**
 * Global toast queue: the visible feedback channel for outcomes of batch
 * start/stop, delete, and similar operations. The log panel keeps the full
 * history (systemLog); this only carries the duty of notice — "you can see
 * it without opening the logs".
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
    // At most 4 on screen to avoid flooding; errors linger longer (3.2s
    // leaves margin for slow readers)
    if (items.value.length > 4) items.value.shift()
    setTimeout(() => dismiss(id), kind === "error" ? 5000 : 3200)
  }

  function dismiss(id: number) {
    items.value = items.value.filter((toast) => toast.id !== id)
  }

  return { items, push, dismiss }
})
