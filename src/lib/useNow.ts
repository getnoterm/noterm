import { onBeforeUnmount, ref } from "vue"

/** 每秒跳动的当前毫秒时间戳（运行时长显示用），组件卸载自动清理 */
export function useNow(intervalMs = 1000) {
  const now = ref(Date.now())
  const timer = setInterval(() => {
    now.value = Date.now()
  }, intervalMs)
  onBeforeUnmount(() => clearInterval(timer))
  return now
}
