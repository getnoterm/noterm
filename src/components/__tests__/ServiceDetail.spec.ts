import { flushPromises, mount } from "@vue/test-utils"
import { createPinia, setActivePinia } from "pinia"
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest"
import ServiceDetail from "@/components/ServiceDetail.vue"
import { api } from "@/lib/commands"
import { t } from "@/lib/i18n"
import type { ServiceSnapshot, ServiceStatus } from "@/lib/types"
import { useCliToolsStore } from "@/stores/clitools"

// Tauri IPC / event-layer mocks: nothing inside the ServiceDetail tree
// touches the real shell — clipboard (log bundle copy), live_detail polling,
// and openExternal
vi.mock("@tauri-apps/plugin-clipboard-manager", () => ({
  writeText: vi.fn(async () => {}),
}))
vi.mock("@/lib/opener", () => ({
  revealInFinder: vi.fn(async () => {}),
  openExternal: vi.fn(async () => {}),
}))
vi.mock("@/lib/commands", () => ({
  api: {
    liveDetail: vi.fn(async () => null),
    terminalOpen: vi.fn(async () => {}),
    updateProject: vi.fn(async () => {}),
  },
}))

type ConfigFixture = Partial<ServiceSnapshot["config"]>
type StateFixture = Partial<ServiceSnapshot["state"]>

/** Build a snapshot: state fragments merge into the base (status is required, overridden per case) */
function snapshot(config: ConfigFixture = {}, state: StateFixture = {}): ServiceSnapshot {
  return {
    config: {
      id: "demo-api",
      name: "Demo API Service",
      path: "/Users/demo/projects/demo-api",
      command: "python -m http.server 8000",
      env: {},
      ...config,
    },
    state: {
      status: "stopped" as ServiceStatus,
      seq: 1,
      ...state,
    },
  }
}

const mounted: ReturnType<typeof mount>[] = []

function mountDetail(snap: ServiceSnapshot, tab: "info" | "logs" = "info") {
  const wrapper = mount(ServiceDetail, { props: { snapshot: snap, tab }, attachTo: document.body })
  mounted.push(wrapper)
  return wrapper
}

afterEach(() => {
  // Mounting the component starts a 3s live_detail poll; unmount per case prevents timers leaking across cases
  while (mounted.length) mounted.pop()?.unmount()
})

beforeEach(() => {
  setActivePinia(createPinia())
  vi.clearAllMocks()
  vi.mocked(api.liveDetail).mockResolvedValue({
    metrics: [],
    processes: [],
    probes: [],
    events: [],
  })
})

/** Action-row button texts (tab segment buttons carry role=tab; narrowed to the action row via the data-parity container, then excluded) */
function actionButtons(wrapper: ReturnType<typeof mount>) {
  return wrapper
    .find('[data-parity="detail-actions"]')
    .findAll("button")
    .filter((b) => !b.attributes("role")) // tab segment buttons have role=tab, exclude them
    .map((b) => ({ text: b.text().trim(), disabled: (b.element as HTMLButtonElement).disabled }))
}

