<script setup lang="ts">
import { computed, onBeforeUnmount, onMounted, ref } from "vue"
// 模板运行时组件引用（值导入）：Biome 看不到 .vue 模板用法，此导入一旦被"优化"成
// type 导入，<InfoTip> 会静默渲染为空（AGENTS.md 已知坑）。此条原是 biome-ignore
// 抑制，当前 Biome 版本不再对该行报警（抑制注释反成 unused 警告故拆除），但约束
// 依然成立：禁止改回 type 导入
import InfoTip from "@/components/InfoTip.vue"
import type { CliTool } from "@/lib/cliTypes"
import { t } from "@/lib/i18n"
import { useModalFocus } from "@/lib/modalA11y"

/**
 * 归因修正 sheet（Teleport 浮层）：焦点陷阱/首焦点/Esc/焦点归还全部走
 * useModalFocus + window 级 keydown + isTopmost 闸门，与 ConfirmDialog
 * 同构。此前它内联在 CliToolsPane 里、Esc 挂在 pane 根 div 的 keydown
 * 上——Teleport 到 body 的子树不经过 pane 根，焦点落在 sheet 内时
 * Esc 根本收不到（2026-09-27 评审修复）。
 * 表单状态自持（从 props.tool 初始化）；保存语义（IPC patch 换算）
 * 留在父组件，本组件只回传选择。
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
// 首焦点：当前选中段（对话框惯例——焦点落在当前值上，回车即确认）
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
    <!-- 遮罩配方对齐 ConfirmDialog：bg-overlay + 2px 背景模糊——vibrancy 体系里
         bg-card-bg(0.78) 面板靠模糊背衬才读作实心，缺 blur 会透出下层文字叠字 -->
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
        <!-- 选项是一组贴在一起的单选段（共享外框、hairline 分隔），不是三个独立卡片 -->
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
