<script setup lang="ts">
import { ChevronRight, FolderOpen, X } from "@lucide/vue"
import { onBeforeUnmount, onMounted, ref } from "vue"
import InfoTip from "@/components/InfoTip.vue"
import { t } from "@/lib/i18n"
import { useModalFocus } from "@/lib/modalA11y"
import type { SubprojectCandidate } from "@/lib/types"

defineProps<{
  /** 容器目录下探一层得到的可运行子项目候选 */
  candidates: SubprojectCandidate[]
}>()

const emit = defineEmits<{ close: []; select: [sp: SubprojectCandidate] }>()

const panelRef = ref<HTMLElement | null>(null)
const { isTopmost } = useModalFocus(panelRef, () => panelRef.value?.focus())

// Esc 关闭与其它对话框一致；叠层闸门保证表单打开时 Esc 先关表单、回到本选择器
function onKeydown(e: KeyboardEvent) {
  if (e.key === "Escape" && isTopmost()) emit("close")
}

onMounted(() => window.addEventListener("keydown", onKeydown))
onBeforeUnmount(() => window.removeEventListener("keydown", onKeydown))
</script>

<template>
  <div class="fixed inset-0 z-50 flex items-center justify-center bg-overlay p-6 backdrop-blur-[2px]">
    <div
      ref="panelRef"
      tabindex="-1"
      class="modal-panel flex max-h-full w-[520px] flex-col rounded-[16px] border-[0.5px] border-hairline bg-card-bg p-6 shadow-[var(--nt-shadow-float)] focus:outline-none"
      role="dialog"
      aria-modal="true"
      :aria-label="t('picker.title')"
    >
      <div class="mb-5 flex shrink-0 items-center justify-between">
        <div class="flex items-center gap-1">
          <div class="text-[15px] font-semibold text-ink">{{ t("picker.title") }}</div>
          <InfoTip :text="t('picker.subtitle')" />
        </div>
        <button type="button" class="icon-btn" :title="t('common.close')" :aria-label="t('common.close')" @click="emit('close')">
          <X class="h-4 w-4" />
        </button>
      </div>

      <!-- 候选行卡（对齐列表行语言）：图标锚点 + 名称/来源徽章 + 命令副行，
           hover 加深边与底色、箭头点亮——替代单行灰条的"无锚点长条" -->
      <div class="flex min-h-0 flex-1 flex-col gap-2 overflow-y-auto">
        <button
          v-for="sp in candidates"
          :key="sp.path"
          type="button"
          class="focus-ring group flex items-center gap-3 rounded-[8px] border-[0.5px] border-hairline bg-fill px-3 py-2.5 text-left transition-colors hover:border-hairline-strong hover:bg-fill-hover"
          @click="emit('select', sp)"
        >
          <span
            class="flex h-9 w-9 shrink-0 items-center justify-center rounded-[6px] bg-fill-active text-ink-muted transition-colors group-hover:text-ink"
          >
            <FolderOpen class="h-4 w-4" />
          </span>
          <span class="min-w-0 flex-1">
            <span class="flex items-center gap-2">
              <span class="truncate text-[13px] font-semibold text-ink">{{ sp.name }}</span>
              <span
                v-if="sp.source"
                class="max-w-[140px] shrink-0 truncate rounded-[4px] bg-fill-active px-1.5 py-px text-[10px] leading-[14px] text-ink-muted"
                :title="sp.source"
              >
                {{ sp.source }}
              </span>
            </span>
            <span class="mt-0.5 block truncate font-mono text-[11px] leading-[15px] text-ink-muted">
              {{ sp.command }}
            </span>
          </span>
          <ChevronRight
            class="h-4 w-4 shrink-0 text-ink-muted opacity-40 transition-opacity group-hover:opacity-100"
            aria-hidden="true"
          />
        </button>
      </div>
    </div>
  </div>
</template>
