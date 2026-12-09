import { writeText } from "@tauri-apps/plugin-clipboard-manager"
import { ask } from "@tauri-apps/plugin-dialog"
import { flushPromises, mount } from "@vue/test-utils"
import { createPinia, setActivePinia } from "pinia"
import { beforeEach, describe, expect, it, vi } from "vitest"
import CliToolsPane from "@/components/CliToolsPane.vue"
import ProjectSidebar from "@/components/ProjectSidebar.vue"
import type { CliActionLog, CliEntry, CliSnapshot, CliTool } from "@/lib/cliTypes"
import { api } from "@/lib/commands"
import { t, tError } from "@/lib/i18n"
import { popupNativeMenu } from "@/lib/nativeMenu"
import { revealInFinder } from "@/lib/opener"
import { useCliToolsStore } from "@/stores/clitools"
import { useToastsStore } from "@/stores/toasts"

// Tauri IPC / event-layer mocks: component unit tests never touch the real
// shell. Listeners are captured into an array — tests can simulate
// Rust-side event broadcasts (cli-action-log etc.)
const eventListeners: Array<{ event: string; handler: (e: { payload: unknown }) => void }> = []
vi.mock("@tauri-apps/api/event", () => ({
  listen: vi.fn(async (event: string, handler: (e: { payload: unknown }) => void) => {
    eventListeners.push({ event, handler })
    return () => {}
  }),
}))
vi.mock("@tauri-apps/plugin-dialog", () => ({ ask: vi.fn() }))
vi.mock("@tauri-apps/plugin-clipboard-manager", () => ({
  writeText: vi.fn(async () => {}),
}))
vi.mock("@/lib/opener", () => ({
  revealInFinder: vi.fn(async () => {}),
  openExternal: vi.fn(async () => {}),
}))
vi.mock("@/lib/nativeMenu", () => ({
  popupNativeMenu: vi.fn(
    async (
      entries: Array<{ type: string; id?: string; disabled?: boolean }>,
      onAction: (id: string) => void,
    ) => {
      // Exposed to the test side: calling onAction directly simulates a menu selection
      ;(popupNativeMenu as unknown as { lastEntries: unknown }).lastEntries = entries
      ;(popupNativeMenu as unknown as { lastAction: unknown }).lastAction = onAction
    },
  ),
}))
vi.mock("@/lib/commands", () => ({
  api: {
    cliSnapshot: vi.fn(async () => ({ tools: [], seq: 0 })),
    cliRescan: vi.fn(async () => true),
    cliFetchHelp: vi.fn(async () => "Usage: demo…"),
    cliCheckUpdates: vi.fn(async () => {}),
    cliSetUser: vi.fn(async () => {}),
    cliRunAction: vi.fn(async () => {}),
    cliRunUserCommand: vi.fn(async () => ""),
    terminalOpen: vi.fn(async () => {}),
    terminalSetDefault: vi.fn(async () => {}),
    cliActionLog: vi.fn(async () => null),
  },
}))

type EntryFixture = Partial<Omit<CliEntry, "tool">> & { tool?: Partial<CliTool> }

/** Build a snapshot entry: merge the tool fragment into the base first, then spread the outer fields (the wrong order would let the fragment overwrite the whole tool) */
function entry(partial: EntryFixture = {}): CliEntry {
  const { tool, ...rest } = partial
  return {
    tool: {
      key: "npm:demo:demo",
      name: "demo",
      path: "/opt/homebrew/bin/demo",
      source: "homebrew",
      package: "demo",
      version: "1.0.0",
      latest: "2.0.0",
      installed_at_ms: Date.now() - 86_400_000,
      attribution: { kind: "agent", agent: "Claude Code" },
      ...tool,
    },
    status: "update_available",
    checkable: true,
    pinned: false,
    ...rest,
  } as CliEntry
}

beforeEach(() => {
  setActivePinia(createPinia())
  vi.clearAllMocks()
  // ask's Once implementations survive clearAllMocks: an unconsumed Once
  // leaks across test cases (FIFO misalignment taints every later
  // confirmation), so each case starts from a clean queue
  vi.mocked(ask).mockReset()
  eventListeners.length = 0
})

describe("CliToolsPane rendering", () => {
  it.each(["card", "list"] as const)(
    "mounts without crashing (%s view, covering all statuses/sources/attributions)",
    async (viewForm) => {
      vi.mocked(api.cliSnapshot).mockResolvedValue({
        tools: [
          entry(),
          entry({
            status: "not_checked",
            tool: {
              key: "s:a:a",
              name: "a",
              source: "standalone",
              attribution: { kind: "unknown" },
            },
          }),
          entry({
            status: "up_to_date",
            pinned: true,
            note: "note",
            tool: {
              key: "c:b:b",
              name: "b",
              source: "cargo",
              attribution: { kind: "inferred", evidence: "brew install b" },
            },
          }),
          entry({ status: "ignored" }),
          entry({
            status: "not_checked",
            tool: { attribution: { kind: "manual" }, latest: undefined },
          }),
        ],
        seq: 1,
      } as CliSnapshot)
      const store = useCliToolsStore()
      await store.init()
      const wrapper = mount(CliToolsPane, {
        props: { search: "", filter: "all", viewForm },
      })
      await new Promise((r) => setTimeout(r, 0))
      expect(wrapper.text()).toContain("demo")
    },
  )

  it("detail overlay and attribution-fix sheet open without crashing", async () => {
    vi.mocked(api.cliSnapshot).mockResolvedValue({
      tools: [entry()],
      seq: 1,
    } as CliSnapshot)
    const store = useCliToolsStore()
    await store.init()
    const wrapper = mount(CliToolsPane, {
      props: { search: "", filter: "all", viewForm: "card" },
      attachTo: document.body,
    })
    await new Promise((r) => setTimeout(r, 0))
    // Click the first card to open the detail (cards are article elements; Enter takes the same path)
    const card = wrapper.find("article")
    await card.trigger("click")
    expect(wrapper.text()).toContain(t("cli.infoSource"))
    // Detail context reported to the TitleBar (the minimal set the ⋯
    // menu/pin need); brew + update available → uninstallable, registry
    // page openable; canReveal follows the path's presence (Finder lives
    // in the ⋯ menu in the tools domain)
    const last = wrapper.emitted("detail-change")?.at(-1)?.[0]
    expect(last).toMatchObject({
      name: "demo",
      ignored: false,
      canTerminal: true,
      canReveal: true,
      canRegistry: true,
      canUninstall: true,
    })
    // Page-header action row (v6 action placement): update (new version
    // available) + check-for-updates present; Finder is not in the action
    // row (it lives in the ⋯ menu). Button copy is matched exactly —
    // "Update" is a substring of "Check for updates", so contains won't do
    const actionButtons = wrapper
      .find('[data-parity="detail-actions"]')
      .findAll("button")
      .map((b) => b.text().trim())
    expect(actionButtons).toContain(t("cli.update"))
    expect(actionButtons).toContain(t("cli.checkUpdates"))
    expect(actionButtons).not.toContain(t("cli.revealInFinder"))
    // Update = accent solid primary button; check-for-updates stays neutral
    const updateBtn = wrapper
      .find('[data-parity="detail-actions"]')
      .findAll("button")
      .find((b) => b.text().trim() === t("cli.update"))
    expect(updateBtn?.classes()).toContain("bg-accent")
    // Common commands card (right rail): label above, value below;
    // clicking a command line = select + copy; the CopyValue copy icon no
    // longer appears inside the card (.copy-item)
    const cmdCard = wrapper.findAll("section").find((s) => s.text().includes(t("cli.cmdCard")))
    expect(cmdCard).toBeTruthy()
    expect(cmdCard?.findAll(".copy-item") ?? []).toHaveLength(0)
    const cmdRow = cmdCard?.find('[role="button"]')
    expect(cmdRow?.text()).toContain("brew install demo")
    await cmdRow?.trigger("click")
    expect(writeText).toHaveBeenCalledWith("brew install demo")
    // Open the attribution-fix sheet (entry is in the attribution value area; it Teleports to body, outside the wrapper tree)
    await wrapper
      .findAll("button")
      .find((b) => b.attributes("title") === t("cli.attribEditHint"))
      ?.trigger("click")
    await new Promise((r) => setTimeout(r, 0))
    expect(document.body.textContent).toContain(t("cli.attrFixTitle"))
    wrapper.unmount()
    // Self-cleanup on unmount: the TitleBar doesn't stay stuck in detail state
    const afterUnmount = wrapper.emitted("detail-change")?.at(-1)?.[0]
    expect(afterUnmount).toBeNull()
  })

  it("attribution fix: options form one tight radio group; picking AI reveals the Agent name input", async () => {
    vi.mocked(api.cliSnapshot).mockResolvedValue({
      tools: [entry()],
      seq: 1,
    } as CliSnapshot)
    const store = useCliToolsStore()
    await store.init()
    const wrapper = mount(CliToolsPane, {
      props: { search: "", filter: "all", viewForm: "card" },
      attachTo: document.body,
    })
    await new Promise((r) => setTimeout(r, 0))
    await wrapper.find("article").trigger("click")
    await wrapper
      .findAll("button")
      .find((b) => b.attributes("title") === t("cli.attribEditHint"))
      ?.trigger("click")
    await new Promise((r) => setTimeout(r, 0))
    const radios = Array.from(document.body.querySelectorAll('[role="radio"]'))
    expect(radios).toHaveLength(3)
    const aiRadio = radios.find((r) => r.textContent?.includes(t("cli.attrAi")))
    expect(aiRadio).toBeTruthy()
    aiRadio?.dispatchEvent(new Event("click"))
    await new Promise((r) => setTimeout(r, 0))
    const agentInput = document.body.querySelector(`input[aria-label="${t("cli.attrAgentName")}"]`)
    expect(agentInput).not.toBeNull()
    wrapper.unmount()
  })

  it("note is click-to-edit: clicking the placeholder enters input; blur auto-saves (no save button)", async () => {
    vi.mocked(api.cliSnapshot).mockResolvedValue({
      tools: [entry()],
      seq: 1,
    } as CliSnapshot)
    const store = useCliToolsStore()
    await store.init()
    const wrapper = mount(CliToolsPane, {
      props: { search: "", filter: "all", viewForm: "card" },
    })
    await new Promise((r) => setTimeout(r, 0))
    await wrapper.find("article").trigger("click")
    const hint = wrapper.findAll("button").find((b) => b.text() === t("cli.noteHint"))
    expect(hint).toBeTruthy()
    await hint?.trigger("click")
    const input = wrapper.find(`input[placeholder="${t("cli.notePlaceholder")}"]`)
    expect(input.exists()).toBe(true)
    await input.setValue("internal company tool")
    await input.trigger("blur")
    await flushPromises()
    expect(api.cliSetUser).toHaveBeenCalledWith("npm:demo:demo", { note: "internal company tool" })
  })

  it("card update button: appears before the check button when an update is available; clicking runs the update action", async () => {
    vi.mocked(api.cliSnapshot).mockResolvedValue({
      tools: [entry()],
      seq: 1,
    } as CliSnapshot)
    const store = useCliToolsStore()
    await store.init()
    const wrapper = mount(CliToolsPane, {
      props: { search: "", filter: "all", viewForm: "card" },
    })
    await new Promise((r) => setTimeout(r, 0))
    // Update button first (highest-frequency action), check button after
    const btns = wrapper.findAll(".control-btn")
    expect(btns.length).toBe(2)
    expect(btns[0].attributes("title")).toBe(t("cli.update"))
    await btns[0].trigger("click")
    await flushPromises()
    expect(api.cliRunAction).toHaveBeenCalledWith("npm:demo:demo", "update")
    wrapper.unmount()
  })

  it("card update button: absent with no new version and no self-configured upgrade command (check button only)", async () => {
    vi.mocked(api.cliSnapshot).mockResolvedValue({
      tools: [entry({ status: "up_to_date" })],
      seq: 1,
    } as CliSnapshot)
    const store = useCliToolsStore()
    await store.init()
    const wrapper = mount(CliToolsPane, {
      props: { search: "", filter: "all", viewForm: "card" },
    })
    await new Promise((r) => setTimeout(r, 0))
    const btns = wrapper.findAll(".control-btn")
    expect(btns.length).toBe(1)
    expect(btns[0].attributes("title")).toBe(t("cli.checkUpdates"))
    wrapper.unmount()
  })

  it("card ⟳ checks only that tool (carrying the identity key), not everything", async () => {
    vi.mocked(api.cliSnapshot).mockResolvedValue({
      tools: [entry()],
      seq: 1,
    } as CliSnapshot)
    const store = useCliToolsStore()
    await store.init()
    const wrapper = mount(CliToolsPane, {
      props: { search: "", filter: "all", viewForm: "card" },
    })
    await new Promise((r) => setTimeout(r, 0))
    const checkBtn = wrapper.find(`[title="${t("cli.checkUpdates")}"]`)
    expect(checkBtn.exists()).toBe(true)
    await checkBtn.trigger("click")
    await flushPromises()
    expect(api.cliCheckUpdates).toHaveBeenCalledWith("npm:demo:demo")
  })

  it("region keyboard: arrows move the cursor selection (list view role=option + aria-activedescendant)", async () => {
    vi.mocked(api.cliSnapshot).mockResolvedValue({
      tools: [
        entry(),
        entry({ tool: { key: "s:a:a", name: "a" } }),
        entry({ tool: { key: "c:b:b", name: "b" } }),
      ],
      seq: 1,
    } as CliSnapshot)
    const store = useCliToolsStore()
    await store.init()
    const wrapper = mount(CliToolsPane, {
      props: { search: "", filter: "all", viewForm: "list" },
    })
    await new Promise((r) => setTimeout(r, 0))
    const region = wrapper.find("[data-tools-region]")
    const rows = wrapper.findAll("[data-row-id]")
    expect(rows).toHaveLength(3)

    // The first ArrowDown lands on the first row (empty cursor → 0); press again to reach the second row
    await region.trigger("keydown", { key: "ArrowDown" })
    expect(rows[0].classes()).toContain("row-selected")
    expect(rows[0].attributes("aria-selected")).toBe("true")
    await region.trigger("keydown", { key: "ArrowDown" })
    expect(rows[1].classes()).toContain("row-selected")
    expect(rows[0].classes()).not.toContain("row-selected")
    // The keyboard cursor advances with the row (screen reader position)
    const listbox = wrapper.find('[role="listbox"]')
    expect(listbox.attributes("aria-activedescendant")).toBe("cli-row-s:a:a")
    // List view doesn't consume left/right keys (vertical movement only)
    await region.trigger("keydown", { key: "ArrowRight" })
    expect(rows[1].classes()).toContain("row-selected")
  })

  it("region keyboard: card grid arrows + Enter opens the detail (region model; cards themselves are not focusable)", async () => {
    vi.mocked(api.cliSnapshot).mockResolvedValue({
      tools: [
        entry(),
        entry({ tool: { key: "s:a:a", name: "a" } }),
        entry({ tool: { key: "c:b:b", name: "b" } }),
      ],
      seq: 1,
    } as CliSnapshot)
    const store = useCliToolsStore()
    await store.init()
    const wrapper = mount(CliToolsPane, {
      props: { search: "", filter: "all", viewForm: "card" },
    })
    await new Promise((r) => setTimeout(r, 0))
    // Region model: cards are no longer standalone buttons (Tab stops converge on the region container)
    const card = wrapper.find("article")
    expect(card.attributes("role")).toBeUndefined()
    expect(card.attributes("tabindex")).toBeUndefined()

    const region = wrapper.find("[data-tools-region]")
    const cards = wrapper.findAll("article")
    await region.trigger("keydown", { key: "ArrowRight" })
    expect(cards[0].classes()).toContain("is-selected")
    await region.trigger("keydown", { key: "ArrowRight" })
    expect(cards[1].classes()).toContain("is-selected")
    await region.trigger("keydown", { key: "ArrowLeft" })
    expect(cards[0].classes()).toContain("is-selected")

    // Enter opens the cursor row's detail; entering the detail clears the list selection
    await region.trigger("keydown", { key: "Enter" })
    await new Promise((r) => setTimeout(r, 0))
    expect(wrapper.text()).toContain(t("cli.infoSource"))
    expect(wrapper.find("article").exists()).toBe(false)
  })

  it("⌘/⇧ click multi-selects, ⌘A selects all, blank click clears (Finder conventions)", async () => {
    vi.mocked(api.cliSnapshot).mockResolvedValue({
      tools: [
        entry(),
        entry({ tool: { key: "s:a:a", name: "a" } }),
        entry({ tool: { key: "c:b:b", name: "b" } }),
      ],
      seq: 1,
    } as CliSnapshot)
    const store = useCliToolsStore()
    await store.init()
    const wrapper = mount(CliToolsPane, {
      props: { search: "", filter: "all", viewForm: "card" },
    })
    await new Promise((r) => setTimeout(r, 0))
    const region = wrapper.find("[data-tools-region]")
    const cards = wrapper.findAll("article")

    // ⌘-click the second card: toggles that card (no detail open)
    await cards[1].trigger("click", { metaKey: true })
    expect(cards[1].classes()).toContain("is-selected")
    expect(cards[0].classes()).not.toContain("is-selected")
    // ⇧-click the third card: range-select from the anchor (the second card)
    await cards[2].trigger("click", { shiftKey: true })
    expect(cards[1].classes()).toContain("is-selected")
    expect(cards[2].classes()).toContain("is-selected")
    // Selection count reported (consumed by the App status bar)
    expect(wrapper.emitted("selection-change")?.at(-1)).toEqual([2])

    // ⌘A selects all
    await region.trigger("keydown", { key: "a", metaKey: true })
    for (const c of cards) expect(c.classes()).toContain("is-selected")
    expect(wrapper.emitted("selection-change")?.at(-1)).toEqual([3])

    // Click blank space in the region (not a row, not a button) clears the multi-selection
    await region.trigger("click")
    for (const c of cards) expect(c.classes()).not.toContain("is-selected")
    expect(wrapper.emitted("selection-change")?.at(-1)).toEqual([0])
  })

  it("right-clicking an unselected row: the selection resets to that row (Finder convention)", async () => {
    vi.mocked(api.cliSnapshot).mockResolvedValue({
      tools: [entry(), entry({ tool: { key: "s:a:a", name: "a" } })],
      seq: 1,
    } as CliSnapshot)
    const store = useCliToolsStore()
    await store.init()
    const wrapper = mount(CliToolsPane, {
      props: { search: "", filter: "all", viewForm: "list" },
    })
    await new Promise((r) => setTimeout(r, 0))
    const rows = wrapper.findAll("[data-row-id]")
    await rows[1].trigger("contextmenu")
    expect(rows[1].classes()).toContain("row-selected")
    expect(rows[0].classes()).not.toContain("row-selected")
  })

  it("attribution sheet: window-level Esc closes the sheet without also closing the detail", async () => {
    vi.mocked(api.cliSnapshot).mockResolvedValue({
      tools: [entry()],
      seq: 1,
    } as CliSnapshot)
    const store = useCliToolsStore()
    await store.init()
    const wrapper = mount(CliToolsPane, {
      props: { search: "", filter: "all", viewForm: "card" },
      attachTo: document.body,
    })
    await new Promise((r) => setTimeout(r, 0))
    await wrapper.find("article").trigger("click")
    await wrapper
      .findAll("button")
      .find((b) => b.attributes("title") === t("cli.attribEditHint"))
      ?.trigger("click")
    await new Promise((r) => setTimeout(r, 0))
    expect(document.body.textContent).toContain(t("cli.attrFixTitle"))

    // The sheet Teleports to body, so Esc must be caught by a
    // window-level listener (one on the pane root div would never fire);
    // meanwhile the pane's detail-close listener must yield
    window.dispatchEvent(new KeyboardEvent("keydown", { key: "Escape" }))
    await new Promise((r) => setTimeout(r, 0))
    expect(document.body.textContent).not.toContain(t("cli.attrFixTitle"))
    expect(wrapper.text()).toContain(t("cli.infoSource")) // the sheet's Esc doesn't swallow the detail
    wrapper.unmount()
  })

  it("context menu: status actions on top / destructive at the bottom; the terminal action carries the binary's directory", async () => {
    vi.mocked(api.cliSnapshot).mockResolvedValue({
      tools: [entry()],
      seq: 1,
    } as CliSnapshot)
    const store = useCliToolsStore()
    await store.init()
    const wrapper = mount(CliToolsPane, {
      props: { search: "", filter: "all", viewForm: "card" },
    })
    await new Promise((r) => setTimeout(r, 0))
    await wrapper.find("article").trigger("contextmenu")
    await new Promise((r) => setTimeout(r, 0))

    const entries = (
      popupNativeMenu as unknown as {
        lastEntries: Array<{ type: string; id?: string; disabled?: boolean }>
      }
    ).lastEntries
    const ids = entries.filter((e) => e.type === "item").map((e) => e.id)
    // Same shape as the projects-domain context menu: status actions on top (check/update) → view/open → config → uninstall at the bottom
    expect(ids[0]).toBe("check")
    expect(ids[1]).toBe("update")
    expect(ids).toContain("terminal")
    expect(ids).toContain("reveal")
    expect(ids).toContain("copyPath")
    expect(ids).toContain("pin")
    expect(ids).toContain("ignore")
    expect(ids.at(-1)).toBe("uninstall") // destructive action at the bottom
    expect(ids).not.toContain("copyInstall") // absent when there is no verbatim install command
    const terminalItem = entries.find((e) => e.id === "terminal")
    expect(terminalItem?.disabled).toBeFalsy()

    // Selecting "Open in Terminal" → carries the binary's directory (directory semantics)
    const onAction = (popupNativeMenu as unknown as { lastAction: (id: string) => void }).lastAction
    onAction("terminal")
    await flushPromises()
    expect(api.terminalOpen).toHaveBeenCalledWith("/opt/homebrew/bin")
    wrapper.unmount()
  })

  it('no-match copy says "tools" instead of reusing the projects domain\'s "projects"', async () => {
    vi.mocked(api.cliSnapshot).mockResolvedValue({
      tools: [entry()],
      seq: 1,
    } as CliSnapshot)
    const store = useCliToolsStore()
    await store.init()
    const wrapper = mount(CliToolsPane, {
      props: { search: "zzz-nonexistent-tool", filter: "all", viewForm: "card" },
    })
    await new Promise((r) => setTimeout(r, 0))
    expect(wrapper.text()).toContain(t("cli.noMatch", { query: "zzz-nonexistent-tool" }))
  })

  it('view empty with an empty search never renders as matching "": the updatable view says "nothing to update", other views say "no tools in this view" (regression: everything just got updated)', async () => {
    vi.mocked(api.cliSnapshot).mockResolvedValue({
      tools: [entry({ status: "up_to_date" })], // lists non-empty, view filters are not
      seq: 1,
    } as CliSnapshot)
    const store = useCliToolsStore()
    await store.init()
    const w1 = mount(CliToolsPane, {
      props: { search: "", filter: "updatable", viewForm: "card" },
    })
    await new Promise((r) => setTimeout(r, 0))
    expect(w1.text()).toContain(t("cli.updatableEmpty"))
    expect(w1.text()).not.toContain('matching ""')
    w1.unmount()
    const w2 = mount(CliToolsPane, {
      props: { search: "", filter: "agents", viewForm: "card" },
    })
    await new Promise((r) => setTimeout(r, 0))
    expect(w2.text()).toContain(t("cli.viewEmpty"))
    expect(w2.text()).not.toContain('matching ""')
    w2.unmount()
  })
})

