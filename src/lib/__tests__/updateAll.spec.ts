import { describe, expect, it, vi } from "vitest"
import type { CliEntry, CliTool } from "@/lib/cliTypes"
import {
  canUpdateEntry,
  runUpdateAllSerial,
  toUpdateAllItem,
  updateAllBatch,
} from "@/lib/updateAll"

/** Entry builder for the batch-update pure logic (isomorphic to
 * CliToolsPane.spec's entry; zero component dependencies here) */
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

describe("updateAllBatch (updatable-set computation)", () => {
  it("collects only update_available entries with an upgrade channel, preserving list order", () => {
    const tools = [
      entry(), // npm + update_available → collected
      entry({ status: "up_to_date", tool: { key: "npm:a:a", name: "a" } }), // not updatable → not collected
      entry({
        tool: { key: "bin:dws:dws", name: "dws", source: "standalone", package: undefined },
      }), // standalone without a channel → not collected
      entry({
        tool: { key: "bin:tman:tman", name: "tman", source: "standalone", package: undefined },
        update_cmd: "tman self update",
      }), // self-configured update command → collected
      entry({ tool: { key: "brew:gh:gh", name: "gh", source: "homebrew", package: "gh" } }), // brew → collected
    ]
    expect(updateAllBatch(tools).map((e) => e.tool.name)).toEqual(["demo", "tman", "gh"])
  })

  it("missing entries (cli_missing) don't join the batch — config present, binary gone, nothing to update", () => {
    const tools = [entry(), entry({ tool: { key: "npm:gm:gm", name: "gm", cli_missing: true } })]
    expect(updateAllBatch(tools).map((e) => e.tool.name)).toEqual(["demo"])
    expect(canUpdateEntry(tools[1])).toBe(false)
  })
})

describe("runUpdateAllSerial (serial advancement)", () => {
  it("serial one at a time: the next starts only after the previous lands; onProgress advances by index", async () => {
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
    // k1 in flight: nothing else fires concurrently (frontend
    // non-concurrency is the first line, the engine's same-origin queue the
    // second)
    expect(order).toHaveLength(1)
    expect(progress).toEqual([0])
    release()
    await pending
    expect(order).toEqual(["k1", "k2", "k3"])
    expect(progress).toEqual([0, 1, 2])
  })

  it("a single failure doesn't block the rest; from→to read back after the action; failure outcomes carry a reason but no to", async () => {
    const items = [
      { key: "k1", name: "a", version: "1.0.0" },
      { key: "k2", name: "b", version: "2.0.0" },
    ]
    const versions: Record<string, string | undefined> = { k1: "1.1.0", k2: "2.0.0" }
    const runOne = vi.fn(async (key: string) => {
      if (key === "k2") throw new Error("network timeout")
    })
    const outcomes = await runUpdateAllSerial(items, runOne, (key) => versions[key])
    expect(outcomes).toEqual([
      { key: "k1", name: "a", from: "1.0.0", to: "1.1.0", ok: true },
      { key: "k2", name: "b", from: "2.0.0", to: undefined, ok: false, reason: "network timeout" },
    ])
  })

  it("toUpdateAllItem snapshots key/name/version at confirmation time (the source of from)", () => {
    expect(toUpdateAllItem(entry())).toEqual({
      key: "npm:demo:demo",
      name: "demo",
      version: "1.0.0",
    })
  })
})
