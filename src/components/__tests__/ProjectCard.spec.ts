import { mount } from "@vue/test-utils"
import { createPinia } from "pinia"
import { beforeEach, describe, expect, it, vi } from "vitest"
import ProjectCard from "@/components/ProjectCard.vue"
import type { ServiceSnapshot } from "@/lib/types"

// Tauri IPC mock: invoke records calls (start/stop go through start_service/stop_service)
const invokeMock = vi.hoisted(() =>
  vi.fn(async (cmd: string, _args?: Record<string, unknown>) => {
    switch (cmd) {
      case "list_projects":
        return []
      case "start_service":
      case "stop_service":
        return { status: "running", seq: 2 }
      default:
        return null
    }
  }),
)

vi.mock("@tauri-apps/api/core", () => ({ invoke: invokeMock }))
vi.mock("@tauri-apps/api/event", () => ({ listen: vi.fn(async () => () => {}) }))
vi.mock("@tauri-apps/plugin-opener", () => ({
  openUrl: vi.fn(async () => {}),
  revealItemInDir: vi.fn(async () => {}),
}))

function snapshot(overrides: Partial<ServiceSnapshot> = {}): ServiceSnapshot {
  return {
    config: {
      id: "abc123",
      name: "Website Frontend",
      path: "/tmp/site",
      command: "npm run dev",
      env: {},
      url: "http://localhost:5173",
      stacks: [{ name: "Node.js", version: "20.11.0" }],
      tags: ["web"],
    },
    state: { status: "stopped", seq: 1 },
    ...overrides,
  }
}

function mountCard(snapshotValue: ServiceSnapshot) {
  return mount(ProjectCard, {
    props: { snapshot: snapshotValue },
    global: { plugins: [createPinia()] },
  })
}

beforeEach(() => {
  invokeMock.mockClear()
})

describe("ProjectCard smoke tests", () => {
  it("renders name and plain-language status; chips absent from the card (dense grids carry no badges)", () => {
    const wrapper = mountCard(snapshot())
    expect(wrapper.text()).toContain("Website Frontend")
    expect(wrapper.text()).toContain("Stopped")
    // Stack/tag badges are kept off cards per the anti-pattern; the sidebar groups and detail page carry them
    expect(wrapper.text()).not.toContain("Node.js")
    expect(wrapper.text()).not.toContain("20.11.0")
    expect(wrapper.text()).not.toContain("web")
    wrapper.unmount()
  })

  it("stopped shows the start button; clicking goes through start_service", async () => {
    const wrapper = mountCard(snapshot())
    const start = wrapper.find("button")
    await start.trigger("click")
    expect(invokeMock).toHaveBeenCalledWith("start_service", { id: "abc123" })
    wrapper.unmount()
  })

  it("running shows stop and open; open calls the system browser", async () => {
    const { openUrl } = await import("@tauri-apps/plugin-opener")
    // started_at_ms set 10s ago: skips the 3s "starting" display window so the open button appears
    const wrapper = mountCard(
      snapshot({ state: { status: "running", seq: 3, started_at_ms: Date.now() - 10_000 } }),
    )
    const buttons = wrapper.findAll("button")
    // The stop button is an icon-only control, located by title; open carries text
    const stop = buttons.find((b) => b.attributes("title") === "Stop")
    const visit = buttons.find((b) => b.text().includes("Open"))
    expect(stop).toBeTruthy()
    expect(visit).toBeTruthy()
    if (!stop || !visit) throw new Error("stop/open buttons not rendered")
    await stop.trigger("click")
    expect(invokeMock).toHaveBeenCalledWith("stop_service", { id: "abc123" })
    await visit.trigger("click")
    expect(openUrl).toHaveBeenCalledWith("http://localhost:5173")
    wrapper.unmount()
  })

  it("contextmenu triggers the menu event with screen coordinates", async () => {
    const wrapper = mountCard(snapshot())
    await wrapper.trigger("contextmenu", { clientX: 120, clientY: 80 })
    const emitted = wrapper.emitted("menu")
    expect(emitted).toBeTruthy()
    expect(emitted?.[0]?.[0]).toEqual({ x: 120, y: 80 })
    wrapper.unmount()
  })

  it("the card holds no keyboard duty: Enter/arrows are handled by the gallery container, the card doesn't hijack them", async () => {
    const wrapper = mountCard(snapshot())
    // Region keyboard model: the card itself is unfocusable with no key handlers —
    // keyboard path = gallery-container arrow selection + Enter opens detail (App.vue onGalleryKeydown)
    await wrapper.trigger("keydown", { key: "Enter" })
    await wrapper.trigger("keydown", { key: " " })
    expect(wrapper.emitted("open")).toBeUndefined()
    // Inner buttons are tabindex=-1: Tab never stops on card elements (clicks still work)
    const btn = wrapper.find("button")
    expect(btn.attributes("tabindex")).toBe("-1")
    wrapper.unmount()
  })
})
