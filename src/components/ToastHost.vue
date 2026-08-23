<script setup lang="ts">
import { useToastsStore } from "@/stores/toasts"

const toasts = useToastsStore()
</script>

<template>
  <!-- 全局反馈浮层：fixed 顶部居中（避开 52px 标题栏），aria-live 让读屏同步播报 -->
  <div
    class="pointer-events-none fixed top-16 left-1/2 z-[80] flex -translate-x-1/2 flex-col items-center gap-2"
    role="status"
    aria-live="polite"
  >
    <TransitionGroup name="fade-y">
      <!-- 两款统一深色半透明 HUD 胶囊（bg-toast + backdrop-blur）；
           error 的 severity 用红色色点表达（与状态徽章「色点 + 文字」同语言）——
           饱和红胶囊在浅色平铺背景上无论多透明都读成实色，且观感是应用自绘
           警示条而非系统 HUD，故不走红底路线 -->
      <button
        v-for="toast in toasts.items"
        :key="toast.id"
        type="button"
        class="focus-ring pointer-events-auto flex cursor-pointer items-center gap-2 rounded-full bg-toast px-4 py-2 text-[12px] font-medium text-white shadow-lg backdrop-blur transition-opacity hover:opacity-90"
        @click="toasts.dismiss(toast.id)"
      >
        <span
          v-if="toast.kind === 'error'"
          class="h-[7px] w-[7px] shrink-0 rounded-full bg-status-error"
          aria-hidden="true"
        />
        {{ toast.msg }}
      </button>
    </TransitionGroup>
  </div>
</template>
