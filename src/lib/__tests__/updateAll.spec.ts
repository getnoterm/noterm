import { describe, expect, it, vi } from "vitest"
import type { CliEntry, CliTool } from "@/lib/cliTypes"
import {
  canUpdateEntry,
  runUpdateAllSerial,
  toUpdateAllItem,
  updateAllBatch,
} from "@/lib/updateAll"

/** 批量更新纯逻辑的条目构造（与 CliToolsPane.spec 的 entry 同构，此处零依赖组件） */
function entry(
  partial: { tool?: Partial<CliTool> } & Partial<Omit<CliEntry, "tool">> = {},
): CliEntry {
  const { tool, ...rest } = partial
  return {
    tool: {
      key: "npm:demo:demo",
      name: "demo",
      path: "/usr/local/bin/demo",
      source: "npm",
      package: "demo",
      version: "1.0.0",
      latest: "2.0.0",
      attribution: { kind: "unknown" },
      ...tool,
    },
    status: "update_available",
    pinned: false,
    ...rest,
  } as CliEntry
}

describe("updateAllBatch（可更新集计算）", () => {
  it("只收 update_available 且有升级通道的条目，保持清单顺序", () => {
    const tools = [
      entry(), // npm + update_available → 收
      entry({ status: "up_to_date", tool: { key: "npm:a:a", name: "a" } }), // 非可更新 → 不收
      entry({
        tool: { key: "bin:dws:dws", name: "dws", source: "standalone", package: undefined },
      }), // 独立无通道 → 不收
      entry({
        tool: { key: "bin:tman:tman", name: "tman", source: "standalone", package: undefined },
        update_cmd: "tman self update",
      }), // 自配升级命令 → 收
      entry({ tool: { key: "brew:gh:gh", name: "gh", source: "homebrew", package: "gh" } }), // brew → 收
    ]
    expect(updateAllBatch(tools).map((e) => e.tool.name)).toEqual(["demo", "tman", "gh"])
  })

  it("缺失条目（cli_missing）不进批量——配置在、本体不在，无可更新", () => {
    const tools = [entry(), entry({ tool: { key: "npm:gm:gm", name: "gm", cli_missing: true } })]
    expect(updateAllBatch(tools).map((e) => e.tool.name)).toEqual(["demo"])
    expect(canUpdateEntry(tools[1])).toBe(false)
  })
})

describe("runUpdateAllSerial（串行推进）", () => {
  it("逐个串行：前一个落地才发下一个；onProgress 按下标推进", async () => {
    const items = [
      { key: "k1", name: "a", version: "1.0.0" },
      { key: "k2", name: "b", version: "2.0.0" },
      { key: "k3", name: "c", version: "3.0.0" },
    ]
    const order: string[] = []
    let release!: () => void
    const gate = new Promise<void>((r) => {
      release = r
    })
    const runOne = vi.fn(async (key: string) => {
      order.push(key)
      if (key === "k1") await gate
    })
    const progress: number[] = []
    const pending = runUpdateAllSerial(
      items,
      runOne,
      () => undefined,
      (i) => progress.push(i),
    )
    await vi.waitFor(() => expect(order).toEqual(["k1"]))
    // k1 在途：后续不并发发起（前端不并发是第一道，引擎同源队列是第二道）
    expect(order).toHaveLength(1)
    expect(progress).toEqual([0])
    release()
    await pending
    expect(order).toEqual(["k1", "k2", "k3"])
    expect(progress).toEqual([0, 1, 2])
  })

  it("单个失败不阻塞后续；from→to 从动作后读回；失败结局带原因不带 to", async () => {
    const items = [
      { key: "k1", name: "a", version: "1.0.0" },
      { key: "k2", name: "b", version: "2.0.0" },
    ]
    const versions: Record<string, string | undefined> = { k1: "1.1.0", k2: "2.0.0" }
    const runOne = vi.fn(async (key: string) => {
      if (key === "k2") throw new Error("网络超时")
    })
    const outcomes = await runUpdateAllSerial(items, runOne, (key) => versions[key])
    expect(outcomes).toEqual([
      { key: "k1", name: "a", from: "1.0.0", to: "1.1.0", ok: true },
      { key: "k2", name: "b", from: "2.0.0", to: undefined, ok: false, reason: "网络超时" },
    ])
  })

  it("toUpdateAllItem 快照确认时刻的 key/名/版本（from 的来源）", () => {
    expect(toUpdateAllItem(entry())).toEqual({
      key: "npm:demo:demo",
      name: "demo",
      version: "1.0.0",
    })
  })
})
