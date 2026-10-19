<script setup lang="ts">
import { useToastsStore } from "@/stores/toasts"

const toasts = useToastsStore()
</script>

<template>
  <!-- Global feedback overlay: fixed top-center (clearing the 52px title bar); aria-live keeps screen readers in sync -->
  <div
    class="pointer-events-none fixed top-16 left-1/2 z-[80] flex -translate-x-1/2 flex-col items-center gap-2"
    role="status"
    aria-live="polite"
  >
    <TransitionGroup name="fade-y">
      <!-- Both kinds share one dark translucent HUD pill (bg-toast +
           backdrop-blur); error severity is expressed with a red dot (same
           language as the status badge "dot + text") — a saturated red pill
           reads as solid on a light flat background no matter the opacity,
           and it would look like an app-drawn warning strip rather than a
           system HUD, hence no red-fill route -->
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