it("uninstall two-step confirmation: expose trigger → native ask (error icon = irreversible) → confirm goes through cli_run_action", async () => {
  vi.mocked(api.cliSnapshot).mockResolvedValue({ tools: [entry()], seq: 1 } as CliSnapshot)
  const store = useCliToolsStore()
  await store.init()
  const wrapper = mount(CliToolsPane, {
    props: { search: "", filter: "all", viewForm: "card" },
    attachTo: document.body,
  })
  await new Promise((r) => setTimeout(r, 0))
  await wrapper.find("article").trigger("click")
  // First step, intent (the equivalent of the ⋯ menu item) → native ask
  // (parameter-level assertions: error icon + title + ok button); mock
  // confirmation (returns the okLabel itself; contract in tauri-mock)
  vi.mocked(ask).mockResolvedValue(true)
  wrapper.vm.confirmUninstallSelected()
  await flushPromises()
  expect(ask).toHaveBeenLastCalledWith(
    t("cli.uninstallBody", { name: "demo", pkg: "demo" }),
    expect.objectContaining({
      title: t("cli.uninstallTitle", { name: "demo" }),
      kind: "error",
      okLabel: t("cli.uninstall"),
    }),
  )
  expect(api.cliRunAction).toHaveBeenCalledWith("npm:demo:demo", "uninstall")
  wrapper.unmount()
})

it("action boundaries: ignored gets no update-button semantics, standalone binaries get no uninstall, cancelled confirmation executes nothing", async () => {
  // ignored: status isn't update_available → the action row omits "Update", but uninstall stays available
  vi.mocked(api.cliSnapshot).mockResolvedValue({
    tools: [
      entry({ status: "ignored" }),
      entry({
        status: "not_checked",
        tool: {
          key: "s:dws:dws",
          name: "dws",
          source: "standalone",
          package: undefined,
          version: undefined,
          latest: undefined,
        },
      }),
    ],
    seq: 1,
  } as CliSnapshot)
  const store = useCliToolsStore()
  await store.init()
  const wrapper = mount(CliToolsPane, {
    props: { search: "", filter: "all", viewForm: "card" },
    attachTo: document.body,
  })
  await new Promise((r) => setTimeout(r, 0))
  // First card (demo, brew+ignored): the action row has no "Update"
  // button (check-for-updates is still there; "Update" is a substring of
  // "Check for updates", so compare full button copy exactly)
  await wrapper.findAll("article")[0].trigger("click")
  let ctx = wrapper.emitted("detail-change")?.at(-1)?.[0]
  expect(ctx).toMatchObject({ canUninstall: true })
  const ignoredButtons = wrapper
    .find('[data-parity="detail-actions"]')
    .findAll("button")
    .map((b) => b.text().trim())
  expect(ignoredButtons).not.toContain(t("cli.update"))
  expect(ignoredButtons).toContain(t("cli.checkUpdates"))
  await wrapper.vm.closeDetail()
  // Second card (standalone): no package semantics → uninstall unavailable; not shown in the action row
  await wrapper.findAll("article")[1].trigger("click")
  ctx = wrapper.emitted("detail-change")?.at(-1)?.[0]
  expect(ctx).toMatchObject({ canUninstall: false })
  // Cancelled confirmation (ask false): no cli_run_action — re-select
  // first (while the detail is open the gallery is unmounted; closeDetail
  // already cleared selected, so confirm would early-return and ask would
  // never fire)
  await wrapper.vm.closeDetail()
  await new Promise((r) => setTimeout(r, 0))
  await wrapper.findAll("article")[0].trigger("click")
  vi.mocked(ask).mockResolvedValueOnce(false)
  wrapper.vm.confirmUninstallSelected()
  await flushPromises()
  expect(ask).toHaveBeenCalledTimes(1)
  expect(api.cliRunAction).not.toHaveBeenCalled()
  wrapper.unmount()
})

