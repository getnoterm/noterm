import { mount } from "@vue/test-utils"
import { describe, expect, it } from "vitest"
import ProjectSidebar from "@/components/ProjectSidebar.vue"
import { t } from "@/lib/i18n"

/** Projects-domain sidebar: "Running" is a live-state filter sitting
 *  between "All projects" and the grouping filters (tags, stacks); tags and
 *  stacks render as their own labeled sections behind hairline dividers */
function mountSidebar(props: Record<string, unknown> = {}) {
  return mount(ProjectSidebar, {
    props: {
      activeDomain: "projects",
      totalCount: 5,
      runningCount: 2,
      tags: [{ name: "web", count: 2 }],
      stacks: [{ name: "Python", count: 3 }],
      filter: { group: "all", value: "all" },
      ...props,
    },
    attachTo: document.body,
  })
}

/** Nav keys of the highlighted entries (is-active ∪ is-cursor) */
function highlightedKeys(wrapper: ReturnType<typeof mount>): string[] {
  return wrapper
    .findAll(".nav-item")
    .filter((n) => n.classes().includes("is-active") || n.classes().includes("is-cursor"))
    .map((n) => n.attributes("data-nav-key") ?? "")
}

describe("ProjectSidebar Running entry (projects domain)", () => {
  it("sits directly under All projects, ahead of the grouping filters, carrying the running count as a live badge", async () => {
    const wrapper = mountSidebar()
    await new Promise((r) => setTimeout(r, 0))
    expect(wrapper.findAll(".nav-item").map((n) => n.attributes("data-nav-key"))).toEqual([
      "all:all",
      "status:running",
      "tag:web",
      "stack:Python",
    ])
    const running = wrapper.find('[data-nav-key="status:running"]')
    expect(running.text()).toContain(t("sidebar.running"))
    expect(running.find(".nav-count").text()).toBe("2")
    // Live (something runs): the entry hook and the badge modifier carry the
    // accent highlight (scoped CSS)
    expect(running.classes()).toContain("is-live")
    expect(running.find(".nav-count.nav-badge").exists()).toBe(true)
    wrapper.unmount()
  })

  it("renders a zero count as 0 (the entry stays in place when nothing runs)", async () => {
    const wrapper = mountSidebar({ runningCount: 0 })
    await new Promise((r) => setTimeout(r, 0))
    const running = wrapper.find('[data-nav-key="status:running"]')
    expect(running.find(".nav-count").text()).toBe("0")
    // Nothing runs: a plain text count, the entry carries no accent highlight
    expect(running.classes()).not.toContain("is-live")
    expect(running.find(".nav-badge").exists()).toBe(false)
    wrapper.unmount()
  })

  it("clicking emits the status filter; the active state follows the filter prop; clicking again toggles back to All projects", async () => {
    const wrapper = mountSidebar()
    await new Promise((r) => setTimeout(r, 0))
    const running = wrapper.find('[data-nav-key="status:running"]')
    expect(running.classes()).not.toContain("is-active")

    await running.trigger("click")
    expect(wrapper.emitted("select")?.at(-1)?.[0]).toEqual({ group: "status", value: "running" })

    // Simulate App applying the filter: the entry is selected, All projects is not
    await wrapper.setProps({ filter: { group: "status", value: "running" } })
    expect(running.classes()).toContain("is-active")
    // Selected while live: the entry stays live (the accent icon and badge stay)
    expect(running.classes()).toContain("is-live")
    expect(running.attributes("aria-current")).toBe("true")
    expect(highlightedKeys(wrapper)).toEqual(["status:running"])

    // Clicking the selected entry toggles off back to All projects (standard filter-item interaction)
    await running.trigger("click")
    expect(wrapper.emitted("select")?.at(-1)?.[0]).toEqual({ group: "all", value: "all" })
    wrapper.unmount()
  })

  it("stays inactive while a grouping filter is selected (filters are mutually exclusive)", async () => {
    const wrapper = mountSidebar({ filter: { group: "stack", value: "Python" } })
    await new Promise((r) => setTimeout(r, 0))
    expect(wrapper.find('[data-nav-key="status:running"]').classes()).not.toContain("is-active")
    expect(highlightedKeys(wrapper)).toEqual(["stack:Python"])
    wrapper.unmount()
  })

  it("keyboard: ArrowDown from All projects lands on Running and applies the filter immediately", async () => {
    const wrapper = mountSidebar()
    await new Promise((r) => setTimeout(r, 0))
    await wrapper.find("nav").trigger("keydown", { key: "ArrowDown" })
    expect(wrapper.emitted("select")?.at(-1)?.[0]).toEqual({ group: "status", value: "running" })
    await wrapper.setProps({ filter: { group: "status", value: "running" } })
    expect(highlightedKeys(wrapper)).toEqual(["status:running"])
    wrapper.unmount()
  })
})

describe("ProjectSidebar sections (projects domain)", () => {
  it("gives tags and stacks their own labeled section behind a hairline, keeping the nav order", async () => {
    const wrapper = mountSidebar()
    await new Promise((r) => setTimeout(r, 0))
    expect(wrapper.findAll(".sidebar-label").map((n) => n.text())).toEqual([
      t("sidebar.projects"),
      t("sidebar.tags"),
      t("sidebar.stacks"),
    ])
    // One hairline per grouped section (tags, stacks); All projects and
    // Running share the Projects label without a divider between them
    expect(wrapper.findAll(".sidebar-divider")).toHaveLength(2)
    // Labels and dividers are not nav entries: keyboard order is unchanged
    expect(wrapper.findAll(".nav-item").map((n) => n.attributes("data-nav-key"))).toEqual([
      "all:all",
      "status:running",
      "tag:web",
      "stack:Python",
    ])
    wrapper.unmount()
  })

  it("drops the Tags section (label and divider) when no project is tagged", async () => {
    const wrapper = mountSidebar({ tags: [] })
    await new Promise((r) => setTimeout(r, 0))
    expect(wrapper.findAll(".sidebar-label").map((n) => n.text())).toEqual([
      t("sidebar.projects"),
      t("sidebar.stacks"),
    ])
    expect(wrapper.findAll(".sidebar-divider")).toHaveLength(1)
    wrapper.unmount()
  })

  it("renders no divider when neither tags nor stacks exist", async () => {
    const wrapper = mountSidebar({ tags: [], stacks: [] })
    await new Promise((r) => setTimeout(r, 0))
    expect(wrapper.findAll(".sidebar-label").map((n) => n.text())).toEqual([t("sidebar.projects")])
    expect(wrapper.findAll(".sidebar-divider")).toHaveLength(0)
    wrapper.unmount()
  })
})
