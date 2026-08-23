import { createPinia, setActivePinia } from "pinia"
import { beforeEach, describe, expect, it, vi } from "vitest"
import type { LogEvent, LogLine } from "@/lib/types"
import { useLogsStore } from "@/stores/logs"

// Tauri 命令层与事件层的 mock：store 单测不触碰真实 IPC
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

describe("日志行 seq 去重（启动回填 × 实时流）", () => {
  it("实时已应用的行不再经回填重复进入；乱序旧事件同样被丢弃", async () => {
    // 捕获 service-log 监听器，模拟引擎事件推流
    let onLog: ((e: { payload: LogEvent }) => void) | undefined
    vi.mocked(listen).mockImplementation(async (event, cb) => {
      if (event === "service-log") onLog = cb as typeof onLog
      return () => {}
    })

    const store = useLogsStore()
    await store.init()

    // 订阅之后、回填之前到达的实时行（seq=3）
    onLog?.({ payload: { project_id: "a", line: line(3, "live-3") } })

    // 回填快照里同样含 seq=3（引擎环快照与事件流的重叠窗口）
    vi.mocked(api.tailLogs).mockResolvedValue([
      line(1, "h-1"),
      line(2, "h-2"),
      line(3, "live-3"),
      line(4, "h-4"),
    ])
    await store.loadRecent(["a"])

    // 实时行先入面板、回填块追加其后（与原实现一致的启动期顺序）；关键是
    // seq=3 只出现一次，且更旧的历史行（h-1/h-2）不因水位被误杀
    expect(store.entries.map((e) => e.msg)).toEqual(["live-3", "h-1", "h-2", "h-4"])

    // 迟到的重复/乱序事件（广播积压后到达）不产生第二条
    onLog?.({ payload: { project_id: "a", line: line(2, "stale-2") } })
    onLog?.({ payload: { project_id: "a", line: line(3, "live-3") } })
    expect(store.entries).toHaveLength(4)
    expect(store.entries.some((e) => e.msg === "stale-2")).toBe(false)
  })

  it("系统级提示不走 seq 通道，不受去重影响", () => {
    const store = useLogsStore()
    store.push("a", "error", "系统消息")
    store.push("a", "error", "系统消息")
    expect(store.entries).toHaveLength(2)
  })
})