describe("CliToolsPane action feedback (nearby hints in the status badge slot)", () => {
  /** Mutable snapshot: simulates state advancement after engine events flow back */
  function mutableSnapshot() {
    const base = entry()
    const snap = { tools: [base], seq: 1, running_actions: {} } as CliSnapshot
    vi.mocked(api.cliSnapshot).mockImplementation(async () => structuredClone(snap) as CliSnapshot)
    return snap
  }

  it("update in flight: the status badge slot becomes a spinner (updating…), ⟳ disabled", async () => {
    const snap = mutableSnapshot()
    snap.running_actions = { "npm:demo:demo": "update" }
    const store = useCliToolsStore()
    await store.init()
    const wrapper = mount(CliToolsPane, {
      props: { search: "", filter: "all", viewForm: "card" },
    })
    await new Promise((r) => setTimeout(r, 0))
    expect(wrapper.text()).toContain(t("cli.updating"))
    const checkBtn = wrapper.find(`[title="${t("cli.checkUpdates")}"]`)
    expect((checkBtn.element as HTMLButtonElement).disabled).toBe(true)
    wrapper.unmount()
  })

  it("check: the badge slot shows checking, then returns to the result badge once landed (unrelated reference changes don't misfire; no toast)", async () => {
    const snap = mutableSnapshot()
    snap.tools[0].tool.checked_at_ms = 1_000
    snap.tools[0].tool.latest = "2.0.0"
    snap.tools[0].status = "update_available"
    const store = useCliToolsStore()
    await store.init()
    const toasts = useToastsStore()
    const wrapper = mount(CliToolsPane, {
      props: { search: "", filter: "all", viewForm: "card" },
    })
    await new Promise((r) => setTimeout(r, 0))

    // Click the card ⟳: the badge slot enters checking
    await wrapper.find(`[title="${t("cli.checkUpdates")}"]`).trigger("click")
    await flushPromises()
    expect(api.cliCheckUpdates).toHaveBeenCalledWith("npm:demo:demo")
    expect(wrapper.text()).toContain(t("cli.checking"))

    // An unrelated event flows back (checked_at/latest both unchanged, reference change only): still checking, no toast
    snap.seq = 2
    await store.refresh()
    await new Promise((r) => setTimeout(r, 0))
    expect(wrapper.text()).toContain(t("cli.checking"))
    expect(toasts.items).toHaveLength(0)

    // The result lands (checked_at refreshed + latest changed): back to the result badge, checking gone
    snap.seq = 3
    snap.tools[0].tool.checked_at_ms = 2_000
    snap.tools[0].tool.latest = "3.0.0"
    await store.refresh()
    await new Promise((r) => setTimeout(r, 0))
    expect(wrapper.text()).not.toContain(t("cli.checking"))
    expect(wrapper.text()).toContain(t("cli.statusUpdate"))
    expect(toasts.items).toHaveLength(0)
    wrapper.unmount()
  })

  it("action output card: visible while running/on failure, collapses on successful end, failures closable manually", async () => {
    mutableSnapshot()
    const store = useCliToolsStore()
    await store.init()
    const wrapper = mount(CliToolsPane, {
      props: { search: "", filter: "all", viewForm: "card" },
    })
    await new Promise((r) => setTimeout(r, 0))
    await wrapper.find("article").trigger("click")
    await flushPromises()

    // Cold-open backfill asymmetry: an archived success creates no card (the outcome is presented by the badge slot)
    vi.mocked(api.cliActionLog).mockResolvedValue({
      kind: "update",
      running: false,
      ok: true,
      text: "Upgrading demo…\nDone",
    } as CliActionLog)
    await store.backfillActionLog("npm:demo:demo")
    await new Promise((r) => setTimeout(r, 0))
    expect(wrapper.text()).not.toContain(t("cli.actionLogTitle"))

    // Live events: begin resets + chunk appends → visible while running
    const emitLog = eventListeners.find((l) => l.event === "cli-action-log")?.handler
    expect(emitLog).toBeTruthy()
    const key = "npm:demo:demo"
    emitLog?.({ payload: { key, kind: "check", text: "", running: true, ok: null } })
    await new Promise((r) => setTimeout(r, 0))
    emitLog?.({ payload: { key, kind: "check", text: "probe 1.2.3", running: true, ok: null } })
    await new Promise((r) => setTimeout(r, 0))
    expect(wrapper.text()).toContain(t("cli.actionLogTitle"))
    expect(wrapper.text()).toContain("probe 1.2.3")

    // Successful end (ok=true): the card collapses, the result goes to the badge slot
    emitLog?.({ payload: { key, kind: "check", text: "", running: false, ok: true } })
    await new Promise((r) => setTimeout(r, 0))
    expect(wrapper.text()).not.toContain(t("cli.actionLogTitle"))

    // Failed end (ok=false): the card persists + a failure mark; × closes it manually
    emitLog?.({ payload: { key, kind: "check", text: "", running: true, ok: null } })
    await new Promise((r) => setTimeout(r, 0))
    emitLog?.({ payload: { key, kind: "check", text: "boom output", running: true, ok: null } })
    await new Promise((r) => setTimeout(r, 0))
    emitLog?.({ payload: { key, kind: "check", text: "", running: false, ok: false } })
    await new Promise((r) => setTimeout(r, 0))
    expect(wrapper.text()).toContain("boom output")
    expect(wrapper.text()).toContain(t("cli.actionFailed"))
    await wrapper.find(`button[aria-label="${t("common.close")}"]`).trigger("click")
    await new Promise((r) => setTimeout(r, 0))
    expect(wrapper.text()).not.toContain(t("cli.actionLogTitle"))
    wrapper.unmount()
  })

  it("help manual (v6 right-rail collapsible card): absent by default, clicking the header fetches the full text live, click again to collapse", async () => {
    mutableSnapshot()
    const store = useCliToolsStore()
    await store.init()
    const wrapper = mount(CliToolsPane, {
      props: { search: "", filter: "all", viewForm: "card" },
    })
    await new Promise((r) => setTimeout(r, 0))
    await wrapper.find("article").trigger("click")
    await flushPromises()

    // The collapsible header is present (right rail); the body is not rendered or fetched by default
    const helpHeader = wrapper.findAll("button").find((b) => b.text().includes(t("cli.helpManual")))
    expect(helpHeader).toBeTruthy()
    expect(wrapper.text()).not.toContain("Usage: demo")
    expect(api.cliFetchHelp).not.toHaveBeenCalled()

    // Click the header open → fetch the full text live
    vi.mocked(api.cliFetchHelp).mockResolvedValue(
      "Usage: demo [options]\nCommands:\n  start    Start demo",
    )
    await helpHeader?.trigger("click")
    await flushPromises()
    expect(api.cliFetchHelp).toHaveBeenCalledWith("npm:demo:demo")
    expect(wrapper.text()).toContain(t("cli.helpManual"))
    expect(wrapper.text()).toContain("Usage: demo [options]")
    expect(wrapper.text()).toContain("start    Start demo")

    // Click again to collapse
    await wrapper
      .findAll("button")
      .find((b) => b.text().includes(t("cli.helpManual")))
      ?.trigger("click")
    await new Promise((r) => setTimeout(r, 0))
    expect(wrapper.text()).not.toContain("Usage: demo [options]")

    // Failure state: the unavailable copy is shown inside the panel, not silently
    vi.mocked(api.cliFetchHelp).mockRejectedValue(new Error("no help"))
    await wrapper
      .findAll("button")
      .find((b) => b.text().includes(t("cli.helpManual")))
      ?.trigger("click")
    await flushPromises()
    expect(wrapper.text()).toContain(t("cli.helpUnavailable"))
    wrapper.unmount()
  })

  it("fgrid structure: short facts pair in two columns, the executable spans to finish, conditionally-rendered rows take no cell", async () => {
    // Full rows: package/source/installed/License/attribution/note/recognized-via/repo (when present)…
    const wrapper = await mountWithTools([
      agentEntry({
        repo_url: undefined,
        tool: {
          description: "OpenAI coding agent CLI",
          license: "Apache-2.0",
          agent_confidence: "known",
        },
        note: "note value",
      }),
    ])
    await wrapper.find("article").trigger("click")
    const grid = wrapper.find('[data-parity="detail-fgrid"]')
    expect(grid.exists()).toBe(true)
    expect(grid.classes()).toContain("fgrid")
    const cells = grid.findAll(".fcell")
    expect(cells.length).toBeGreaterThanOrEqual(8)
    const labels = cells.map((c) => c.find("small").text())
    // First row pairs two columns: package | source (the grid pairs automatically; DOM order is column order)
    expect(labels[0]).toBe(t("cli.infoPackage"))
    expect(labels[1]).toBe(t("cli.infoSource"))
    // Cell structure: small label + fval value (the label rides above the value)
    expect(cells[0].find(".fval").exists()).toBe(true)
    expect(cells[0].find(".fval").classes()).toContain("mono")
    // Long value finishes: the last cell = executable, and .wide spans both columns
    const last = cells[cells.length - 1]
    expect(last.classes()).toContain("wide")
    expect(last.find("small").text()).toBe(t("cli.infoPath"))
    // Version is not in the info block (the header already says it, no repeat)
    expect(labels).not.toContain(t("cli.infoVersion"))
    // Entries without a License value: the row is not rendered (takes no cell)
    wrapper.unmount()

    const bare = await mountWithTools([entry({ tool: { license: undefined } })])
    await bare.find("article").trigger("click")
    expect(bare.find('[data-parity="detail-fgrid"]').text()).not.toContain(t("cli.infoLicense"))
    bare.unmount()
  })

  it("standalone-installed tool: custom commands pair in two cells + file facts pair up; the action row shows check/update", async () => {
    const wrapper = await mountWithTools([
      entry({
        status: null,
        checkable: false,
        tool: {
          key: "s:dws:dws",
          name: "dws",
          source: "standalone",
          package: undefined,
          file_size: 18_874_368,
          code_signed: false,
        },
        check_cmd: "dws self check",
        update_cmd: "dws self update",
      }),
    ])
    await wrapper.find("article").trigger("click")
    const cells = wrapper.find('[data-parity="detail-fgrid"]').findAll(".fcell")
    const labels = cells.map((c) => c.find("small").text())
    // Repo (hint)/check command/upgrade command/file size/code signing
    // are all present; the check and upgrade commands each take one cell
    // (paired in the same row)
    expect(labels).toContain(t("cli.infoCheckCmd"))
    expect(labels).toContain(t("cli.infoUpdateCmd"))
    expect(labels).toContain(t("cli.infoFileSize"))
    expect(labels).toContain(t("cli.infoCodeSigned"))
    // Action row: self-configured check/upgrade commands → both
    // check-for-updates and update are present; Finder is not in the
    // action row (it lives in the ⋯ menu in the tools domain; canReveal
    // reports the menu availability)
    const actionButtons = wrapper
      .find('[data-parity="detail-actions"]')
      .findAll("button")
      .map((b) => b.text().trim())
    expect(actionButtons).toContain(t("cli.checkUpdates"))
    expect(actionButtons).toContain(t("cli.update"))
    expect(actionButtons).not.toContain(t("cli.revealInFinder"))
    expect(wrapper.emitted("detail-change")?.at(-1)?.[0]).toMatchObject({ canReveal: true })
    wrapper.unmount()
  })

  it("update completes: the badge slot returns to up-to-date (terminal state presented nearby, no toast)", async () => {
    const snap = mutableSnapshot()
    const store = useCliToolsStore()
    await store.init()
    const toasts = useToastsStore()
    const wrapper = mount(CliToolsPane, {
      props: { search: "", filter: "all", viewForm: "card" },
    })
    await new Promise((r) => setTimeout(r, 0))

    // Context-menu "Update" → engine completes (promise resolves) → events flow back and flip the terminal badge
    await wrapper.find("article").trigger("contextmenu")
    await new Promise((r) => setTimeout(r, 0))
    const onAction = (popupNativeMenu as unknown as { lastAction: (id: string) => void }).lastAction
    snap.tools[0].tool.version = "2.0.0"
    snap.tools[0].tool.latest = "2.0.0"
    snap.tools[0].status = "up_to_date"
    snap.seq = 2
    onAction("update")
    await flushPromises()
    // The mocked cli-event has a real 300ms delay; the test manually refetches to simulate the post-event snapshot
    await store.refresh()
    await new Promise((r) => setTimeout(r, 0))
    expect(api.cliRunAction).toHaveBeenCalledWith("npm:demo:demo", "update")
    expect(wrapper.text()).toContain(t("cli.statusLatest"))
    expect(wrapper.text()).not.toContain(t("cli.updating"))
    expect(toasts.items).toHaveLength(0) // the success path presents nearby, no toast
    wrapper.unmount()
  })
})

// ---------- Agent semantics folded into the tools domain (collapsed from AgentsPane.spec) ----------

/** Build an entry recognized as an Agent (agent_confidence present = roster/manual recognition hit) */
function agentEntry(partial: EntryFixture = {}): CliEntry {
  const { tool, ...rest } = partial
  return entry({
    tool: {
      key: "npm:@openai/codex:codex",
      name: "codex",
      path: "/opt/homebrew/bin/codex",
      source: "npm",
      package: "@openai/codex",
      version: "0.50.0",
      latest: "0.50.0",
      installed_at_ms: Date.now() - 30 * 86_400_000,
      agent_confidence: "known",
      attribution: { kind: "unknown" },
      ...tool,
    },
    status: "up_to_date",
    ...rest,
  })
}

/** Standalone pinia mount helper: a fresh store each time (mounting twice
 *  in one test sharing a store would make init() early-return and leak
 *  the previous snapshot); attachTo makes event dispatch effective */
async function mountWithTools(tools: CliEntry[], filter = "all") {
  setActivePinia(createPinia())
  vi.mocked(api.cliSnapshot).mockResolvedValue({ tools, seq: 1 } as CliSnapshot)
  const store = useCliToolsStore()
  await store.init()
  const wrapper = mount(CliToolsPane, {
    props: { search: "", filter, viewForm: "card" },
    attachTo: document.body,
  })
  await new Promise((r) => setTimeout(r, 0))
  return wrapper
}

