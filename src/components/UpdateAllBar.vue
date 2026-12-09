<script setup lang="ts">
/**
 * Update-all bar (visual authority:
 * the archived cli-updateall-install prototype): a batch-update strip at the
 * top of the list — standby (N tools have updates + accent "Update all") →
 * running ("updating X… (i/n)", button busy) → a persistent result line
 * (successes aggregated from → to; partial failures aggregate the failures
 * and reasons). The semantic model is computed by CliToolsPane's state
 * machine and passed in; this component only handles presentation and i18n
 * copy assembly; clicking "Update all" emits run (the risk-confirmation
 * sheet is the pane-level gate, not in this component).
 *
 * Feedback language (UI-RULES §4): the bar itself is role=status
 * aria-live=polite; success uses zero toasts — the result line takes over;
 * version pairs are selectable for verification (select-text).
 *
 * The result line must never be a dead end: a partial result carries
 * "Retry failed" (re-runs just the failed subset) and both result phases
 * carry a dismiss — a stuck "1 failed" with nothing to click reads as a
 * frozen app, and the failed rows' inline ↓ is not discoverable as the
 * retry entry.
 */
import { ArrowDownToLine, CircleAlert, CircleCheck, Loader2, RotateCw, X } from "@lucide/vue"
import { computed } from "vue"
import { locale, t } from "@/lib/i18n"

/** A single version pair in the result line (ver is pre-composed "from → to" on the model side; without a version only the name is shown) */
export interface UpdateAllPair {
  key: string
  name: string
  ver?: string
}

/** Presentation model (the pane state machine's four visible phases: standby/running/success/partial failure) */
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
  /** partial: okCount = updated count, failedCount = how many to retry, failText = the full "m failed: …" string */
  okCount?: number
  failedCount?: number
  failText?: string
}

const props = defineProps<{ model: UpdateAllBarModel }>()
const emit = defineEmits<{ run: []; retry: []; dismiss: [] }>()

/** List/version-pair separator follows locale convention (zh uses the enumeration/fullwidth comma, en uses a comma) */
const nameJoin = computed(() => (locale.value === "en" ? ", " : "，"))

const successCount = computed(() => props.model.pairs?.length ?? 0)
</script>

<template>
  <!-- Card container (10px rounded hairline, mockup .update-bar recipe);
       visibility is decided by the parent's v-if — rendered only in the
       "Updatable"/"Agents" views and outside a search context -->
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
    <!-- Standby = solid-accent primary button (same ruling as the tool
         detail header's "Update"); running = busy spinner disabled; a
         partial result = secondary "Retry failed" + dismiss; a success
         result = dismiss only (the result line stays the feedback, the
         controls just keep it from becoming a dead end) -->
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
    <template v-else>
      <button
        v-if="model.phase === 'partial'"
        type="button"
        class="btn-secondary shrink-0"
        @click="emit('retry')"
      >
        <RotateCw class="h-3.5 w-3.5" aria-hidden="true" />
        {{ t("cli.updateAllRetry", { m: model.failedCount ?? 0 }) }}
      </button>
      <button
        type="button"
        class="icon-btn"
        :title="t('common.close')"
        :aria-label="t('common.close')"
        @click="emit('dismiss')"
      >
        <X class="h-3.5 w-3.5" aria-hidden="true" />
      </button>
    </template>
  </div>
</template>
