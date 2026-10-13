<script setup lang="ts">
/**
 * Update all 条（0.9.1 ②，视觉权威 docs/design/v5/cli-updateall-install.html v2）：
 * 清单顶部的批量更新条——待命（N 个工具有更新 + accent「全部更新」）→ 运行
 * （正在更新 X…（i/n），按钮 busy）→ 结果常驻一行（成功聚合 from → to；
 * 部分失败聚合失败者与原因）。语义模型由 CliToolsPane 的状态机算好传入，
 * 本组件只管呈现与 i18n 文案组装；点击「全部更新」上抛 run 事件
 * （风险确认 sheet 是 pane 层的闸门，不在本组件内）。
 *
 * 反馈语言（UI-RULES §4）：条本身 role=status aria-live=polite，成功零 toast、
 * 结果行接棒；版本对可框选复核（select-text）。
 */
import { ArrowDownToLine, CircleAlert, CircleCheck, Loader2 } from "@lucide/vue"
import { computed } from "vue"
import { locale, t } from "@/lib/i18n"

/** 结果行的单个版本对（ver 已在模型侧组好「from → to」；无版本可陈只报名） */
export interface UpdateAllPair {
  key: string
  name: string
  ver?: string
}

/** 呈现模型（pane 状态机的四个可见相：待命/运行/成功/部分失败） */
export interface UpdateAllBarModel {
  phase: "standby" | "running" | "success" | "partial"
  /** standby */
  count?: number
  names?: string
  /** running */
  current?: string
  index?: number
  total?: number
  /** success */
  pairs?: UpdateAllPair[]
  /** partial：okCount = 已更新数，failText = 「m 个未成功：…」整段 */
  okCount?: number
  failText?: string
}

const props = defineProps<{ model: UpdateAllBarModel }>()
const emit = defineEmits<{ run: [] }>()

/** 名单/版本对的分隔符按语言习惯（zh 用顿号/全角逗号，en 用逗号） */
const nameJoin = computed(() => (locale.value === "en" ? ", " : "，"))

const successCount = computed(() => props.model.pairs?.length ?? 0)
</script>

<template>
  <!-- 卡片容器（10px 圆角 hairline，mockup .update-bar 配方）；可见性由父级
       v-if 决定——只在「可更新」/「Agents」视图且非搜索语境渲染（2026-10-13
       作用域二次裁定） -->
  <div
    role="status"
    aria-live="polite"
    class="flex shrink-0 items-center gap-2.5 rounded-[10px] border-[0.5px] border-hairline bg-card-bg py-[8px] pl-3.5 pr-2.5"
  >
    <span class="flex h-[18px] w-[18px] shrink-0 items-center justify-center" aria-hidden="true">
      <Loader2 v-if="model.phase === 'running'" class="h-4 w-4 animate-spin text-accent" />
      <CircleCheck v-else-if="model.phase === 'success'" class="h-4 w-4 text-status-running" />
      <CircleAlert v-else-if="model.phase === 'partial'" class="h-4 w-4 text-status-error" />
      <ArrowDownToLine v-else class="h-4 w-4 text-accent" />
    </span>
    <p class="min-w-0 flex-1 truncate text-[12.5px] text-ink-secondary select-text">
      <template v-if="model.phase === 'standby'">
        <span class="font-semibold text-ink">{{ t("cli.updateAllCount", { n: model.count ?? 0 }) }}</span>{{ model.names }}
      </template>
      <template v-else-if="model.phase === 'running'">
        <span class="font-semibold text-ink">{{
          t("cli.updateAllRunning", { name: model.current ?? "", i: model.index ?? 1, n: model.total ?? 0 })
        }}</span>
      </template>
      <template v-else-if="model.phase === 'success'">
        <span class="font-semibold text-ink">{{ t("cli.updateAllDoneLead", { n: successCount }) }}</span><template
          v-for="(pair, i) in model.pairs"
          :key="pair.key"
        ><span v-if="i > 0">{{ nameJoin }}</span><span class="font-medium text-ink">{{ pair.name }}</span><span
            v-if="pair.ver"
            class="font-mono text-[11.5px]"
          >{{ ` ${pair.ver}` }}</span></template>
      </template>
      <template v-else>
        <span class="font-semibold text-ink">{{ t("cli.updateAllPartialLead", { k: model.okCount ?? 0 }) }}</span><span
          class="font-medium text-status-error-deep"
        >{{ model.failText }}</span>
      </template>
    </p>
    <!-- 待命 = accent 实底主按钮（与工具详情页头「更新」同一裁定）；运行 =
         busy 转圈禁用；结果态无按钮（结果行即反馈） -->
    <button
      v-if="model.phase === 'standby'"
      type="button"
      class="flex h-7 shrink-0 items-center gap-[5px] rounded-[8px] bg-accent px-3 text-[12.5px] font-medium text-white transition-colors hover:opacity-90"
      @click="emit('run')"
    >
      <ArrowDownToLine class="h-3.5 w-3.5" aria-hidden="true" />
      {{ t("cli.updateAllButton") }}
    </button>
    <button
      v-else-if="model.phase === 'running'"
      type="button"
      disabled
      class="flex h-7 shrink-0 cursor-default items-center gap-[5px] rounded-[8px] bg-accent px-3 text-[12.5px] font-medium text-white opacity-60"
    >
      <Loader2 class="h-3.5 w-3.5 animate-spin" aria-hidden="true" />
      {{ t("cli.updating") }}
    </button>
  </div>
</template>