describe("detail reverse index (exclusive to details of tools recognized as Agents)", () => {
  it("tools attributed to that Agent form rows (word-boundary matching); clicking a row lands on the tool detail in the same pane", async () => {
    const wrapper = await mountWithTools([
      agentEntry(), // codex: the detail subject
      entry(), // demo: attribution "Claude Code", no word relation to codex
      entry({
        status: "up_to_date",
        tool: {
          key: "npm:chalk:chalk",
          name: "chalk",
          package: "chalk",
          // Word-boundary-aware prefix matching: a leading brand word hits.
          // The old mutual-containment form "OpenAI Codex" no longer hits
          // (see the negative assertions below)
          attribution: { kind: "agent", agent: "Codex CLI" },
        },
      }),
      entry({
        tool: {
          key: "brew:gh:gh",
          name: "gh",
          attribution: { kind: "agent", agent: "Codex" }, // whole-word hit
        },
      }),
      entry({
        tool: {
          key: "npm:other:other",
          name: "other",
          attribution: { kind: "agent", agent: "Claude Code" }, // a different Agent
        },
      }),
      entry({
        tool: {
          key: "npm:brandless:brandless",
          name: "brandless",
          // A reported name not starting with the brand word isn't claimed (same shape as "code" ⊄ "Claude Code")
          attribution: { kind: "agent", agent: "OpenAI Codex" },
        },
      }),
      entry({
        tool: {
          key: "npm:mine:mine",
          name: "mine",
          attribution: { kind: "manual" }, // not an agent-reported attribution; stays out of the list
        },
      }),
    ])
    await wrapper.find("article").trigger("click") // codex detail
    expect(wrapper.text()).toContain(t("cli.installedByAgent"))

    // Reverse-index rows: gh + chalk (Codex / Codex CLI hits), nothing else
    const section = wrapper.findAll("h3").find((h) => h.text() === t("cli.installedByAgent"))
    expect(section).toBeTruthy()
    const list = section?.element.parentElement
    expect(list?.textContent).toContain("chalk")
    expect(list?.textContent).toContain("gh")
    expect(list?.textContent).not.toContain("other")
    expect(list?.textContent).not.toContain("brandless")
    expect(list?.textContent).not.toContain("mine")

    // Row click → straight to that tool's detail in the same pane (no cross-domain hop: detail-change follows the target)
    await wrapper.find('button[title="chalk"]').trigger("click")
    await new Promise((r) => setTimeout(r, 0))
    const ctx = wrapper.emitted("detail-change")?.at(-1)?.[0] as { name: string }
    expect(ctx.name).toBe("chalk")
    wrapper.unmount()
  })

  it("regular tool details don't render the reverse-index block", async () => {
    const wrapper = await mountWithTools([entry()])
    await wrapper.find("article").trigger("click")
    expect(wrapper.text()).not.toContain(t("cli.installedByAgent"))
    wrapper.unmount()
  })

  it('reverse-index empty state: an honest "no install records yet", no guidance copy', async () => {
    const wrapper = await mountWithTools([
      agentEntry(),
      entry({ tool: { attribution: { kind: "agent", agent: "Claude Code" } } }),
    ])
    await wrapper.find("article").trigger("click")
    expect(wrapper.text()).toContain(t("cli.installedByEmpty"))
    wrapper.unmount()
  })
})

describe("attribution links (same-domain jump to the attributed Agent's detail)", () => {
  it("attributed to an Agent in the recognition roster: the card's attribution row is clickable and opens that Agent's detail", async () => {
    const wrapper = await mountWithTools([
      agentEntry(), // codex: on the roster
      entry({
        tool: {
          key: "brew:gh:gh",
          name: "gh",
          attribution: { kind: "agent", agent: "Codex" }, // on the roster → link
        },
      }),
    ])
    const ghCard = wrapper.findAll("article").find((a) => a.text().includes("gh"))
    const link = ghCard
      ?.findAll("button")
      .find((b) => b.text() === t("cli.attribAgent", { agent: "Codex" }))
    expect(link).toBeTruthy()
    await link?.trigger("click") // .stop: doesn't trigger the card's own detail-open
    await new Promise((r) => setTimeout(r, 0))
    const ctx = wrapper.emitted("detail-change")?.at(-1)?.[0] as { name: string }
    expect(ctx.name).toBe("codex")
    wrapper.unmount()
  })

  it("attributed Agent not in the recognition roster: plain text, no link (a link that leads nowhere is a dead link)", async () => {
    const wrapper = await mountWithTools([entry()]) // demo: attribution "Claude Code" has no roster entry
    const card = wrapper.find("article")
    const btn = Array.from(card.element.querySelectorAll("button")).find(
      (b) => b.textContent?.trim() === t("cli.attribAgent", { agent: "Claude Code" }),
    )
    expect(btn).toBeUndefined()
    wrapper.unmount()
  })

  it("the detail info-table attribution row keeps the fix-sheet entry; the ↗ link jumps to that Agent's detail", async () => {
    const wrapper = await mountWithTools([
      agentEntry(),
      entry({
        tool: {
          key: "brew:gh:gh",
          name: "gh",
          attribution: { kind: "agent", agent: "Codex", at_ms: Date.now() - 86_400_000 },
        },
      }),
    ])
    await wrapper
      .findAll("article")
      .find((a) => a.text().includes("gh"))
      ?.trigger("click")
    await new Promise((r) => setTimeout(r, 0))
    // The fix-sheet entry is still present
    expect(
      wrapper.findAll("button").find((b) => b.attributes("title") === t("cli.attribEditHint")),
    ).toBeTruthy()
    // ↗ same-domain jump
    const jump = wrapper
      .findAll("a")
      .find((a) => a.attributes("title") === t("cli.attribViewAgent"))
    expect(jump).toBeTruthy()
    await jump?.trigger("click")
    await new Promise((r) => setTimeout(r, 0))
    const ctx = wrapper.emitted("detail-change")?.at(-1)?.[0] as { name: string }
    expect(ctx.name).toBe("codex")
    wrapper.unmount()
  })
})

describe("sidebar and roster landing entries (openAgentDetail / openToolDetail)", () => {
  it("openAgentDetail: opens the recognized Agent's detail by name; names absent from the roster silently do nothing", async () => {
    const wrapper = await mountWithTools([agentEntry(), entry()])
    const vm = wrapper.vm as unknown as { openAgentDetail: (name: string) => Promise<void> }
    await vm.openAgentDetail("codex")
    await new Promise((r) => setTimeout(r, 0))
    const ctx = wrapper.emitted("detail-change")?.at(-1)?.[0] as { name: string }
    expect(ctx.name).toBe("codex")
    // A name not in the roster: no state changes
    const count = wrapper.emitted("detail-change")?.length ?? 0
    await vm.openAgentDetail("nonexistent-name")
    await new Promise((r) => setTimeout(r, 0))
    expect(wrapper.emitted("detail-change")?.length).toBe(count)
    wrapper.unmount()
  })

  it("openToolDetail: in detail state, goes straight to the target detail (detail→detail); the same key is an idempotent no-op", async () => {
    const wrapper = await mountWithTools([agentEntry(), entry()])
    await wrapper.find("article").trigger("click") // open the codex detail
    expect(wrapper.text()).toContain(t("cli.infoSource"))
    const vm = wrapper.vm as unknown as { openToolDetail: (key: string) => Promise<void> }
    await vm.openToolDetail("npm:demo:demo")
    await new Promise((r) => setTimeout(r, 0))
    const ctx = wrapper.emitted("detail-change")?.at(-1)?.[0] as { name: string }
    expect(ctx.name).toBe("demo")
    // Going straight to the same key is an idempotent no-op
    await vm.openToolDetail("npm:demo:demo")
    const ctx2 = wrapper.emitted("detail-change")?.at(-1)?.[0] as { name: string }
    expect(ctx2.name).toBe("demo")
    wrapper.unmount()
  })
})

describe("tool detail enhanced rows (registry metadata and file facts)", () => {
  async function openDetailWith(tool: Partial<CliTool>) {
    const wrapper = await mountWithTools([agentEntry({ tool })])
    await wrapper.find("article").trigger("click")
    return wrapper
  }

  it("description/License/file size/code signing: rendered when present, absent values take no row", async () => {
    const full = await openDetailWith({
      description: "OpenAI coding agent CLI",
      license: "Apache-2.0",
      file_size: 18_874_368,
      code_signed: true,
    })
    expect(full.text()).toContain("OpenAI coding agent CLI")
    expect(full.text()).toContain(t("cli.infoLicense"))
    expect(full.text()).toContain("Apache-2.0")
    expect(full.text()).toContain(t("cli.infoFileSize"))
    expect(full.text()).toContain("18 MB")
    expect(full.text()).toContain(t("cli.infoCodeSigned"))
    expect(full.text()).toContain(t("cli.codeSigned"))
    full.unmount()

    // Empty values: none render (no "unknown" placeholder rows)
    const bare = await openDetailWith({})
    expect(bare.text()).not.toContain(t("cli.infoLicense"))
    expect(bare.text()).not.toContain(t("cli.infoFileSize"))
    expect(bare.text()).not.toContain(t("cli.infoCodeSigned"))
    bare.unmount()
  })

  it("code-signing dual state: unsigned = warning dot + text (None doesn't render)", async () => {
    const unsigned = await openDetailWith({ code_signed: false, file_size: 1024 })
    expect(unsigned.text()).toContain(t("cli.codeUnsigned"))
    expect(unsigned.text()).not.toContain(t("cli.codeSigned"))
    // v6 fgrid: the coloring sits on the .fval value container (dot + text in the same cell)
    const cell = unsigned
      .findAll(".fcell")
      .find((c) => c.find("small").text() === t("cli.infoCodeSigned"))
    expect(cell?.find(".fval").classes()).toContain("text-status-warning-deep")
    unsigned.unmount()

    // code_signed undetermined (undefined): the row doesn't render; the size shows as usual
    const unknownSign = await openDetailWith({ file_size: 2048 })
    expect(unknownSign.text()).not.toContain(t("cli.infoCodeSigned"))
    expect(unknownSign.text()).toContain("2 KB")
    unknownSign.unmount()
  })

  it("file size formatting: KB/MB/GB progression", async () => {
    const w = await openDetailWith({ file_size: 512 * 1024 * 1024 })
    expect(w.text()).toContain("512 MB")
    w.unmount()
    const w2 = await openDetailWith({ file_size: 3_221_225_472 })
    expect(w2.text()).toContain("3 GB")
    w2.unmount()
  })
})

describe("manual fallback for Agent recognition (context menu → cli_set_user kind)", () => {
  it("unmarked offers both directions; marked offers only restore-auto-detection", async () => {
    const wrapper = await mountWithTools([agentEntry()])
    await wrapper.find("article").trigger("contextmenu")
    await new Promise((r) => setTimeout(r, 0))
    const entries = (
      popupNativeMenu as unknown as {
        lastEntries: Array<{ type: string; id?: string }>
      }
    ).lastEntries
    const ids = entries.filter((e) => e.type === "item").map((e) => e.id)
    expect(ids).toContain("markAgent")
    expect(ids).toContain("markTool")
    expect(ids).not.toContain("clearKind")

    const onAction = (popupNativeMenu as unknown as { lastAction: (id: string) => void }).lastAction
    onAction("markAgent")
    await new Promise((r) => setTimeout(r, 0))
    expect(api.cliSetUser).toHaveBeenCalledWith("npm:@openai/codex:codex", { kind: "agent" })
    wrapper.unmount()
  })

  it("manually marked (kind present) → the menu shows only restore-auto-detection; clicking goes through clear_kind", async () => {
    const wrapper = await mountWithTools([agentEntry({ kind: "tool" })])
    await wrapper.find("article").trigger("contextmenu")
    await new Promise((r) => setTimeout(r, 0))
    const entries = (
      popupNativeMenu as unknown as {
        lastEntries: Array<{ type: string; id?: string }>
      }
    ).lastEntries
    const ids = entries.filter((e) => e.type === "item").map((e) => e.id)
    expect(ids).not.toContain("markAgent")
    expect(ids).toContain("clearKind")

    const onAction = (popupNativeMenu as unknown as { lastAction: (id: string) => void }).lastAction
    onAction("clearKind")
    await new Promise((r) => setTimeout(r, 0))
    expect(api.cliSetUser).toHaveBeenCalledWith("npm:@openai/codex:codex", { clear_kind: true })
    wrapper.unmount()
  })
})

describe("Finder frequency swap (the tools domain keeps it in the ⋯ menu)", () => {
  it("no Finder in the action row; the exposed revealSelected serves the TitleBar ⋯ menu (revealInFinder carries the binary path)", async () => {
    const wrapper = await mountWithTools([entry()])
    await wrapper.find("article").trigger("click")
    // The action row no longer has Finder (the swap: the projects domain gets the action row, the tools domain the menu)
    const actionButtons = wrapper
      .find('[data-parity="detail-actions"]')
      .findAll("button")
      .map((b) => b.text().trim())
    expect(actionButtons).not.toContain(t("cli.revealInFinder"))
    // ⋯ menu path: App calls the exposed method via onCliDetailAction("reveal")
    const vm = wrapper.vm as unknown as { revealSelected: () => void }
    vm.revealSelected()
    await flushPromises()
    expect(revealInFinder).toHaveBeenCalledWith("/opt/homebrew/bin/demo")
    wrapper.unmount()
  })
})

describe("Agent marking in the detail-state ⋯ menu", () => {
  function wrapperCtx(wrapper: ReturnType<typeof mount>) {
    return wrapper.emitted("detail-change")?.at(-1)?.[0] as { agentState: string }
  }

  it("detail-change carries the three agentState values: none / auto / manual (the TitleBar ⋯ menu keys off it)", async () => {
    // auto: roster recognition, no manual mark
    const auto = await mountWithTools([agentEntry()])
    await auto.find("article").trigger("click")
    await new Promise((r) => setTimeout(r, 0))
    expect(wrapperCtx(auto).agentState).toBe("auto")
    auto.unmount()

    // none: no recognition, no mark
    const none = await mountWithTools([entry({ tool: { agent_confidence: undefined } })])
    await none.find("article").trigger("click")
    await new Promise((r) => setTimeout(r, 0))
    expect(wrapperCtx(none).agentState).toBe("none")
    none.unmount()

    // manual: a manual mark is present (any kind value means manual, regardless of direction)
    const manual = await mountWithTools([agentEntry({ kind: "agent" })])
    await manual.find("article").trigger("click")
    await new Promise((r) => setTimeout(r, 0))
    expect(wrapperCtx(manual).agentState).toBe("manual")
    manual.unmount()
  })

  it("exposed detail marking methods share the same write entry (kind / clear_kind)", async () => {
    const wrapper = await mountWithTools([agentEntry()])
    await wrapper.find("article").trigger("click")
    const vm = wrapper.vm as unknown as {
      markAgentSelected: () => void
      markToolSelected: () => void
      clearKindSelected: () => void
    }
    vm.markAgentSelected()
    await new Promise((r) => setTimeout(r, 0))
    expect(api.cliSetUser).toHaveBeenCalledWith("npm:@openai/codex:codex", { kind: "agent" })
    vm.markToolSelected()
    await new Promise((r) => setTimeout(r, 0))
    expect(api.cliSetUser).toHaveBeenCalledWith("npm:@openai/codex:codex", { kind: "tool" })
    vm.clearKindSelected()
    await new Promise((r) => setTimeout(r, 0))
    expect(api.cliSetUser).toHaveBeenCalledWith("npm:@openai/codex:codex", { clear_kind: true })
    wrapper.unmount()
  })
})

