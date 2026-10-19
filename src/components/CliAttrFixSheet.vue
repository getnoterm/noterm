<script setup lang="ts">
import { computed, onBeforeUnmount, onMounted, ref } from "vue"
// Runtime component reference for the template (value import): Biome cannot
// see .vue template usage, and once this import is "optimized" into a type
// import, <InfoTip> silently renders as empty (known pitfall, see AGENTS.md).
// The biome-ignore line was removed once the current Biome version stopped
// flagging this line (the suppression itself had become an unused warning),
// but the constraint stands: never convert back to a type import
import InfoTip from "@/components/InfoTip.vue"
import type { CliTool } from "@/lib/cliTypes"
import { t } from "@/lib/i18n"
import { useModalFocus } from "@/lib/modalA11y"

/**
 * Attribution-fix sheet (Teleport overlay): focus trap / initial focus / Esc /
 * focus return all go through useModalFocus + a window-level keydown + the
 * isTopmost gate (the overlay a11y recipe — a subtree teleported to body
 * never passes through the pane root, so a pane-root keydown can't hear Esc
 * while focus is inside the sheet).
 * Form state is local (initialized from props.tool); save semantics (the IPC
 * patch computation) stay in the parent — this component only reports the
 * choice back.
 */
const props = defineProps<{ tool: CliTool }>()
const emit = defineEmits<{
  close: []
  save: [choice: "mine" | "ai" | "unknown", agent: string]
}>()

const choice = ref<"mine" | "ai" | "unknown">(
  props.tool.attribution.kind === "agent" || props.tool.attribution.kind === "manual_ai"
    ? "ai"
    : props.tool.attribution.kind === "unknown"
      ? "unknown"
      : "mine",
)
const agentName = ref(props.tool.attribution.agent ?? "")

const choices = computed(
  () =>
    [
      { id: "mine", label: t("cli.attrMine"), desc: t("cli.attrMineDesc") },
      { id: "ai", label: t("cli.attrAi"), desc: t("cli.attrAiDesc") },
      { id: "unknown", label: t("cli.attrUnknown"), desc: t("cli.attrUnknownDesc") },
    ] as const,
)

const panelRef = ref<HTMLElement | null>(null)
const groupRef = ref<HTMLElement | null>(null)
// Initial focus: the currently selected segment (dialog convention — focus lands on the current value, Enter confirms)
const { isTopmost } = useModalFocus(panelRef, () => {
  const checked = groupRef.value?.querySelector<HTMLElement>('[aria-checked="true"]')
  ;(checked ?? panelRef.value?.querySelector<HTMLElement>("button"))?.focus()
})

function onKeydown(e: KeyboardEvent) {
  if (e.key === "Escape" && isTopmost()) emit("close")
}
onMounted(() => window.addEventListener("keydown", onKeydown))
onBeforeUnmount(() => window.removeEventListener("keydown", onKeydown))
</script>

<template>
  <Teleport to="body">
    <!-- Overlay recipe (bg-overlay + 2px background blur) — in the vibrancy
         system the bg-card-bg(0.78) panel only reads as solid with a blurred
         backing; without blur the text below shows through and overlaps -->
    <div
      class="fixed inset-0 z-[60] flex items-start justify-center bg-overlay pt-[76px] backdrop-blur-[2px]"
      role="dialog"
      :aria-label="t('cli.attrFixTitle')"
      @click.self="emit('close')"
    >
      <div
        ref="panelRef"
        class="w-[430px] max-w-[88vw] rounded-[16px] border-[0.5px] border-hairline bg-card-bg p-5 shadow-[var(--nt-shadow-float)]"
      >
        <p class="mb-3 flex items-center gap-1.5 text-[15px] font-bold text-ink">
          {{ t("cli.attrFixTitle") }}
          <InfoTip :text="t('cli.attrFixDesc')" />
        </p>
        <!-- Options are one group of adjoining radio segments (shared outline, hairline separators), not three separate cards -->
        <div
          ref="groupRef"
          class="overflow-hidden rounded-[8px] border-[0.5px] border-hairline-strong"
          role="radiogroup"
          :aria-label="t('cli.attrFixTitle')"
        >
          <button
            v-for="(c, i) in choices"
            :key="c.id"
            type="button"
            role="radio"
            :aria-checked="choice === c.id"
            class="flex w-full items-center gap-2.5 px-3 py-2 text-left text-[12.5px] transition-colors"
            :class="[
              i > 0 ? 'border-t-[0.5px] border-hairline' : '',
              choice === c.id ? 'bg-accent-wash' : 'hover:bg-fill',
            ]"
            @click="choice = c.id"
          >
            <span
              class="flex h-[13px] w-[13px] shrink-0 items-center justify-center rounded-full border-[0.5px] transition-colors"
              :class="choice === c.id ? 'border-accent' : 'border-hairline-strong'"
            >
              <span v-if="choice === c.id" class="h-[5px] w-[5px] rounded-full bg-accent" />
            </span>
            <span class="text-ink">{{ c.label }}</span>
            <span class="ml-auto shrink-0 text-[11px] text-ink-secondary">{{ c.desc }}</span>
          </button>
        </div>
        <div v-if="choice === 'ai'" class="mt-2.5">
          <input
            v-model="agentName"
            type="text"
            class="field-input h-8 text-[12.5px]"
            :placeholder="t('cli.attrAgentPlaceholder')"
            :aria-label="t('cli.attrAgentName')"
          />
        </div>
        <div class="mt-4 flex justify-end gap-2">
          <button type="button" class="btn-secondary h-8" @click="emit('close')">
            {{ t("common.cancel") }}
          </button>
          <button
            type="button"
            class="btn-primary h-8 px-4"
            @click="emit('save', choice, agentName)"
          >
            {{ t("cli.save") }}
          </button>
        </div>
      </div>
    </div>
  </Teleport>
</template>