describe("ServiceDetail header action row (primary button follows state)", () => {
  it("stopped: the action row is the primary Start button plus the always-on Edit config; clicking emits start/edit", async () => {
    const wrapper = mountDetail(snapshot())
    const buttons = actionButtons(wrapper)
    expect(buttons.map((b) => b.text)).toEqual([t("common.start"), t("detail.tipEdit")])
    await wrapper
      .find('[data-parity="detail-actions"]')
      .findAll("button")
      .find((b) => b.text().trim() === t("common.start"))
      ?.trigger("click")
    expect(wrapper.emitted("start")).toHaveLength(1)
  })

  it("running + reachable: primary Open button, secondary Stop first then Restart, then Edit config; clicks emit stop/restart/edit", async () => {
    const wrapper = mountDetail(
      snapshot({ url: "http://127.0.0.1:8000" }, { status: "running", pid: 48213 }),
    )
    const buttons = actionButtons(wrapper)
    expect(buttons.map((b) => b.text)).toEqual([
      t("ctx.openUrl"),
      t("common.stop"),
      t("common.restart"),
      t("detail.tipEdit"),
    ])
    expect(buttons.every((b) => !b.disabled)).toBe(true)
    const zone = wrapper.find('[data-parity="detail-actions"]').findAll("button")
    await zone.find((b) => b.text().trim() === t("common.stop"))?.trigger("click")
    await zone.find((b) => b.text().trim() === t("common.restart"))?.trigger("click")
    await zone.find((b) => b.text().trim() === t("detail.tipEdit"))?.trigger("click")
    expect(wrapper.emitted("stop")).toHaveLength(1)
    expect(wrapper.emitted("restart")).toHaveLength(1)
    expect(wrapper.emitted("edit")).toHaveLength(1)
  })

  it("starting: primary button disabled with a spinner; Open disabled (not running)", async () => {
    const starting = mountDetail(snapshot({ url: "http://127.0.0.1:8000" }, { status: "starting" }))
    const buttons = actionButtons(starting)
    expect(buttons.map((b) => b.text)).toEqual([
      t("common.start"),
      t("ctx.openUrl"),
      t("detail.tipEdit"),
    ])
    const disabledByText = Object.fromEntries(buttons.map((b) => [b.text, b.disabled]))
    expect(disabledByText[t("common.start")]).toBe(true)
    expect(disabledByText[t("ctx.openUrl")]).toBe(true)
    expect(starting.find('[data-parity="detail-actions"] .animate-spin')).toBeTruthy()

    // Stopped with an access URL configured → Open is present but disabled (same "not clickable while not running" policy)
    const stopped = mountDetail(snapshot({ url: "http://127.0.0.1:8000" }))
    const open = actionButtons(stopped).find((b) => b.text === t("ctx.openUrl"))
    expect(open?.disabled).toBe(true)
  })

  it("No UI service: no Open primary button, no URL row; running state shows Stop/Restart secondary buttons", async () => {
    const wrapper = mountDetail(
      snapshot({ url: "http://127.0.0.1:8000", no_ui: true }, { status: "running", pid: 1 }),
    )
    expect(wrapper.text()).not.toContain("http://127.0.0.1:8000")
    expect(actionButtons(wrapper).map((b) => b.text)).toEqual([
      t("common.stop"),
      t("common.restart"),
      t("detail.tipEdit"),
    ])
    // The access check card shows "not configured"
    expect(wrapper.text()).toContain(t("detail.noUi"))
  })

  it("running with a failed latest probe → the pill switches to running-but-unreachable and the primary button switches to Restart", async () => {
    vi.mocked(api.liveDetail).mockResolvedValue({
      metrics: [],
      processes: [],
      probes: [{ ts_ms: 1, ok: false, latency_ms: 0, error: "connection refused" }],
      events: [],
    })
    const wrapper = mountDetail(
      snapshot({ url: "http://127.0.0.1:8000" }, { status: "running", pid: 1 }),
    )
    await flushPromises()
    expect(wrapper.text()).toContain(t("detail.pillUnreachable"))
    const buttons = actionButtons(wrapper)
    expect(buttons[0].text).toBe(t("common.restart"))
    // Secondary buttons include Open; the unreachable state has no second Restart
    expect(buttons.filter((b) => b.text === t("common.restart"))).toHaveLength(1)
  })

  it("Edit config is always present and enabled regardless of state (starting included)", async () => {
    const starting = mountDetail(snapshot({}, { status: "starting" }))
    const edit = actionButtons(starting).find((b) => b.text === t("detail.tipEdit"))
    expect(edit).toBeTruthy()
    expect(edit?.disabled).toBe(false)
  })
})

describe("ServiceDetail context menu (right-click aggregates the page's actions)", () => {
  it("right-click on the surface prevents the default menu and emits menu", async () => {
    const wrapper = mountDetail(snapshot({ url: "http://127.0.0.1:8000" }, { status: "running" }))
    await wrapper.find(".vt-project-card").trigger("contextmenu")
    expect(wrapper.emitted("menu")).toHaveLength(1)
  })

  it("right-click inside inputs falls through (no emit; the system copy/paste menu owns editable fields)", async () => {
    const wrapper = mountDetail(snapshot({ note: "Demo project for QA" }))
    await wrapper.find(`span[title="${t("detail.clickToEdit")}"]`).trigger("click")
    const input = wrapper.find("input")
    expect(input.exists()).toBe(true)
    await input.trigger("contextmenu")
    expect(wrapper.emitted("menu")).toBeUndefined()
  })
})