describe("recognized-via info row", () => {
  it("agent_confidence renders the matching copy when present; None doesn't render (leave the unknown its dignity)", async () => {
    // Recognition has only two states left — manual (manual mark) / known
    // (built-in roster); dependency sniffing is gone and the engine no
    // longer emits sniffed
    for (const [confidence, label] of [
      ["manual", t("cli.agentConfManual")],
      ["known", t("cli.agentConfKnown")],
    ] as const) {
      const wrapper = await mountWithTools([agentEntry({ tool: { agent_confidence: confidence } })])
      await wrapper.find("article").trigger("click")
      expect(wrapper.text()).toContain(t("cli.infoAgentConfidence"))
      expect(wrapper.text()).toContain(label)
      wrapper.unmount()
    }

    // None: doesn't render (leave the unknown its dignity)
    const bare = await mountWithTools([entry({ tool: { agent_confidence: undefined } })])
    await bare.find("article").trigger("click")
    expect(bare.text()).not.toContain(t("cli.infoAgentConfidence"))
    bare.unmount()
  })
})

describe("Agent metadata (login state and MCP mounts)", () => {
  it("login state three values: true = green dot signed in, false = gray dot signed out, undefined doesn't render", async () => {
    // true: green dot + signed in (dot + text, same language as the code-signing row)
    const signedIn = await mountWithTools([agentEntry({ tool: { login_state: true } })])
    await signedIn.find("article").trigger("click")
    expect(signedIn.text()).toContain(t("cli.infoLoginState"))
    expect(signedIn.text()).toContain(t("cli.loggedIn"))
    const cellTrue = signedIn
      .findAll(".fcell")
      .find((c) => c.find("small").text() === t("cli.infoLoginState"))
    expect(cellTrue?.find(".fval").classes()).toContain("text-status-running-deep")
    signedIn.unmount()

    // false: gray dot + signed out
    const signedOut = await mountWithTools([agentEntry({ tool: { login_state: false } })])
    await signedOut.find("article").trigger("click")
    expect(signedOut.text()).toContain(t("cli.loggedOut"))
    const cellFalse = signedOut
      .findAll(".fcell")
      .find((c) => c.find("small").text() === t("cli.infoLoginState"))
    expect(cellFalse?.find(".fval").classes()).toContain("text-ink-muted")
    signedOut.unmount()

    // undefined (not adapted / config file missing): the row doesn't render (leave the unknown its dignity)
    const unknown = await mountWithTools([agentEntry({ tool: { login_state: undefined } })])
    await unknown.find("article").trigger("click")
    expect(unknown.text()).not.toContain(t("cli.infoLoginState"))
    unknown.unmount()
  })

  it("MCP mounts three values: a list renders (noterm row gets a badge) / an empty list gets an honest empty state / undefined doesn't render", async () => {
    const mounted = await mountWithTools([agentEntry({ tool: { mcp_servers: ["exa", "noterm"] } })])
    await mounted.find("article").trigger("click")
    const section = mounted.findAll("h3").find((h) => h.text() === t("cli.mcpMounts"))
    expect(section).toBeTruthy()
    const container = section?.element.nextElementSibling as HTMLElement | undefined
    const rows = Array.from(container?.children ?? [])
    expect(rows).toHaveLength(2)
    // The noterm badge lands only on the noterm row (bootstrap channel: a list containing noterm = wired in)
    const notermRow = rows.find((r) => r.textContent?.includes("noterm"))
    expect(notermRow?.textContent).toContain(t("cli.mcpNoterm"))
    const exaRow = rows.find((r) => r.textContent?.includes("exa"))
    expect(exaRow?.textContent).not.toContain(t("cli.mcpNoterm"))
    // Row-leading icons actually render (a template-referenced but unimported component silently renders empty — known pitfall in AGENTS.md)
    expect(rows.every((r) => r.querySelector("svg") !== null)).toBe(true)
    mounted.unmount()

    // Some([]): the block renders + an honest empty state (config was read, nothing mounted)
    const empty = await mountWithTools([agentEntry({ tool: { mcp_servers: [] } })])
    await empty.find("article").trigger("click")
    expect(empty.text()).toContain(t("cli.mcpMounts"))
    expect(empty.text()).toContain(t("cli.mcpEmpty"))
    empty.unmount()

    // undefined (not adapted / no config file): the block doesn't render
    const none = await mountWithTools([agentEntry({ tool: { mcp_servers: undefined } })])
    await none.find("article").trigger("click")
    expect(none.text()).not.toContain(t("cli.mcpMounts"))
    none.unmount()
  })

  it("non-Agent tools don't render the login-state row or the MCP block (even when the fields have values)", async () => {
    const plain = await mountWithTools([
      entry({
        tool: {
          key: "brew:gh:gh",
          name: "gh",
          agent_confidence: undefined,
          login_state: true,
          mcp_servers: ["noterm"],
        },
      }),
    ])
    await plain.find("article").trigger("click")
    expect(plain.text()).not.toContain(t("cli.infoLoginState"))
    expect(plain.text()).not.toContain(t("cli.mcpMounts"))
    plain.unmount()
  })
})

describe("Agents filter item in the sidebar tools domain", () => {
  function mountSidebar(props: Record<string, unknown>) {
    return mount(ProjectSidebar, {
      props: {
        activeDomain: "tools",
        totalCount: 0,
        runningCount: 0,
        tags: [],
        stacks: [],
        filter: { group: "all", value: "all" },
        ...props,
      },
      attachTo: document.body,
    })
  }

  it("Agents filter item: count renders; active state follows toolsFilter; clicking emits selectTools (click again to toggle off)", async () => {
    const wrapper = mountSidebar({ toolsAgentsCount: 3, toolsFilter: "all" })
    await new Promise((r) => setTimeout(r, 0))
    expect(wrapper.find('[data-nav-key="tool:agents"] .nav-count').text()).toBe("3")
    expect(wrapper.text()).toContain(t("cli.navAgents"))
    // Inactive state
    expect(wrapper.find('[data-nav-key="tool:agents"]').classes()).not.toContain("is-active")
    // Clicking while inactive → selectTools("agents") (same form as "Updatable")
    await wrapper.find('[data-nav-key="tool:agents"]').trigger("click")
    expect(wrapper.emitted("selectTools")?.at(-1)?.[0]).toBe("agents")
    // Simulate App applying the filter flowing back: the active state appears; click again to toggle off back to "all" (standard filter-item interaction)
    await wrapper.setProps({ toolsFilter: "agents" })
    expect(wrapper.find('[data-nav-key="tool:agents"]').classes()).toContain("is-active")
    await wrapper.find('[data-nav-key="tool:agents"]').trigger("click")
    expect(wrapper.emitted("selectTools")?.at(-1)?.[0]).toBe("all")
    wrapper.unmount()
  })

  it("Agents replaced the AI-installed slot: old keys and old entries are absent; the keyboard-navigation key order includes tool:agents", async () => {
    const wrapper = mountSidebar({ toolsAgentsCount: 0 })
    await new Promise((r) => setTimeout(r, 0))
    expect(wrapper.text()).not.toContain("AI-installed")
    expect(wrapper.find('[data-nav-key="tool:ai"]').exists()).toBe(false)
    expect(wrapper.find('[data-nav-key^="agent:"]').exists()).toBe(false)
    // The key order includes the Agents filter item (cursor chain unbroken)
    expect(wrapper.find('[data-nav-key="tool:agents"]').exists()).toBe(true)
    wrapper.unmount()
  })
})

describe("sidebar highlight uniqueness (cursor and selected item never both highlighted; regression for a real-machine incident)", () => {
  function mountSidebar(props: Record<string, unknown>) {
    return mount(ProjectSidebar, {
      props: {
        activeDomain: "tools",
        totalCount: 0,
        runningCount: 0,
        tags: [],
        stacks: [],
        filter: { group: "all", value: "all" },
        ...props,
      },
      attachTo: document.body,
    })
  }

  /** Nav keys of the highlighted entries (is-active ∪ is-cursor) at any moment */
  function highlightedKeys(wrapper: ReturnType<typeof mount>): string[] {
    return wrapper
      .findAll(".nav-item")
      .filter((n) => n.classes().includes("is-active") || n.classes().includes("is-cursor"))
      .map((n) => n.attributes("data-nav-key") ?? "")
  }

  it("after toggle-off the cursor lands on the selection result: no leftover second highlight", async () => {
    const wrapper = mountSidebar({ toolsAgentsCount: 3, toolsFilter: "agents" })
    await new Promise((r) => setTimeout(r, 0))
    // Clicking the already-selected Agents = toggle off → selection returns to "All tools"
    await wrapper.find('[data-nav-key="tool:agents"]').trigger("click")
    expect(wrapper.emitted("selectTools")?.at(-1)?.[0]).toBe("all")
    // After App flows toolsFilter="all" back: exactly one highlight, on the selected item
    await wrapper.setProps({ toolsFilter: "all" })
    expect(highlightedKeys(wrapper)).toEqual(["tool:all"])
    wrapper.unmount()
  })

  it("restorative focus landing on a non-selected item (focusin on Agents after toggle-off) doesn't drag the cursor away", async () => {
    const wrapper = mountSidebar({ toolsAgentsCount: 3, toolsFilter: "all" })
    await new Promise((r) => setTimeout(r, 0))
    // Simulate window reactivation: restoreRegionFocus returns focus to the last-clicked Agents button
    const agents = wrapper.find('[data-nav-key="tool:agents"]').element as HTMLElement
    agents.focus()
    await wrapper.find('[data-nav-key="tool:agents"]').trigger("focusin")
    // Agents isn't the selected item → the cursor falls back to the selection; still exactly one highlight
    expect(highlightedKeys(wrapper)).toEqual(["tool:all"])
    wrapper.unmount()
  })

  it("keyboard navigation keeps the chain: after toggle-off, arrows keep roaming from the selected item and apply immediately", async () => {
    const wrapper = mountSidebar({ toolsAgentsCount: 3, toolsFilter: "agents" })
    await new Promise((r) => setTimeout(r, 0))
    await wrapper.find('[data-nav-key="tool:agents"]').trigger("click")
    await wrapper.setProps({ toolsFilter: "all" })
    // Arrow key: the cursor moves down one from "All tools" and applies the filter immediately (Finder convention)
    await wrapper.find("nav").trigger("keydown", { key: "ArrowDown" })
    expect(wrapper.emitted("selectTools")?.at(-1)?.[0]).toBe("updatable")
    await wrapper.setProps({ toolsFilter: "updatable" })
    expect(highlightedKeys(wrapper)).toEqual(["tool:updatable"])
    wrapper.unmount()
  })
})

describe("used by projects (Tools×Projects dependency index)", () => {
  /** Open the detail of the tool with the given name (card form) */
  async function openTool(wrapper: Awaited<ReturnType<typeof mount>>, name: string) {
    const card = wrapper.findAll("article").find((a) => a.text().includes(name))
    if (!card) throw new Error(`tool card not found: ${name}`)
    await card.trigger("click")
  }

  it("values render project rows (icon + project name); clicking emits open-project with the stable id + display name", async () => {
    vi.mocked(api.cliSnapshot).mockResolvedValue({
      tools: [
        entry({
          tool: {
            key: "npm:esbuild:esbuild",
            name: "esbuild",
            used_by: [
              { id: "p1", name: "Frontend Project" },
              { id: "p2", name: "Scaffold" },
            ],
          },
        }),
      ],
      seq: 1,
    } as CliSnapshot)
    const store = useCliToolsStore()
    await store.init()
    const wrapper = mount(CliToolsPane, {
      props: { search: "", filter: "all", viewForm: "card" },
      attachTo: document.body,
    })
    await new Promise((r) => setTimeout(r, 0))
    await openTool(wrapper, "esbuild")
    expect(wrapper.text()).toContain(t("cli.usedByTitle"))
    const row = wrapper.find(`button[title="${t("cli.usedByJump", { name: "Frontend Project" })}"]`)
    expect(row.exists()).toBe(true)
    expect(row.text()).toContain("Frontend Project")
    await row.trigger("click")
    expect(wrapper.emitted("open-project")?.at(-1)).toEqual([
      { id: "p1", name: "Frontend Project" },
    ])
    wrapper.unmount()
  })

  it("None and empty arrays both skip the block (no projects using it = nothing to say; no empty state, no guidance copy)", async () => {
    vi.mocked(api.cliSnapshot).mockResolvedValue({
      tools: [
        entry({
          status: "not_checked",
          tool: { key: "n:none:none", name: "none", used_by: undefined },
        }),
        entry({
          status: "not_checked",
          tool: { key: "e:empty:empty", name: "empty", used_by: [] },
        }),
      ],
      seq: 1,
    } as CliSnapshot)
    const store = useCliToolsStore()
    await store.init()
    for (const name of ["none", "empty"]) {
      const wrapper = mount(CliToolsPane, {
        props: { search: name, filter: "all", viewForm: "card" },
        attachTo: document.body,
      })
      await new Promise((r) => setTimeout(r, 0))
      await openTool(wrapper, name)
      expect(wrapper.text()).not.toContain(t("cli.usedByTitle"))
      wrapper.unmount()
    }
  })
})

