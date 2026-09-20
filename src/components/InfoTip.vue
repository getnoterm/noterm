<script setup lang="ts">
import { Info } from "@lucide/vue"

/**
 * 标题旁的说明图标（ⓘ）：hover 弹出深色 tooltip，替代网页式的副标题长文案。
 * 气泡视觉与交互统一走全局 .nt-tip（style.css）——与详情页体检卡头部、
 * 条带格/树行悬停同一套语言；这里只负责图标形态。
 *
 * end：气泡向左展开（.nt-tip-end）。给贴窗口右缘的面板用——rail 卡片
 * 头部右侧空间不足 240px，左锚定气泡会被窗口边裁掉（2026-09-21 截图
 * 实测）；表单字段的 tip 位都在左缘，保持默认向右下展开。
 */
withDefaults(defineProps<{ text: string; end?: boolean }>(), { end: false })
</script>

<template>
  <span
    class="nt-tip inline-flex cursor-help align-middle"
    :class="{ 'nt-tip-end': end }"
    role="img"
    :aria-label="text"
    :data-tip="text"
  >
    <Info class="h-3.5 w-3.5 text-ink-muted transition-colors hover:text-ink-secondary" />
  </span>
</template>
