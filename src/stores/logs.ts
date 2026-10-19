import { listen } from "@tauri-apps/api/event"
import { defineStore } from "pinia"
import { computed, ref } from "vue"
import { api } from "@/lib/commands"
import type { LogEvent, LogLine } from "@/lib/types"

export type LogLevel = "info" | "warn" | "error"
/** Filter tiers: all / stdout / stderr+errors ("err" = stderr stream ∪ system-level error) */
export type LogFilter = "all" | "out" | "err"

/** Panel entry; the project field is a project id (resolved to a name via
 *  projects.nameOf at render time). stream and level are decoupled: plenty
 *  of services log routine output to stderr, which must not all render as
 *  red "errors" — the err stream displays in a neutral color, and red is
 *  reserved for system-level error events */
export interface LogEntry {
  time: string
  project: string
  level: LogLevel
  stream: "out" | "err" | "system"
  msg: string
}

/** Per-project in-memory ring cap: the detail page shows the last 200
 *  lines, leaving one extra window of filter context; overflow is dropped
 *  from the ring head immediately — logs are "recent context", not an
 *  ever-growing archive */
const PER_PROJECT_MAX = 500

function timestamp(tsMs?: number): string {
  const d = tsMs != null ? new Date(tsMs) : new Date()
  const p = (n: number) => String(n).padStart(2, "0")
  return `${p(d.getHours())}:${p(d.getMinutes())}:${p(d.getSeconds())}`
}

/** Right floating-island log panel: subscribes to the engine's service-log
 *  live stream; at startup, pulls each project's persisted historical
 *  output via tail_logs (engine side compacts at 1MB by halving; frontend
 *  ring caps at 500 lines per project) */
export const useLogsStore = defineStore("logs", () => {
  const entries = ref<LogEntry[]>([])
  const filter = ref<LogFilter>("all")
  let inited = false
  /** Per-project entry counts (entries is a flat array across projects;
   *  ring eviction is computed per project) */
  const counts = new Map<string, number>()

  const filtered = computed(() => {
    switch (filter.value) {
      case "out":
        return entries.value.filter((l) => l.stream === "out")
      case "err":
        return entries.value.filter((l) => l.stream === "err" || l.level === "error")
      default:
        return entries.value
    }
  })

  async function init() {
    if (inited) return
    inited = true
    await listen<LogEvent>("service-log", (e) => {
      const entry = serviceEntry(e.payload.project_id, e.payload.line)
      if (entry) append(entry)
    })
  }

  /** Per-project set of line seqs already shown in the panel (sliding
   *  window): lines produced after subscribing but before the tail backfill
   *  arrive over two channels (the live event + the tail snapshot both
   *  contain them), deduplicated precisely by seq. A watermark (drop
   *  seq ≤ max) won't do — backfilled history lines have naturally smaller
   *  seqs and would be killed by mistake */
  const shownSeq = new Map<string, Set<number>>()
  const SHOWN_WINDOW = 1024

  /** Mark a seq as shown; a duplicate arrival returns false. Window
   *  trimming drops old entries below "current seq − half window";
   *  duplicates from the two coexisting channels only occur within the
   *  startup window, and a 1024 margin is ample */
  function markShown(project: string, seq: number): boolean {
    let set = shownSeq.get(project)
    if (!set) {
      set = new Set()
      shownSeq.set(project, set)
    }
    if (set.has(seq)) return false
    set.add(seq)
    if (set.size > SHOWN_WINDOW) {
      const cutoff = seq - SHOWN_WINDOW / 2
      for (const s of set) {
        if (s < cutoff) set.delete(s)
      }
    }
    return true
  }

  /** Service line → panel entry; duplicate arrivals (seq already shown)
   *  return null */
  function serviceEntry(project: string, line: LogLine): LogEntry | null {
    if (!markShown(project, line.seq)) return null
    return {
      time: timestamp(line.ts_ms),
      project,
      level: "info",
      stream: line.stream === "err" ? "err" : "out",
      msg: line.text,
    }
  }

  /** Startup backfill: pull the recent output the engine loaded from log
   *  files into memory (tail_logs fetches the last 500 lines per project),
   *  sort by time, then merge — history lines carry real timestamps, so a
   *  restart no longer loses memory */
  async function loadRecent(projectIds: string[]) {
    if (projectIds.length === 0) return
    const batches = await Promise.all(
      projectIds.map(async (id) => ({
        id,
        lines: await api.tailLogs(id, PER_PROJECT_MAX).catch(() => []),
      })),
    )
    const merged: { tsMs: number; entry: LogEntry }[] = []
    for (const { id, lines } of batches) {
      for (const l of lines) {
        const entry = serviceEntry(id, l)
        if (entry) merged.push({ tsMs: l.ts_ms, entry })
      }
    }
    merged.sort((a, b) => a.tsMs - b.tsMs)
    for (const { entry } of merged) append(entry)
  }

  /** System-level notices (including action-result feedback); service
   *  output goes through the service-line path */
  function push(project: string, level: LogLevel, msg: string) {
    append({ time: timestamp(), project, level, stream: "system", msg })
  }

  function append(entry: LogEntry) {
    entries.value.push(entry)
    const count = (counts.get(entry.project) ?? 0) + 1
    counts.set(entry.project, count)
    if (count <= PER_PROJECT_MAX) return
    // Evict the project's oldest (count - MAX) entries: other projects'
    // entries are interleaved, so remove exactly by index
    const drop = count - PER_PROJECT_MAX
    const idxs: number[] = []
    for (let i = 0; i < entries.value.length && idxs.length < drop; i++) {
      if (entries.value[i].project === entry.project) idxs.push(i)
    }
    for (let k = idxs.length - 1; k >= 0; k--) entries.value.splice(idxs[k], 1)
    counts.set(entry.project, PER_PROJECT_MAX)
  }

  /** Clear: with an id, clears only that project (memory + persisted
   *  file); without, clears the whole view */
  function clear(projectId?: string) {
    if (projectId == null) {
      entries.value = []
      counts.clear()
      return
    }
    entries.value = entries.value.filter((l) => l.project !== projectId)
    counts.set(projectId, 0)
    void api.clearProjectLogs(projectId).catch(() => {})
  }

  return { entries, filter, filtered, init, loadRecent, push, clear }
})

/** Hand-written convenience alias: system-level notices (not service output) */
export function systemLog(store: ReturnType<typeof useLogsStore>, level: LogLevel, msg: string) {
  store.push("system", level, msg)
}
