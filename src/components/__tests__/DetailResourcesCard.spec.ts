import { mount } from "@vue/test-utils"
import { beforeEach, describe, expect, it } from "vitest"
import DetailResourcesCard from "@/components/DetailResourcesCard.vue"
import { locale } from "@/lib/i18n"
import type { LiveDetail, ServiceSnapshot } from "@/lib/types"

beforeEach(() => {
  locale.value = "zh"
})

function snapshot(): ServiceSnapshot {
  return {
    config: {
      id: "demo-api",
      name: "演示 API 服务",
      path: "/Users/demo/projects/demo-api",
      command: "python -m http.server 8000",
      env: {},
    },
    state: { status: "running", seq: 1 },
  }
}

function live(): LiveDetail {
  return {
    metrics: [{ ts_ms: 1, cpu_percent: 12.5, mem_bytes: 120 * 1024 * 1024 }],
    processes: [
      { pid: 100, name: "python", cpu_percent: 9.5, mem_bytes: 90 * 1024 * 1024, depth: 0 },
      { pid: 101, name: "http.server", cpu_percent: 3.0, mem_bytes: 30 * 1024 * 1024, depth: 1 },
    ],
    probes: [],
    events: [],
  }
}

describe("DetailResourcesCard process-tree switch", () => {
  /** The top-5 memory legend always lists process names; the tree adds a second occurrence when open */
  const nameSpans = (w: ReturnType<typeof mount>) =>
    w.findAll("span").filter((s) => s.text() === "http.server")

  it("renders as a System-Settings style row: label left, switch right, role=switch; off by default with the tree hidden", () => {
    const w = mount(DetailResourcesCard, { props: { snapshot: snapshot(), live: live() } })
    const row = w.find('[role="switch"]')
    expect(row.exists()).toBe(true)
    expect(row.attributes("aria-checked")).toBe("false")
    expect(row.text()).toContain("显示进程树")
    // The label is constant — the switch carries the on/off (the old
    // 展开/收起 text swap is retired with it)
    expect(row.text()).not.toContain("展开进程树")
    // Tree closed: the process appears only in the memory legend
    expect(nameSpans(w)).toHaveLength(1)
    // Off track carries no accent (the neutral fill lives in the stylesheet)
    expect(row.find(".nt-switch").classes()).not.toContain("bg-accent")
  })

  it("toggling shows the process tree; the track turns accent and the knob slides (aria-checked drives both)", async () => {
    const w = mount(DetailResourcesCard, { props: { snapshot: snapshot(), live: live() } })
    const row = w.find('[role="switch"]')
    await row.trigger("click")
    expect(row.attributes("aria-checked")).toBe("true")
    expect(row.find(".nt-switch").classes()).toContain("bg-accent")
    // Tree open: the process rows join the legend
    expect(nameSpans(w).length).toBeGreaterThanOrEqual(2)
    // Row click again = off, tree folds away
    await row.trigger("click")
    expect(row.attributes("aria-checked")).toBe("false")
    expect(row.find(".nt-switch").classes()).not.toContain("bg-accent")
    expect(nameSpans(w)).toHaveLength(1)
  })

  it("no live processes = no switch row at all (nothing to reveal; the not-running card keeps its dimmed empty state)", () => {
    const w = mount(DetailResourcesCard, {
      props: { snapshot: snapshot(), live: { metrics: [], processes: [], probes: [], events: [] } },
    })
    expect(w.find('[role="switch"]').exists()).toBe(false)
  })
})