describe("standalone tool removal (Trash semantics)", () => {
  function standaloneEntry(partial: EntryFixture = {}): CliEntry {
    return entry({
      status: null,
      checkable: false,
      tool: {
        key: "bin:dw2:/Users/x/.local/bin",
        name: "dw2",
        source: "standalone",
        package: undefined,
        path: "/Users/x/.local/bin/dw2",
        ...partial.tool,
      },
      ...partial,
    })
  }

  it("detail-change carries canRemove: standalone without package semantics is removable; brew / no path / with a package name are not", async () => {
    // Standalone tool → removable (the ⋯ menu shows "Remove Tool…" based on this)
    const w = await mountWithTools([standaloneEntry()])
    await w.find("article").trigger("click")
    const ctx = w.emitted("detail-change")?.at(-1)?.[0]
    expect(ctx).toMatchObject({ canRemove: true, canUninstall: false })
    w.unmount()

    // brew: owned by a package manager → not removable (goes through uninstall)
    const brew = await mountWithTools([entry()])
    await brew.find("article").trigger("click")
    expect(brew.emitted("detail-change")?.at(-1)?.[0]).toMatchObject({
      canRemove: false,
      canUninstall: true,
    })
    brew.unmount()

    // No path (pending stub form) / with a package name (package semantics) → neither is removable
    const noPath = await mountWithTools([standaloneEntry({ tool: { path: "" } })])
    await noPath.find("article").trigger("click")
    expect(noPath.emitted("detail-change")?.at(-1)?.[0]).toMatchObject({ canRemove: false })
    noPath.unmount()
    const withPkg = await mountWithTools([standaloneEntry({ tool: { package: "dw2" } })])
    await withPkg.find("article").trigger("click")
    expect(withPkg.emitted("detail-change")?.at(-1)?.[0]).toMatchObject({ canRemove: false })
    withPkg.unmount()
  })

  it("two-step confirmation: expose trigger → native ask (warning icon = recoverable) → confirm goes through cli_run_action(remove)", async () => {
    const wrapper = await mountWithTools([standaloneEntry()])
    await wrapper.find("article").trigger("click")
    vi.mocked(ask).mockResolvedValueOnce(true)
    wrapper.vm.confirmRemoveSelected()
    await flushPromises()
    await Promise.resolve()
    // The icon distinguishes the scenario: recoverable via Trash = warning (uninstall is error)
    expect(ask).toHaveBeenLastCalledWith(
      t("cli.removeBody"),
      expect.objectContaining({
        title: t("cli.removeTitle", { name: "dw2" }),
        kind: "warning",
        okLabel: t("cli.removeConfirm"),
      }),
    )
    expect(api.cliRunAction).toHaveBeenCalledWith("bin:dw2:/Users/x/.local/bin", "remove")
    wrapper.unmount()
  })

  it("ineligible shows no confirmation; cancelled confirmation executes nothing", async () => {
    const wrapper = await mountWithTools([entry()]) // brew + package
    await wrapper.find("article").trigger("click")
    vi.mocked(ask).mockClear()
    wrapper.vm.confirmRemoveSelected()
    await flushPromises()
    expect(ask).not.toHaveBeenCalled()
    expect(api.cliRunAction).not.toHaveBeenCalled()
    wrapper.unmount()

    // Standalone tool: the cancel path runs no command
    const w2 = await mountWithTools([standaloneEntry()])
    await w2.find("article").trigger("click")
    vi.mocked(ask).mockResolvedValueOnce(false)
    w2.vm.confirmRemoveSelected()
    await flushPromises()
    expect(api.cliRunAction).not.toHaveBeenCalled()
    w2.unmount()
  })
})

describe("update-source verification loop (verify on bind)", () => {
  /** Standalone entry base (the repo-binding state is overwritten per case; no source to check is the norm before binding) */
  function repoEntry(partial: EntryFixture = {}): CliEntry {
    return entry({
      status: null,
      checkable: false,
      tool: {
        key: "bin:tman:/Users/x/.local/bin",
        name: "tman",
        source: "standalone",
        package: undefined,
        version: "0.3.0",
        ...partial.tool,
      },
      ...partial,
    })
  }

  it("saving a repo binding auto-triggers a single-tool check (carrying the identity key)", async () => {
    const wrapper = await mountWithTools([repoEntry()])
    await wrapper.find("article").trigger("click")
    // No repo → the repo field shows the add entry (click-to-edit)
    const hint = wrapper.findAll("button").find((b) => b.text() === t("cli.repoHint"))
    expect(hint).toBeTruthy()
    await hint?.trigger("click")
    const input = wrapper.find(`input[placeholder="${t("cli.repoHint")}"]`)
    await input.setValue("github.com/any/tman")
    await input.trigger("keydown.enter")
    await flushPromises()
    expect(api.cliSetUser).toHaveBeenCalledWith("bin:tman:/Users/x/.local/bin", {
      repo_url: "github.com/any/tman",
    })
    // Verify on bind: one automatic single-tool check (the force semantics live in the shell; only the call shape is visible here)
    expect(api.cliCheckUpdates).toHaveBeenCalledWith("bin:tman:/Users/x/.local/bin")
    wrapper.unmount()
  })

  it("malformed repo shape: intercepted with a toast; nothing written, nothing checked", async () => {
    vi.mocked(api.cliSnapshot).mockResolvedValue({ tools: [repoEntry()], seq: 1 } as CliSnapshot)
    const store = useCliToolsStore()
    await store.init()
    const wrapper = mount(CliToolsPane, {
      props: { search: "", filter: "all", viewForm: "card" },
      attachTo: document.body,
    })
    await new Promise((r) => setTimeout(r, 0))
    await wrapper.find("article").trigger("click")
    await wrapper
      .findAll("button")
      .find((b) => b.text() === t("cli.repoHint"))
      ?.trigger("click")
    const input = wrapper.find(`input[placeholder="${t("cli.repoHint")}"]`)
    await input.setValue("not a repo")
    await input.trigger("keydown.enter")
    await flushPromises()
    expect(api.cliSetUser).not.toHaveBeenCalled()
    expect(api.cliCheckUpdates).not.toHaveBeenCalled()
    wrapper.unmount()
  })

  it("secondary-copy conditional rendering: present when bound and not checked; absent when found (up to date / update available) or unbound", async () => {
    const bound = await mountWithTools([
      repoEntry({ status: "not_checked", checkable: true, repo_url: "github.com/any/tman" }),
    ])
    await bound.find("article").trigger("click")
    expect(bound.text()).toContain(t("cli.repoNoResult"))
    bound.unmount()

    // Found (up to date) → the binding works; the secondary copy exits
    const landed = await mountWithTools([
      repoEntry({
        status: "up_to_date",
        checkable: true,
        repo_url: "github.com/any/tman",
        tool: { latest: "0.3.0" },
      }),
    ])
    await landed.find("article").trigger("click")
    expect(landed.text()).not.toContain(t("cli.repoNoResult"))
    landed.unmount()

    // Unbound (standalone tool with no repo value) → the secondary copy is absent
    const unbound = await mountWithTools([repoEntry()])
    await unbound.find("article").trigger("click")
    expect(unbound.text()).not.toContain(t("cli.repoNoResult"))
    unbound.unmount()
  })

  it("a check happens to be running when binding: the verification queues and re-dispatches after the current check lands", async () => {
    // The single-tool check is a global single slot (checkingKey): saving
    // B's repo binding while A's manual check is running — the
    // verification must queue and re-dispatch after A lands, never get
    // swallowed by the running check (swallowing it is the silent hole of
    // "binding saved but never verified")
    const a = entry() // npm:demo:demo, checkable → a manual check can start
    const b = repoEntry() // standalone with no source → the repo row is bindable
    const snap = { tools: [a, b], seq: 1, running_actions: {} } as CliSnapshot
    vi.mocked(api.cliSnapshot).mockImplementation(async () => structuredClone(snap) as CliSnapshot)
    const store = useCliToolsStore()
    await store.init()
    const wrapper = mount(CliToolsPane, {
      props: { search: "", filter: "all", viewForm: "card" },
      attachTo: document.body,
    })
    await new Promise((r) => setTimeout(r, 0))

    // A's manual check (card ⟳): running, not landing
    await wrapper.find(`[title="${t("cli.checkUpdates")}"]`).trigger("click")
    await flushPromises()
    expect(api.cliCheckUpdates).toHaveBeenCalledTimes(1)
    expect(api.cliCheckUpdates).toHaveBeenLastCalledWith("npm:demo:demo")

    // Save B's repo binding while the check hasn't landed: the binding persists, the verification queues (not yet re-dispatched)
    const bCard = wrapper.findAll("article")[1]
    await bCard.trigger("click")
    await wrapper
      .findAll("button")
      .find((btn) => btn.text() === t("cli.repoHint"))
      ?.trigger("click")
    const input = wrapper.find(`input[placeholder="${t("cli.repoHint")}"]`)
    await input.setValue("github.com/any/tman")
    await input.trigger("keydown.enter")
    await flushPromises()
    expect(api.cliSetUser).toHaveBeenCalledWith("bin:tman:/Users/x/.local/bin", {
      repo_url: "github.com/any/tman",
    })
    expect(api.cliCheckUpdates).toHaveBeenCalledTimes(1)

    // A's check lands (checked_at refreshed) → B's queued binding verification re-dispatches
    snap.seq = 2
    snap.tools[0].tool.checked_at_ms = 1_234
    await store.refresh()
    await new Promise((r) => setTimeout(r, 0))
    expect(api.cliCheckUpdates).toHaveBeenCalledTimes(2)
    expect(api.cliCheckUpdates).toHaveBeenLastCalledWith("bin:tman:/Users/x/.local/bin")
    wrapper.unmount()
  })

  it("failure feedback split: verification failures stay silent (the secondary copy is the only feedback); manual failures toast", async () => {
    vi.mocked(api.cliSnapshot).mockResolvedValue({
      tools: [entry(), repoEntry()],
      seq: 1,
    } as CliSnapshot)
    vi.mocked(api.cliCheckUpdates).mockRejectedValue(new Error("net down"))
    const store = useCliToolsStore()
    await store.init()
    const toasts = useToastsStore()
    const wrapper = mount(CliToolsPane, {
      props: { search: "", filter: "all", viewForm: "card" },
      attachTo: document.body,
    })
    await new Promise((r) => setTimeout(r, 0))

    // Manual check failure: the error toast stays (clicking check must have visible feedback)
    await wrapper.find(`[title="${t("cli.checkUpdates")}"]`).trigger("click")
    await flushPromises()
    expect(toasts.items).toHaveLength(1)
    expect(toasts.items[0].kind).toBe("error")

    // Binding-verification path failure: no toast — verification is
    // exploratory and failure is a legitimate outcome; an error toast
    // alongside the repo field's secondary copy would be two signals
    // fighting
    await wrapper.findAll("article")[1].trigger("click")
    await wrapper
      .findAll("button")
      .find((btn) => btn.text() === t("cli.repoHint"))
      ?.trigger("click")
    const input = wrapper.find(`input[placeholder="${t("cli.repoHint")}"]`)
    await input.setValue("github.com/any/tman")
    await input.trigger("keydown.enter")
    await flushPromises()
    expect(api.cliCheckUpdates).toHaveBeenCalledTimes(2)
    // The verification failure adds no toast (still only the manual one)
    expect(toasts.items).toHaveLength(1)
    wrapper.unmount()
  })

  it("15s fallback-stop split: manual timeout toasts, verification timeout stays silent", async () => {
    vi.useFakeTimers()
    try {
      const snap = {
        tools: [entry(), repoEntry()],
        seq: 1,
        running_actions: {},
      } as CliSnapshot
      vi.mocked(api.cliSnapshot).mockImplementation(
        async () => structuredClone(snap) as CliSnapshot,
      )
      const store = useCliToolsStore()
      await store.init()
      const toasts = useToastsStore()
      const pushSpy = vi.spyOn(toasts, "push")
      const wrapper = mount(CliToolsPane, {
        props: { search: "", filter: "all", viewForm: "card" },
        attachTo: document.body,
      })
      await flushPromises()

      // The manual check doesn't land: 15s fallback stop + error toast
      await wrapper.find(`[title="${t("cli.checkUpdates")}"]`).trigger("click")
      await flushPromises()
      vi.advanceTimersByTime(15_000)
      await flushPromises()
      expect(pushSpy).toHaveBeenCalledWith(t("cli.checkFailed"), "error")

      // The binding verification likewise doesn't land: the fallback stops it but silently (the secondary copy is the only feedback)
      pushSpy.mockClear()
      await wrapper.findAll("article")[1].trigger("click")
      await flushPromises()
      await wrapper
        .findAll("button")
        .find((btn) => btn.text() === t("cli.repoHint"))
        ?.trigger("click")
      await flushPromises()
      const input = wrapper.find(`input[placeholder="${t("cli.repoHint")}"]`)
      await input.setValue("github.com/any/tman")
      await input.trigger("keydown.enter")
      await flushPromises()
      expect(api.cliCheckUpdates).toHaveBeenLastCalledWith("bin:tman:/Users/x/.local/bin")
      vi.advanceTimersByTime(15_000)
      await flushPromises()
      expect(pushSpy).not.toHaveBeenCalled()
      wrapper.unmount()
    } finally {
      vi.useRealTimers()
    }
  })
})

