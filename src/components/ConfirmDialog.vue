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
        <!-- 几何与表面对齐原生 NSAlert（项目删除的 ask() 同款参照）：紧凑
             灰面板（bg-alert，非纯白 card）、10px 圆角、无图标、标题加粗
             左对齐、两颗等宽撑满的按钮（取消=alert 面板上的深灰胶囊，
             确认=accent/danger 实底）、按钮 6px 小圆角 -->
        <div
          ref="panelRef"
          class="modal-panel w-[320px] rounded-[10px] border-[0.5px] border-hairline bg-alert-bg p-4 shadow-[var(--nt-shadow-float)]"
          role="dialog"
          aria-modal="true"
          :aria-label="title"
        >
          <div class="text-[13px] font-bold text-ink">{{ title }}</div>
          <p v-if="body" class="mt-2 text-[13px] leading-relaxed text-ink-secondary">
            {{ body }}
          </p>
          <template v-else-if="bodyLines?.length">
            <p
              v-for="(line, i) in bodyLines"
              :key="i"
              class="mt-2 text-[13px] leading-relaxed text-ink-secondary"
            >
              {{ line }}
            </p>
          </template>
          <div class="mt-4 flex items-stretch gap-2">
            <button
              ref="cancelRef"
              type="button"
              class="flex-1 rounded-[6px] bg-control-alert text-[13px] font-medium text-ink transition-colors hover:bg-control-hover"
              @click="emit('close')"
            >
              {{ cancelText }}
            </button>
            <button
              type="button"
              class="flex flex-1 items-center justify-center gap-1.5 rounded-[6px] px-4 text-[13px] font-semibold text-white transition-colors"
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
