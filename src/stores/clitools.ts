import { listen } from "@tauri-apps/api/event"
import { defineStore } from "pinia"
import { computed, ref } from "vue"
import type {
  CliActionLog,
  CliActionLogEvent,
  CliEntry,
  CliEvent,
  CliSnapshot,
  CliUserPatch,
  ProjectLocalTools,
} from "@/lib/cliTypes"
import { api } from "@/lib/commands"

/**
 * CLI tool inventory: the single frontend mirror of the engine-side
 * snapshot (isomorphic to the projects store). Events carry only seq: on
 * receipt, refetch everything (the inventory is small — no incremental
 * protocol); the monotonic seq discards out-of-order events.
 */
export const useCliToolsStore = defineStore("clitools", () => {
  const tools = ref<CliEntry[]>([])
  const loaded = ref(false)
  /** Project-side view of the Tools×Projects dependency index (carried by
   *  the snapshot; data source of the "local tools" block in project
   *  details. Recomputed each scan — project add/remove/update lands with
   *  the next scan; no real-time updates in the MVP) */
  const projectTools = ref<ProjectLocalTools[]>([])
  /** Scan in progress: carried by the snapshot (engine single point);
   *  optimistically set to true when rescan is triggered */
  const scanning = ref(false)
  /** Actions in flight (key → action; basis for local spinners and disabled states) */
  const runningActions = ref<Record<string, "update" | "uninstall" | "remove">>({})
  /** Latest-version check in progress (spinner on the TitleBar context
   *  button; cleared once events flow back) */
  const checking = ref(false)
  /** Action output tails (key → {kind, running, ok, text}): appended by
   *  live events, backfilled on cold open via cliActionLog; cleaned up with
   *  the snapshot when a tool disappears. Visibility is asymmetric: a card
   *  shows only while running or when the last run failed — success cards
   *  collapse on end (results surface next to the badge) */
  const actionLogs = ref<
    Record<string, { kind: string; running: boolean; ok: boolean | null; text: string }>
  >({})
  /** Keys of failure cards the user dismissed manually (reset on the next action's begin) */
  const dismissedActionLogs = new Set<string>()
  let inited = false
  let lastSeq = 0

  /** Updatable count (status-bar counter and sidebar badge) */
  const updatableCount = computed(
    () => tools.value.filter((t) => t.status === "update_available").length,
  )

  /** Detected agent entries (subset of the tool snapshot's
   *  agent_confidence; the manual kind is already merged into a final
   *  verdict by the engine snapshot — this only filters the subset; the
   *  single point of judgment is the engine). The sidebar "Agents" group
   *  roster and the tool-detail reverse index both use it as the identity
   *  data source */
  const agents = computed(() => tools.value.filter((t) => t.tool.agent_confidence != null))

  /** Count by source (sidebar source groups) */
  const sourceCounts = computed(() => {
    const counts = new Map<string, number>()
    for (const t of tools.value) {
      counts.set(t.tool.source, (counts.get(t.tool.source) ?? 0) + 1)
    }
    return counts
  })

  /** Project detail "local tools": tools from this project's dependencies
   *  that hit the global inventory ((key, name)[]; empty = no hits, block
   *  not rendered) */
  function localToolsOf(projectId: string): [string, string][] {
    return projectTools.value.find((p) => p.project_id === projectId)?.tools ?? []
  }

  function applyEvent(ev: CliEvent) {
    if (ev.seq > lastSeq) {
      lastSeq = ev.seq
      refresh().catch(() => {})
    }
  }

  /** Action output event: begin (empty text + running) resets the local
   *  tail, everything else appends; the frontend keeps the same tail so
   *  long outputs don't blow up memory */
  function applyActionLogEvent(ev: CliActionLogEvent) {
    if (ev.running && ev.text === "") {
      // begin: reset the tail and also reset the user's manual dismissal
      dismissedActionLogs.delete(ev.key)
      actionLogs.value[ev.key] = { kind: ev.kind, running: true, ok: null, text: "" }
      return
    }
    const base = actionLogs.value[ev.key] ?? {
      kind: ev.kind,
      running: ev.running,
      ok: ev.ok,
      text: "",
    }
    const text = (base.text + ev.text).slice(-64 * 1024)
    actionLogs.value[ev.key] = { kind: base.kind, running: ev.running, ok: ev.ok, text }
  }

  /** Manual dismissal of a failure card (display-only; the archive stays) */
  function dismissActionLog(key: string) {
    dismissedActionLogs.add(key)
    delete actionLogs.value[key]
  }

  /** Detail-page cold-open backfill: pull the engine archive when there's
   *  no local tail (e.g. just started / dropped chunks under event backlog) */
  async function backfillActionLog(key: string) {
    if (actionLogs.value[key]) return
    try {
      const log: CliActionLog | null = await api.cliActionLog(key)
      // Archived successes don't create cards (the outcome already shows
      // next to the badge); only running/failed ones surface
      if (log && (log.running || log.ok === false)) {
        actionLogs.value[key] = {
          kind: log.kind,
          running: log.running,
          ok: log.ok,
          text: log.text,
        }
      }
    } catch {
      /* Silent outside Tauri */
    }
  }

  async function init() {
    if (inited) return
    inited = true
    await listen<CliEvent>("cli-event", (e) => applyEvent(e.payload))
    await listen<CliActionLogEvent>("cli-action-log", (e) => applyActionLogEvent(e.payload))
    await refresh()
  }

  async function refresh() {
    const snap: CliSnapshot = await api.cliSnapshot()
    // Event-driven refetches can interleave with concurrent command
    // push-backs: snapshots with a regressed seq are dropped outright
    if (snap.seq < lastSeq) return
    lastSeq = snap.seq
    tools.value = snap.tools
    projectTools.value = snap.project_tools ?? []
    scanning.value = snap.scanning
    runningActions.value = snap.running_actions ?? {}
    // Action output tails of vanished tools are cleaned too (they don't
    // outlive the tool)
    const live = new Set(snap.tools.map((t) => t.tool.key))
    for (const k of Object.keys(actionLogs.value)) {
      if (!live.has(k)) delete actionLogs.value[k]
    }
    loaded.value = true
    // Any inventory event flowing back (including latest-version writes)
    // counts as the check having landed
    if (snap.seq > 0) checking.value = false
  }

  /** Trigger a background rescan (re-entry guarded; results flow back via
   *  cli-event, scanning clears with the snapshot) */
  async function rescan() {
    scanning.value = true
    try {
      await api.cliRescan()
    } catch {
      scanning.value = false
    }
  }

  /** Query latest versions (a network action triggered explicitly; results
   *  flow back via cli-event and clear checking). Pass key to check only
   *  that tool (card/detail local spinners are the caller's business — the
   *  global stays untouched); omit it to check everything (TitleBar ⟳ uses
   *  the global checking) */
  async function checkUpdates(key?: string) {
    if (!key) checking.value = true
    try {
      await api.cliCheckUpdates(key)
    } catch (e) {
      if (!key) checking.value = false
      throw e
    }
    // Fallback: if the network is slower than 20s, don't let the button
    // spin forever
    setTimeout(() => {
      checking.value = false
    }, 20_000)
  }

  /** After a manual-layer write the engine broadcasts cli-event; no local
   *  optimistic update needed */
  async function setUser(key: string, patch: CliUserPatch) {
    await api.cliSetUser(key, patch)
  }

  /** Run an action (update/uninstall/standalone-tool delete): progress
   *  flows back via events (runningActions); errors throw to the caller
   *  for a toast */
  async function runAction(key: string, action: "update" | "uninstall" | "remove") {
    await api.cliRunAction(key, action)
  }

  /** Run a manual-layer custom command (check/update); check returns the
   *  result text for display */
  async function runUserCommand(key: string, kind: "check" | "update") {
    return api.cliRunUserCommand(key, kind)
  }

  return {
    tools,
    loaded,
    scanning,
    runningActions,
    checking,
    actionLogs,
    projectTools,
    applyActionLogEvent,
    backfillActionLog,
    dismissActionLog,
    updatableCount,
    sourceCounts,
    agents,
    localToolsOf,
    init,
    refresh,
    applyEvent,
    rescan,
    checkUpdates,
    setUser,
    runAction,
    runUserCommand,
  }
})