describe("version history timeline (v6 .tl form)", () => {
  const DAYS = 20
  const iso = (daysAgo: number) => new Date(Date.now() - daysAgo * 86_400_000).toISOString()
  const history = [
    { version: "2.98.0", iso_time: iso(DAYS) },
    { version: "2.97.0", iso_time: iso(DAYS + 10) },
    { version: "2.96.0", iso_time: iso(DAYS + 30) },
  ]

  async function mountHistoryDetail(tool: Record<string, unknown>) {
    vi.mocked(api.cliSnapshot).mockResolvedValue({
      tools: [entry({ tool: { key: "brew:gh:gh", name: "gh", ...tool } })],
      seq: 1,
    } as CliSnapshot)
    const store = useCliToolsStore()
    await store.init()
    const wrapper = mount(CliToolsPane, {
      props: { search: "", filter: "all", viewForm: "card" },
      attachTo: document.body,
    })
    await new Promise((r) => setTimeout(r, 0))
    const card = wrapper.find("article")
    await card.trigger("click")
    return wrapper
  }

  /** The mark spans of a timeline row (narrowed by copy) */
  function tagSpans(wrapper: Awaited<ReturnType<typeof mount>>, text: string) {
    return wrapper.findAll("span").filter((s) => s.text() === text)
  }

  it("renders when present: version + relative time + mark (first slot ≠ current = latest in accent; installed version = neutral)", async () => {
    const wrapper = await mountHistoryDetail({ version: "2.97.0", version_history: history })
    expect(wrapper.text()).toContain(t("cli.versionHistory"))
    expect(wrapper.text()).toContain("2.98.0")
    // Relative time (muted copy; relDate's day-level wording)
    expect(wrapper.text()).toContain(t("cli.relDaysAgo", { n: DAYS }))
    // Exactly one of each mark: latest (first slot and ≠ installed 2.97.0), current install (the 2.97.0 row)
    const latest = tagSpans(wrapper, t("cli.tlLatest"))
    const current = tagSpans(wrapper, t("cli.tlCurrent"))
    expect(latest).toHaveLength(1)
    expect(current).toHaveLength(1)
    // Order: latest (newer) before current install (older) — the timeline is in reverse release-time order
    expect(
      latest[0].element.compareDocumentPosition(current[0].element) &
        Node.DOCUMENT_POSITION_FOLLOWING,
    ).toBeTruthy()
    // Dot recipe (v6 mockup): latest = accent, current install = running green
    const dotOf = (el: HTMLElement) => {
      const dot = el.parentElement?.parentElement?.querySelector("span")
      expect(dot, "no color dot found in the timeline row").toBeTruthy()
      return dot as HTMLElement
    }
    expect(dotOf(latest[0].element).className).toContain("bg-accent")
    expect(dotOf(current[0].element).className).toContain("bg-status-running")
    wrapper.unmount()
  })

  it('up to date (first slot is the current version): only "current install" is marked, no duplicate "latest"', async () => {
    const wrapper = await mountHistoryDetail({ version: "2.98.0", version_history: history })
    expect(tagSpans(wrapper, t("cli.tlCurrent"))).toHaveLength(1)
    expect(tagSpans(wrapper, t("cli.tlLatest"))).toHaveLength(0)
    wrapper.unmount()
  })

  it('current version not among recent entries: only "latest"; the current-install mark is absent (honest)', async () => {
    const wrapper = await mountHistoryDetail({ version: "1.0.0", version_history: history })
    expect(tagSpans(wrapper, t("cli.tlLatest"))).toHaveLength(1)
    expect(tagSpans(wrapper, t("cli.tlCurrent"))).toHaveLength(0)
    wrapper.unmount()
  })

  it("None and empty arrays skip the block (brew/git sources have no per-version times — honest degradation)", async () => {
    const none = await mountHistoryDetail({ version_history: undefined })
    expect(none.text()).not.toContain(t("cli.versionHistory"))
    none.unmount()
    const empty = await mountHistoryDetail({ version_history: [] })
    expect(empty.text()).not.toContain(t("cli.versionHistory"))
    empty.unmount()
  })
})

// ---------- The "Update all" bar ----------

describe("Update all bar", () => {
  /** Three updatable tools (demo/aa/bb); the snapshot is mutable to simulate engine events flowing back */
  function updatableSnap() {
    const snap = {
      tools: [
        entry(), // npm:demo:demo demo 1.0.0 → 2.0.0 (homebrew)
        entry({
          tool: {
            key: "npm:a:a",
            name: "aa",
            source: "npm",
            package: "aa",
            version: "1.0.0",
            latest: "1.1.0",
          },
        }),
        entry({
          tool: {
            key: "npm:b:b",
            name: "bb",
            source: "npm",
            package: "bb",
            version: "2.0.0",
            latest: "2.1.0",
          },
        }),
      ],
      seq: 1,
      running_actions: {},
    } as CliSnapshot
    vi.mocked(api.cliSnapshot).mockImplementation(async () => structuredClone(snap) as CliSnapshot)
    return snap
  }

  const bar = (wrapper: ReturnType<typeof mount>) => wrapper.find('[data-parity="update-bar"]')

  /** The standby bar's "Update all" primary button */
  const runButton = (wrapper: ReturnType<typeof mount>) =>
    bar(wrapper)
      .findAll("button")
      .find((b) => b.text().includes(t("cli.updateAllButton")))

  /** Mount (defaults to the "updatable" view — the bar only appears in such views) */
  async function mountCard(filter = "updatable") {
    const store = useCliToolsStore()
    await store.init()
    const wrapper = mount(CliToolsPane, {
      props: { search: "", filter, viewForm: "card" },
      attachTo: document.body,
    })
    await new Promise((r) => setTimeout(r, 0))
    return wrapper
  }

  it("standby: appears with ≥2 updatable in view (N tools with updates + name list + accent primary button); a single one doesn't disturb", async () => {
    const snap = updatableSnap()
    const wrapper = await mountCard()
    expect(bar(wrapper).exists()).toBe(true)
    expect(wrapper.text()).toContain(t("cli.updateAllCount", { n: 3 }))
    expect(wrapper.text()).toContain("demo, aa, bb")
    expect(runButton(wrapper)?.classes()).toContain("bg-accent")

    // Only one updatable left: the whole bar disappears (a single tool just gets its inline ↓)
    snap.tools = [snap.tools[0]]
    snap.seq = 2
    await useCliToolsStore().refresh()
    await new Promise((r) => setTimeout(r, 0))
    expect(bar(wrapper).exists()).toBe(false)
    wrapper.unmount()
  })

  it("scope: all / src:<tag> views show no bar; updatable / agents show it and the batch set follows the view", async () => {
    const snap = updatableSnap()
    // demo / aa recognized as roster Agents, bb stays a regular tool: the
    // agents-view batch = 2 (the threshold counts within the view), the
    // updatable-view batch = 3
    snap.tools[0].tool.agent_confidence = "known"
    snap.tools[1].tool.agent_confidence = "known"
    const store = useCliToolsStore()
    await store.init()
    const wrapper = await mount(CliToolsPane, {
      props: { search: "", filter: "all", viewForm: "card" },
      attachTo: document.body,
    })
    await new Promise((r) => setTimeout(r, 0))
    // The all view: no bar even with the full updatable set of 3
    expect(bar(wrapper).exists()).toBe(false)
    // The src:npm source view: no bar
    await wrapper.setProps({ filter: "src:npm" })
    await new Promise((r) => setTimeout(r, 0))
    expect(bar(wrapper).exists()).toBe(false)
    // The updatable view: bar appears, batch = all updatable in view (3)
    await wrapper.setProps({ filter: "updatable" })
    await new Promise((r) => setTimeout(r, 0))
    expect(bar(wrapper).exists()).toBe(true)
    expect(wrapper.text()).toContain(t("cli.updateAllCount", { n: 3 }))
    // The agents view: bar appears, batch = the updatable entries (recognized as Agents) in view (demo/aa, 2 total)
    await wrapper.setProps({ filter: "agents" })
    await new Promise((r) => setTimeout(r, 0))
    expect(bar(wrapper).exists()).toBe(true)
    expect(wrapper.text()).toContain(t("cli.updateAllCount", { n: 2 }))
    expect(wrapper.text()).toContain("demo, aa")
    // The confirmation title follows the in-view set (N=2, excluding the out-of-view bb) — parameter assertions on the native ask
    vi.mocked(ask).mockResolvedValueOnce(false)
    await runButton(wrapper)?.trigger("click")
    await flushPromises()
    expect(ask).toHaveBeenLastCalledWith(
      t("cli.updateAllConfirmBody"),
      expect.objectContaining({ title: t("cli.updateAllConfirmTitle", { n: 2 }) }),
    )
    wrapper.unmount()
  })

  it("search state collapses the bar (transient context); clearing the search restores it", async () => {
    updatableSnap()
    const wrapper = await mountCard()
    expect(bar(wrapper).exists()).toBe(true)
    await wrapper.setProps({ search: "demo" })
    await new Promise((r) => setTimeout(r, 0))
    expect(bar(wrapper).exists()).toBe(false)
    await wrapper.setProps({ search: "" })
    await new Promise((r) => setTimeout(r, 0))
    expect(bar(wrapper).exists()).toBe(true)
    wrapper.unmount()
  })

  it("native risk confirmation (trimmed single-paragraph body): cancel executes nothing; after confirming, advances serially (the next fires only after the previous lands), and the batch's inline row buttons go busy in sync", async () => {
    const snap = updatableSnap()
    const toasts = useToastsStore()
    const order: string[] = []
    let releaseDemo!: () => void
    vi.mocked(api.cliRunAction).mockImplementation(async (key: string) => {
      order.push(key)
      if (key === "npm:demo:demo") await new Promise<void>((r) => (releaseDemo = r))
    })
    const wrapper = await mountCard()

    // Standby → "Update all" → native ask (trimmed single-paragraph body + title with the in-view N)
    vi.mocked(ask).mockResolvedValueOnce(false)
    await runButton(wrapper)?.trigger("click")
    await flushPromises()
    expect(ask).toHaveBeenLastCalledWith(
      t("cli.updateAllConfirmBody"),
      expect.objectContaining({
        title: t("cli.updateAllConfirmTitle", { n: 3 }),
        okLabel: t("cli.updateAllButton"),
        cancelLabel: t("common.cancel"),
      }),
    )
    // Cancelled: no action is fired
    expect(api.cliRunAction).not.toHaveBeenCalled()

    // Reopen and confirm (ask true) → running state; while demo is in flight only the first has fired (serial); aa/bb inline buttons busy
    vi.mocked(ask).mockResolvedValueOnce(true)
    await runButton(wrapper)?.trigger("click")
    await flushPromises()
    expect(order).toEqual(["npm:demo:demo"])
    expect(wrapper.text()).toContain(t("cli.updateAllRunning", { name: "demo", i: 1, n: 3 }))
    const aaCard = wrapper.findAll("article").find((a) => a.text().includes("aa"))
    const aaUpdateBtn = aaCard?.findAll(".control-btn")[0]
    expect((aaUpdateBtn?.element as HTMLButtonElement | undefined)?.disabled).toBe(true)

    // demo lands (engine backfills versions + front-end refresh) → only then aa → bb; after all finish, the result state
    snap.tools[0].tool.version = "2.0.0"
    snap.tools[0].tool.latest = "2.0.0"
    snap.tools[0].status = "up_to_date"
    snap.tools[1].tool.version = "1.1.0"
    snap.tools[1].tool.latest = "1.1.0"
    snap.tools[1].status = "up_to_date"
    snap.tools[2].tool.version = "2.1.0"
    snap.tools[2].tool.latest = "2.1.0"
    snap.tools[2].status = "up_to_date"
    snap.seq = 2
    releaseDemo()
    await flushPromises()
    expect(order).toEqual(["npm:demo:demo", "npm:a:a", "npm:b:b"])
    // The result row persists: successes aggregate from → to (store versions before/after the action); success gets zero toasts
    expect(wrapper.text()).toContain(t("cli.updateAllDoneLead", { n: 3 }))
    expect(wrapper.text()).toContain("demo 1.0.0 → 2.0.0")
    expect(wrapper.text()).toContain("aa 1.0.0 → 1.1.0")
    expect(wrapper.text()).toContain("bb 2.0.0 → 2.1.0")
    expect(toasts.items).toHaveLength(0)
    wrapper.unmount()
  })

  it("partial failure: the result row aggregates the failures and reasons, no toast; the failed keep their old versions and their inline ↓ retries", async () => {
    const snap = updatableSnap()
    const toasts = useToastsStore()
    vi.mocked(api.cliRunAction).mockImplementation(async (key: string) => {
      if (key === "npm:a:a") throw new Error("network timeout")
      if (key === "npm:b:b") throw new Error("install script exited 1")
      if (key === "npm:demo:demo") {
        snap.tools[0].tool.version = "2.0.0"
        snap.tools[0].tool.latest = "2.0.0"
        snap.tools[0].status = "up_to_date"
        snap.seq = 2
      }
    })
    const wrapper = await mountCard()
    vi.mocked(ask).mockResolvedValueOnce(true)
    await runButton(wrapper)?.trigger("click")
    await flushPromises()
    expect(wrapper.text()).toContain(t("cli.updateAllPartialLead", { k: 1 }))
    expect(wrapper.text()).toContain(
      t("cli.updateAllFailCount", {
        m: 2,
        names: [
          t("cli.updateAllFailItem", { name: "aa", reason: "network timeout" }),
          t("cli.updateAllFailItem", { name: "bb", reason: "install script exited 1" }),
        ].join(", "),
      }),
    )
    expect(toasts.items).toHaveLength(0)
    // The failed one (aa) keeps its old version: the inline update button is still there and enabled (failures are recoverable in place)
    const aaCard = wrapper.findAll("article").find((a) => a.text().includes("aa"))
    const aaBtn = aaCard?.findAll(".control-btn")[0]
    expect((aaBtn?.element as HTMLButtonElement | undefined)?.disabled).toBe(false)
    wrapper.unmount()
  })

  it("the result row yields: resets to standby when the next round's new updatable set (≥2) appears", async () => {
    const snap = updatableSnap()
    vi.mocked(api.cliRunAction).mockImplementation(async () => {
      for (const tool of snap.tools) {
        tool.tool.version = tool.tool.latest
        tool.status = "up_to_date"
      }
      snap.seq += 1
    })
    const wrapper = await mountCard()
    vi.mocked(ask).mockResolvedValueOnce(true)
    await runButton(wrapper)?.trigger("click")
    await flushPromises()
    expect(wrapper.text()).toContain(t("cli.updateAllDoneLead", { n: 3 }))
    // Next round: aa gets a new version + a new tool cc arrives (a set ≥2
    // the previous batch never processed) → the result row yields and the
    // standby bar returns
    snap.tools[1].status = "update_available"
    snap.tools[1].tool.latest = "1.2.0"
    snap.tools.push(
      entry({
        tool: {
          key: "npm:c:c",
          name: "cc",
          source: "npm",
          package: "cc",
          version: "3.0.0",
          latest: "3.1.0",
        },
      }),
    )
    snap.seq += 1
    await useCliToolsStore().refresh()
    await new Promise((r) => setTimeout(r, 0))
    expect(wrapper.text()).toContain(t("cli.updateAllCount", { n: 2 }))
    expect(wrapper.text()).toContain("aa, cc")
    expect(wrapper.text()).not.toContain(t("cli.updateAllDoneLead", { n: 3 }))
    wrapper.unmount()
  })

  it("failed leftovers don't trigger yielding (the result row doesn't repeat what it just said in place)", async () => {
    const snap = updatableSnap()
    vi.mocked(api.cliRunAction).mockImplementation(async (key: string) => {
      if (key !== "npm:demo:demo") throw new Error("install script exited 1")
      snap.tools[0].tool.version = "2.0.0"
      snap.tools[0].tool.latest = "2.0.0"
      snap.tools[0].status = "up_to_date"
      snap.seq += 1
    })
    const wrapper = await mountCard()
    vi.mocked(ask).mockResolvedValueOnce(true)
    await runButton(wrapper)?.trigger("click")
    await flushPromises()
    // The post-batch updatable set = the two failed leftovers aa/bb (≥2 but all failures) → no standby bar
    expect(wrapper.text()).toContain(t("cli.updateAllPartialLead", { k: 1 }))
    expect(wrapper.text()).toContain("2 not updated")
    expect(runButton(wrapper)).toBeUndefined()
    wrapper.unmount()
  })

  /** The partial row's "Retry failed" button */
  const retryButton = (wrapper: ReturnType<typeof mount>, m: number) =>
    bar(wrapper)
      .findAll("button")
      .find((b) => b.text().includes(t("cli.updateAllRetry", { m })))

  /** The result row's dismiss (icon-only, aria-label = close) */
  const dismissButton = (wrapper: ReturnType<typeof mount>) =>
    bar(wrapper)
      .findAll("button")
      .find((b) => b.attributes("aria-label") === t("common.close"))

  it("partial result is not a dead end: 'Retry failed' re-runs only the failed subset without a second confirmation, keeps the earlier successes on the row, and lands on the success row when they all pass", async () => {
    const snap = updatableSnap()
    let failAa = true
    const calls: string[] = []
    vi.mocked(api.cliRunAction).mockImplementation(async (key: string) => {
      calls.push(key)
      const idx = snap.tools.findIndex((e) => e.tool.key === key)
      if (key === "npm:a:a" && failAa) throw new Error("network timeout")
      snap.tools[idx].tool.version = snap.tools[idx].tool.latest
      snap.tools[idx].status = "up_to_date"
      snap.seq += 1
    })
    const wrapper = await mountCard()
    vi.mocked(ask).mockResolvedValueOnce(true)
    await runButton(wrapper)?.trigger("click")
    await flushPromises()
    expect(wrapper.text()).toContain(t("cli.updateAllPartialLead", { k: 2 }))
    expect(retryButton(wrapper, 1)).toBeDefined()
    expect(dismissButton(wrapper)).toBeDefined()

    // Retry: only aa fires again, ask is not shown a second time
    failAa = false
    vi.mocked(ask).mockClear()
    await retryButton(wrapper, 1)?.trigger("click")
    await flushPromises()
    expect(ask).not.toHaveBeenCalled()
    expect(calls).toEqual(["npm:demo:demo", "npm:a:a", "npm:b:b", "npm:a:a"])
    // All three now on the success row: the earlier successes were kept
    expect(wrapper.text()).toContain(t("cli.updateAllDoneLead", { n: 3 }))
    expect(wrapper.text()).toContain("demo 1.0.0 → 2.0.0")
    expect(wrapper.text()).toContain("aa 1.0.0 → 1.1.0")
    expect(wrapper.text()).toContain("bb 2.0.0 → 2.1.0")
    expect(retryButton(wrapper, 1)).toBeUndefined()
    expect(dismissButton(wrapper)).toBeDefined()
    wrapper.unmount()
  })

  it("dismiss clears the result row: back to standby when ≥2 are still updatable, gone when nothing is left", async () => {
    const snap = updatableSnap()
    vi.mocked(api.cliRunAction).mockImplementation(async (key: string) => {
      if (key !== "npm:demo:demo") throw new Error("install script exited 1")
      snap.tools[0].tool.version = "2.0.0"
      snap.tools[0].status = "up_to_date"
      snap.seq += 1
    })
    const wrapper = await mountCard()
    vi.mocked(ask).mockResolvedValueOnce(true)
    await runButton(wrapper)?.trigger("click")
    await flushPromises()
    expect(wrapper.text()).toContain(t("cli.updateAllPartialLead", { k: 1 }))
    // Dismiss → the two failed leftovers are a fresh standby set again
    await dismissButton(wrapper)?.trigger("click")
    await flushPromises()
    expect(wrapper.text()).not.toContain(t("cli.updateAllPartialLead", { k: 1 }))
    expect(wrapper.text()).toContain(t("cli.updateAllCount", { n: 2 }))
    expect(runButton(wrapper)).toBeDefined()

    // A full success then dismissed with nothing updatable left: the bar goes away
    vi.mocked(api.cliRunAction).mockImplementation(async (key: string) => {
      const idx = snap.tools.findIndex((e) => e.tool.key === key)
      snap.tools[idx].tool.version = snap.tools[idx].tool.latest
      snap.tools[idx].status = "up_to_date"
      snap.seq += 1
    })
    vi.mocked(ask).mockResolvedValueOnce(true)
    await runButton(wrapper)?.trigger("click")
    await flushPromises()
    expect(wrapper.text()).toContain(t("cli.updateAllDoneLead", { n: 2 }))
    await dismissButton(wrapper)?.trigger("click")
    await flushPromises()
    expect(bar(wrapper).exists()).toBe(false)
    wrapper.unmount()
  })

  it("a failure fixed through the inline ↓ drops off the row by itself; with no failure left the row clears (no stale 'not updated' after a restart-free recovery)", async () => {
    const snap = updatableSnap()
    let failAa = true
    vi.mocked(api.cliRunAction).mockImplementation(async (key: string) => {
      if (key === "npm:a:a" && failAa) throw new Error("network timeout")
      const idx = snap.tools.findIndex((e) => e.tool.key === key)
      snap.tools[idx].tool.version = snap.tools[idx].tool.latest
      snap.tools[idx].status = "up_to_date"
      snap.seq += 1
    })
    const wrapper = await mountCard()
    vi.mocked(ask).mockResolvedValueOnce(true)
    await runButton(wrapper)?.trigger("click")
    await flushPromises()
    expect(wrapper.text()).toContain(
      t("cli.updateAllFailItem", { name: "aa", reason: "network timeout" }),
    )
    // Inline ↓ on aa succeeds this time → aa leaves the updatable set → its failure line is stale
    failAa = false
    const aaCard = wrapper.findAll("article").find((a) => a.text().includes("aa"))
    await aaCard?.findAll(".control-btn")[0]?.trigger("click")
    await flushPromises()
    await useCliToolsStore().refresh()
    await new Promise((r) => setTimeout(r, 0))
    expect(wrapper.text()).not.toContain(
      t("cli.updateAllFailItem", { name: "aa", reason: "network timeout" }),
    )
    // Nothing failed remains and nothing is updatable → the bar is gone, not frozen on an old sentence
    expect(bar(wrapper).exists()).toBe(false)
    wrapper.unmount()
  })

  it("the engine's coded errors reach the row localized (a binary outside the toolchain names its location instead of 'update failed')", async () => {
    const snap = updatableSnap()
    snap.tools[1].update_cmd = "aa upgrade"
    vi.mocked(api.cliRunUserCommand).mockRejectedValueOnce({
      code: "command_off_path",
      detail: "aa: /old/node/bin/aa",
    })
    vi.mocked(api.cliRunAction).mockImplementation(async (key: string) => {
      const idx = snap.tools.findIndex((e) => e.tool.key === key)
      snap.tools[idx].tool.version = snap.tools[idx].tool.latest
      snap.tools[idx].status = "up_to_date"
      snap.seq += 1
    })
    const wrapper = await mountCard()
    vi.mocked(ask).mockResolvedValueOnce(true)
    await runButton(wrapper)?.trigger("click")
    await flushPromises()
    expect(wrapper.text()).toContain(
      t("cli.updateAllFailItem", {
        name: "aa",
        reason: tError({ code: "command_off_path", detail: "aa: /old/node/bin/aa" }),
      }),
    )
    expect(wrapper.text()).not.toContain(t("cli.updateAllFailGeneric"))
    wrapper.unmount()
  })

  it("switching views only hides without losing state: the result state is still there when switching back (yielding follows list content only, not view switches)", async () => {
    const snap = updatableSnap()
    vi.mocked(api.cliRunAction).mockImplementation(async () => {
      for (const tool of snap.tools) {
        tool.tool.version = tool.tool.latest
        tool.status = "up_to_date"
      }
      snap.seq += 1
    })
    const wrapper = await mountCard()
    vi.mocked(ask).mockResolvedValueOnce(true)
    await runButton(wrapper)?.trigger("click")
    await flushPromises()
    expect(wrapper.text()).toContain(t("cli.updateAllDoneLead", { n: 3 }))
    // Switch to the all view: the bar hides (all never shows it) but the state is kept
    await wrapper.setProps({ filter: "all" })
    await new Promise((r) => setTimeout(r, 0))
    expect(bar(wrapper).exists()).toBe(false)
    // Switch back to updatable: the result state is intact (not reset by the view switch)
    await wrapper.setProps({ filter: "updatable" })
    await new Promise((r) => setTimeout(r, 0))
    expect(bar(wrapper).exists()).toBe(true)
    expect(wrapper.text()).toContain(t("cli.updateAllDoneLead", { n: 3 }))
    wrapper.unmount()
  })
})

