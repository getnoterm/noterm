import { createPinia, setActivePinia } from "pinia"
import { beforeEach, describe, expect, it, vi } from "vitest"
import type { LogEvent, LogLine } from "@/lib/types"
import { useLogsStore } from "@/stores/logs"

// Mocks for the Tauri command and event layers: store unit tests never
// touch real IPC
vi.mock("@tauri-apps/api/event", () => ({
  listen: vi.fn(async () => () => {}),
}))

vi.mock("@/lib/commands", () => ({
  api: {
    tailLogs: vi.fn(async () => []),
    clearProjectLogs: vi.fn(async () => {}),
  },
}))

import { listen } from "@tauri-apps/api/event"
import { api } from "@/lib/commands"

function line(seq: number, text: string): LogLine {
  return { ts_ms: seq * 1000, seq, stream: "out", text }
}

beforeEach(() => {
  setActivePinia(createPinia())
  vi.clearAllMocks()
  vi.mocked(api.tailLogs).mockResolvedValue([])
})

describe("log line seq dedup (startup backfill × live stream)", () => {
  it("lines already applied live don't re-enter via backfill; out-of-order stale events are dropped too", async () => {
    // Capture the service-log listener to simulate the engine's event stream
    let onLog: ((e: { payload: LogEvent }) => void) | undefined
    vi.mocked(listen).mockImplementation(async (event, cb) => {
      if (event === "service-log") onLog = cb as typeof onLog
      return () => {}
    })

    const store = useLogsStore()
    await store.init()

    // A live line (seq=3) arriving after subscribing, before the backfill
    onLog?.({ payload: { project_id: "a", line: line(3, "live-3") } })

    // The backfill snapshot also contains seq=3 (the overlap window between
    // the engine ring snapshot and the event stream)
    vi.mocked(api.tailLogs).mockResolvedValue([
      line(1, "h-1"),
      line(2, "h-2"),
      line(3, "live-3"),
      line(4, "h-4"),
    ])
    await store.loadRecent(["a"])

    // The live line enters the panel first, the backfilled block appends
    // after it (the startup ordering consistent with the original
    // implementation); the key point is seq=3 appears exactly once, and
    // older history lines (h-1/h-2) aren't wrongly killed by a watermark
    expect(store.entries.map((e) => e.msg)).toEqual(["live-3", "h-1", "h-2", "h-4"])

    // Late duplicate/out-of-order events (arriving after broadcast backlog)
    // don't produce a second entry
    onLog?.({ payload: { project_id: "a", line: line(2, "stale-2") } })
    onLog?.({ payload: { project_id: "a", line: line(3, "live-3") } })
    expect(store.entries).toHaveLength(4)
    expect(store.entries.some((e) => e.msg === "stale-2")).toBe(false)
  })

  it("system-level notices don't take the seq channel and aren't deduplicated", () => {
    const store = useLogsStore()
    store.push("a", "error", "system notice")
    store.push("a", "error", "system notice")
    expect(store.entries).toHaveLength(2)
  })
})