describe("ServiceDetail two-column cards", () => {
  it("Runtime card rows all present; config in a separate Configuration card; both right-rail cards present", async () => {
    const wrapper = mountDetail(
      snapshot({}, { status: "running", pid: 48213, started_at_ms: Date.now() - 3_600_000 }),
    )
    const text = wrapper.text()
    expect(text).toContain(t("detail.runtime"))
    expect(text).toContain(t("detail.port"))
    expect(text).toContain(t("detail.pid"))
    expect(text).toContain("48213")
    expect(text).toContain(t("detail.uptime"))
    expect(text).toContain(t("detail.configuration"))
    expect(text).toContain(t("detail.command"))
    expect(text).toContain(t("detail.path"))
    expect(text).toContain(t("dialog.restartLabel"))
    expect(text).toContain(t("detail.accessCheck"))
    expect(text).toContain(t("detail.resources"))
    expect(text).toContain(t("detail.activity"))
  })

  it("Path row: a fitting path is byte-identical in shape to the Command row (plain cell, no truncation/title/wrapper); an over-budget path keeps the middle-truncated head/tail split", () => {
    const commandRow = mountDetail(snapshot())
    // Both cells share the exact same class list — selection geometry cannot differ
    const cmdCell = commandRow
      .findAll(".drow")
      .find((r) => r.text().includes(t("detail.command")))
      ?.find("div.font-mono")
    const fitting = mountDetail(snapshot({ path: "/Users/demo/code/fe-co" }))
    const fittingCell = fitting
      .findAll(".drow")
      .find((r) => r.text().includes(t("detail.path")))
      ?.find("div.font-mono")
    expect(fittingCell?.classes()).toEqual(cmdCell?.classes())
    expect(fittingCell?.attributes("title")).toBeUndefined()
    expect(fittingCell?.element.childNodes).toHaveLength(1)
    expect(fittingCell?.text()).toBe("~/code/fe-co")
    // No wrapper span inside the VALUE CELL (a card-wide span search would
    // hit every row's label span — this line never ran before, the
    // childNodes assertion above always threw first)
    expect(fittingCell?.find("span").exists()).toBe(false)

    // Over budget → head/tail spans (leading dirs ellipsized, name kept)
    const long = mountDetail(
      snapshot({ path: "/Users/demo/workspace/code/projects/very-long-project-name-here" }),
    )
    const longRow = long.findAll(".drow").find((r) => r.text().includes(t("detail.path")))
    expect(longRow?.find("span.flex").exists()).toBe(true)
    expect(longRow?.find("span.flex").text()).toContain("very-long-project-name-here")
  })

  it("error state: Runtime card error block (plain-language attribution + exit code), selectable plain text (one-click copy retired)", async () => {
    const wrapper = mountDetail(
      snapshot({}, { status: "error", exit_code: 1, message: "Port 9100 is already in use" }),
    )
    const text = wrapper.text()
    expect(text).toContain("Port 9100 is already in use")
    expect(text).toContain("exit 1")
    // One-click copy retired: no CopyValue/copy icon; values are selectable with the info tab's root container
    expect(wrapper.findComponent({ name: "CopyValue" }).exists()).toBe(false)
    expect(wrapper.find('[data-parity="detail-scroll"]').classes()).toContain("select-text")
  })

  it("env vars folded into the config card: only a masked count by default, the eye toggle reveals details", async () => {
    const wrapper = mountDetail(snapshot({ env: { API_KEY: "secret", NODE_ENV: "dev" } }))
    expect(wrapper.text()).toContain(t("detail.envCount", { n: 2 }))
    expect(wrapper.text()).not.toContain("API_KEY")
    await wrapper.find(`[aria-label="${t("detail.envShow")}"]`).trigger("click")
    expect(wrapper.text()).toContain("API_KEY")
    expect(wrapper.text()).toContain("secret")
  })

  it("command line is not inline-editable (same policy as Path: redefining fields go through the dialog), stays selectable plain text", async () => {
    const wrapper = mountDetail(snapshot({ note: "Demo project for QA" }))
    // The note is the only inline-edit entry: the clickToEdit hint appears only on the note row
    const editable = wrapper.findAll(`span[title="${t("detail.clickToEdit")}"]`)
    expect(editable).toHaveLength(1)
    expect(editable[0].text()).toContain("Demo project for QA")
    // Command line: clicking doesn't enter edit mode, no input appears
    await wrapper.find("div.select-text.font-mono").trigger("click")
    expect(wrapper.find("input").exists()).toBe(false)
  })

  it("note inline edit: click enters edit mode, blur saves via updateProject (full config sent back)", async () => {
    const wrapper = mountDetail(snapshot({ note: "Demo project for QA" }))
    await wrapper.find(`span[title="${t("detail.clickToEdit")}"]`).trigger("click")
    const input = wrapper.find("input")
    expect(input.element.value).toBe("Demo project for QA")
    input.element.value = "Local docs demo"
    await input.trigger("input")
    await input.trigger("blur")
    await flushPromises()
    expect(api.updateProject).toHaveBeenCalledTimes(1)
    const arg = vi.mocked(api.updateProject).mock.calls[0][0] as {
      note: string
      id: string
    }
    expect(arg.note).toBe("Local docs demo")
    expect(arg.id).toBe("demo-api")
  })

  it("inline edit: clicking outside the input also commits and exits (fallback for WKWebView clicks on unfocused areas not moving DOM focus, so blur never fires)", async () => {
    const wrapper = mountDetail(snapshot({ note: "Demo project for QA" }))
    await wrapper.find(`span[title="${t("detail.clickToEdit")}"]`).trigger("click")
    expect(wrapper.find("input").exists()).toBe(true)
    // Simulate clicking elsewhere on the page: capture-phase document pointerdown (value unchanged → exits without persisting)
    document.body.dispatchEvent(new Event("pointerdown", { bubbles: true }))
    await flushPromises()
    expect(wrapper.find("input").exists()).toBe(false)
    expect(api.updateProject).not.toHaveBeenCalled()
  })

  it("inline edit: clicking inside the input (positioning the cursor/selecting text) doesn't trigger a commit", async () => {
    const wrapper = mountDetail(snapshot({ note: "Demo project for QA" }))
    await wrapper.find(`span[title="${t("detail.clickToEdit")}"]`).trigger("click")
    const input = wrapper.find("input")
    input.element.dispatchEvent(new Event("pointerdown", { bubbles: true }))
    await flushPromises()
    expect(wrapper.find("input").exists()).toBe(true)
  })
})