// ---------- Missing state (cli_missing: config present, CLI binary gone) ----------

describe("Missing state", () => {
  /** A missing entry for a roster Agent: home-directory config still there (login/MCP still probed), the binary gone */
  function missingEntry(partial: EntryFixture = {}): CliEntry {
    return entry({
      tool: {
        key: "npm:@google/gemini-cli:gemini",
        name: "gemini",
        path: "",
        package: "@google/gemini-cli",
        version: "0.14.0",
        agent_confidence: "known",
        login_state: true,
        mcp_servers: ["noterm"],
        cli_missing: true,
        attribution: { kind: "unknown" },
      },
      status: "update_available", // proves the missing badge replaces the four version states
      ...partial,
    })
  }

  it("card row: warn badge + plain-language subline (wrapping allowed) + the whole action-button group hidden + version without the update arrow", async () => {
    const wrapper = await mountWithTools([missingEntry()])
    const card = wrapper.find("article")
    expect(card.text()).toContain(t("cli.missingBadge"))
    expect(card.text()).toContain(t("cli.missingNote"))
    expect(card.findAll(".control-btn")).toHaveLength(0)
    expect(card.text()).not.toContain("→")
    // The warn language uses the warning tokens (dot + warning-deep text)
    const badge = card.findAll("span").find((s) => s.text() === t("cli.missingBadge"))
    expect(badge?.classes().join(" ")).toContain("text-status-warning-deep")
    wrapper.unmount()
  })

  it("list row: the badge replaces the status, the subline explains, the version column is version-only (no update arrow)", async () => {
    vi.mocked(api.cliSnapshot).mockResolvedValue({ tools: [missingEntry()], seq: 1 } as CliSnapshot)
    const store = useCliToolsStore()
    await store.init()
    const wrapper = mount(CliToolsPane, {
      props: { search: "", filter: "all", viewForm: "list" },
    })
    await new Promise((r) => setTimeout(r, 0))
    const row = wrapper.find("[data-row-id]")
    expect(row.text()).toContain(t("cli.missingBadge"))
    expect(row.text()).toContain(t("cli.missingNote"))
    expect(row.text()).not.toContain("→")
    wrapper.unmount()
  })

  it("missing entries stay out of the batch: one normal + one missing doesn't add up (no bar); two normal + missing = standby count 2", async () => {
    // The bar only appears in "updatable" views — a missing entry with
    // status update_available enters the view, but cli_missing keeps it
    // out of batch eligibility
    const w1 = await mountWithTools([entry(), missingEntry()], "updatable")
    expect(w1.find('[data-parity="update-bar"]').exists()).toBe(false)
    w1.unmount()

    const w2 = await mountWithTools(
      [
        entry(),
        entry({
          tool: {
            key: "npm:a:a",
            name: "aa",
            source: "npm",
            package: "aa",
            version: "1.0.0",
            latest: "1.1.0",
          },
        }),
        missingEntry(),
      ],
      "updatable",
    )
    const barEl = w2.find('[data-parity="update-bar"]')
    expect(barEl.exists()).toBe(true)
    expect(w2.text()).toContain(t("cli.updateAllCount", { n: 2 }))
    expect(w2.text()).toContain("demo, aa")
    w2.unmount()
  })

  it("detail: opens as usual, login/MCP still shown, action row hidden, the missing explanation present; context has no uninstall/remove", async () => {
    const wrapper = await mountWithTools([missingEntry()])
    await wrapper.find("article").trigger("click")
    await new Promise((r) => setTimeout(r, 0))
    expect(wrapper.text()).toContain(t("cli.infoLoginState"))
    expect(wrapper.text()).toContain(t("cli.mcpMounts"))
    expect(wrapper.text()).toContain(t("cli.missingBadge"))
    expect(wrapper.text()).toContain(t("cli.missingNote"))
    // The status pill is replaced by the missing badge; the action row (update/check) doesn't appear at all
    expect(wrapper.text()).not.toContain(t("cli.statusUpdate"))
    const actions = wrapper.find('[data-parity="detail-actions"]')
    expect(actions.findAll("button")).toHaveLength(0)
    const ctx = wrapper.emitted("detail-change")?.at(-1)?.[0]
    expect(ctx).toMatchObject({ canUninstall: false, canRemove: false, canRegistry: true })
    wrapper.unmount()
  })

  it("context menu: no check/update/uninstall items (record-level actions like pin/ignore still there)", async () => {
    const wrapper = await mountWithTools([missingEntry()])
    await wrapper.find("article").trigger("contextmenu")
    await new Promise((r) => setTimeout(r, 0))
    const entries = (
      popupNativeMenu as unknown as { lastEntries: Array<{ type: string; id?: string }> }
    ).lastEntries
    const ids = entries.filter((e) => e.type === "item").map((e) => e.id)
    expect(ids).not.toContain("check")
    expect(ids).not.toContain("update")
    expect(ids).not.toContain("uninstall")
    expect(ids).toContain("pin")
    expect(ids).toContain("ignore")
    wrapper.unmount()
  })
})
