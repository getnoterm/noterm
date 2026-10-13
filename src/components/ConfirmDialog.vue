<script setup lang="ts">
import { onBeforeUnmount, onMounted, ref } from "vue"
import { useModalFocus } from "@/lib/modalA11y"

/**
 * 应用内确认弹窗（WKWebView 不实现 window.confirm，原生对话框不可用）。
 * Esc / 点击遮罩取消；样式与设计系统浮层一致（12px 圆角 + 浮层阴影）。
 * 无障碍：role=dialog + 焦点陷阱，初始焦点落取消键（危险操作的"安全默认"），关闭后归还。
 */
defineProps<{
  title: string
  body?: string
  /** 多段正文（每项独立成段）——与 body 二选一；「全部更新」风险确认的三句人话用 */
  bodyLines?: string[]
  confirmText: string
  cancelText: string
  /** 危险操作：确认按钮红调 + 图标红调 */
  danger?: boolean
}>()

const emit = defineEmits<{ close: []; confirm: [] }>()

const panelRef = ref<HTMLElement | null>(null)
const cancelRef = ref<HTMLButtonElement | null>(null)

const { isTopmost } = useModalFocus(panelRef, () => cancelRef.value?.focus())

function onKeydown(e: KeyboardEvent) {
  // 叠层闸门：确认弹窗叠在表单/选择器上时，Esc 只关最上层
  if (e.key === "Escape" && isTopmost()) emit("close")
}

onMounted(() => window.addEventListener("keydown", onKeydown))
onBeforeUnmount(() => window.removeEventListener("keydown", onKeydown))
</script>

<template>
  <Teleport to="body">
    <Transition name="modal">
      <div
        class="fixed inset-0 z-[60] flex items-center justify-center bg-overlay backdrop-blur-[2px]"
        @click.self="emit('close')"
      >
        <div
          ref="panelRef"
          class="modal-panel w-[360px] rounded-[16px] border-[0.5px] border-hairline bg-card-bg p-6 shadow-[var(--nt-shadow-float)]"
          role="dialog"
          aria-modal="true"
          :aria-label="title"
        >
          <div class="flex items-start gap-3">
            <div
              class="flex h-9 w-9 shrink-0 items-center justify-center rounded-[8px]"
              :class="danger ? 'bg-status-error/10 text-status-error-deep' : 'bg-fill text-ink-secondary'"
            >
              <svg class="h-4 w-4" fill="none" stroke="currentColor" viewBox="0 0 24 24">
                <path
                  stroke-linecap="round"
                  stroke-linejoin="round"
                  stroke-width="2"
                  d="M12 9v4m0 4h.01M10.29 3.86 1.82 18a2 2 0 0 0 1.71 3h16.94a2 2 0 0 0 1.71-3L13.71 3.86a2 2 0 0 0-3.42 0z"
                />
              </svg>
            </div>
            <div class="min-w-0">
              <div class="truncate text-[15px] font-semibold text-ink">{{ title }}</div>
              <p v-if="body" class="mt-1.5 text-[12px] leading-relaxed text-ink-secondary">
                {{ body }}
              </p>
              <template v-else-if="bodyLines?.length">
                <p
                  v-for="(line, i) in bodyLines"
                  :key="i"
                  class="mt-1.5 text-[12px] leading-relaxed text-ink-secondary"
                >
                  {{ line }}
                </p>
              </template>
            </div>
          </div>
          <div class="mt-5 flex items-center justify-end gap-2">
            <button ref="cancelRef" type="button" class="btn-secondary h-8" @click="emit('close')">
              {{ cancelText }}
            </button>
            <button
              type="button"
              class="flex h-8 items-center gap-1.5 rounded-[8px] px-4 text-[13px] font-semibold text-white transition-colors"
              :class="
                danger
                  ? 'bg-status-error-deep text-white hover:opacity-90'
                  : 'bg-accent text-white hover:opacity-90'
              "
              @click="emit('confirm')"
            >
              {{ confirmText }}
            </button>
          </div>
        </div>
      </div>
    </Transition>
  </Teleport>
</template>