describe("local tools (Tools×Projects dependency index, standalone block after the Activity card)", () => {
  it("rendered on hits (monospace name + source text); clicking emits open-tool with the identity key", async () => {
    const clitools = useCliToolsStore()
    clitools.projectTools = [
      { project_id: "demo-api", project_name: "Demo API Service", tools: [["brew:gh:gh", "gh"]] },
    ]
    clitools.tools = [
      {
        tool: {
          key: "brew:gh:gh",
          name: "gh",
          path: "/opt/homebrew/bin/gh",
          source: "homebrew",
          attribution: { kind: "unknown" },
        },
        status: null,
        pinned: false,
      },
    ]
    const wrapper = mountDetail(snapshot())
    expect(wrapper.text()).toContain(t("detail.localTools"))
    const row = wrapper.find(`button[title="${t("detail.localToolsJump", { name: "gh" })}"]`)
    expect(row.exists()).toBe(true)
    expect(row.text()).toContain("gh")
    expect(row.text()).toContain(t("cli.srcHomebrew"))
    await row.trigger("click")
    expect(wrapper.emitted("open-tool")?.at(-1)).toEqual(["brew:gh:gh"])
  })

  it("no hits means the block isn't rendered (an empty list means not looked up, not looked-up-and-none)", async () => {
    const wrapper = mountDetail(snapshot())
    expect(wrapper.text()).not.toContain(t("detail.localTools"))
  })
})
