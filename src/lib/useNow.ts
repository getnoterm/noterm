import { onBeforeUnmount, ref } from "vue"

/** Current millisecond timestamp ticking every second (for uptime display);
 *  cleaned up automatically on component unmount */
export function useNow(intervalMs = 1000) {
  const now = ref(Date.now())
  const timer = setInterval(() => {
    now.value = Date.now()
  }, intervalMs)
  onBeforeUnmount(() => clearInterval(timer))
  return now
}
