<script setup lang="ts">
import { Check, Copy } from "@lucide/vue"
import { writeText } from "@tauri-apps/plugin-clipboard-manager"
import { ref } from "vue"
import { t } from "@/lib/i18n"
import { useLogsStore } from "@/stores/logs"

const props = defineProps<{
  /** 待复制文本（点击时写入剪贴板） */
  text: string
  /** 复制失败时日志归因的项目；缺省（CLI 工具域等无项目日志的场景）失败走静默——
   *  剪贴板写入失败极罕见，不值得为它引入 toast */
  projectId?: string
}>()

const logs = useLogsStore()

/** idle → copied（绿勾气泡）→ fading（淡出）→ idle */
const state = ref<"idle" | "copied" | "fading">("idle")
let timer1: ReturnType<typeof setTimeout> | undefined
let timer2: ReturnType<typeof setTimeout> | undefined

async function copy() {
  try {
    await writeText(props.text)
  } catch (e) {
    if (props.projectId) {
      logs.push(props.projectId, "error", t("common.copyFailed", { error: String(e) }))
    }
    return
  }
  state.value = "copied"
  clearTimeout(timer1)
  clearTimeout(timer2)
  timer1 = setTimeout(() => (state.value = "fading"), 1200)
  timer2 = setTimeout(() => (state.value = "idle"), 1600)
}
</script>

<template>
  <!-- 点击复制文本：hover 背景微高亮 + 尾部淡入复制图标（样式见 style.css
       .copy-affordance）；成功后原地换绿色对勾气泡，1.5s 淡出，无 toast -->
  <span
    class="copy-item relative cursor-pointer"
    role="button"
    tabindex="0"
    :title="t('detail.clickCopy')"
    @click="copy"
    @keydown.enter.prevent="copy"
  >
    <slot />
    <span
      class="copy-affordance"
      :class="{ 'is-check': state !== 'idle', 'is-fading': state === 'fading' }"
      aria-hidden="true"
    >
      <span class="relative block h-3.5 w-3.5">
        <Copy v-if="state === 'idle'" class="absolute inset-0 m-auto h-3 w-3" />
        <Check v-else class="absolute inset-0 m-auto h-3 w-3 text-status-running" />
      </span>
    </span>
  </span>
</template>
