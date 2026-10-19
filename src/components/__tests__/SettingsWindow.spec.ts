import { flushPromises, mount } from "@vue/test-utils"
import { createPinia, setActivePinia } from "pinia"
import { beforeEach, describe, expect, it, vi } from "vitest"
import SettingsWindow from "@/components/SettingsWindow.vue"
import { api } from "@/lib/commands"
import { t } from "@/lib/i18n"

vi.mock("@tauri-apps/plugin-clipboard-manager", () => ({
  writeText: vi.fn(async () => {}),
}))

// Stateful mock (the mock prefix is a hard requirement of vitest's hoisted
// factories): re-fetching after a save is what keeps the UI selection from
// snapping back to the old value (real-pipeline semantics)
const mockNetwork = {
  mode: "auto",
  bypass: [] as string[],
  passToServices: false,
}

vi.mock("@/lib/commands", () => ({
  api: {
    mcpInfo: vi.fn(async () => ({
      port: 19858,
      token: "x".repeat(32),
      bin_path: "/mcp",
      bin_ready: true,
    })),
    terminalList: vi.fn(async () => ({
      current: "Terminal",
      apps: [
        { id: "Terminal", name: "Terminal" },
        { id: "iTerm", name: "iTerm2" },
      ],
    })),
    terminalSetDefault: vi.fn(async () => {}),
    listProjects: vi.fn(async () => [
      { state: { status: "running" } },
      { state: { status: "running" } },
      { state: { status: "stopped" } },
    ]),
    networkSettings: vi.fn(async () => ({
      config: {
        mode: mockNetwork.mode,
        bypass: [...mockNetwork.bypass],
        pass_to_services: mockNetwork.passToServices,
      },
      effective_source: "shell_env",
      effective_address: "http://127.0.0.1:20501",
      auto_shell: "http://127.0.0.1:20501",
      auto_system: null,
    })),
    networkSet: vi.fn(
      async (config: {
        mode: string
        url?: string
        bypass: string[]
        pass_to_services: boolean
      }) => {
        mockNetwork.mode = config.mode
        mockNetwork.bypass = [...config.bypass]
        mockNetwork.passToServices = config.pass_to_services
      },
    ),
    networkTestProxy: vi.fn(async () => ({ ok: true, elapsed_ms: 312, detail: null })),
    networkRestartRunning: vi.fn(async () => ({ ok_count: 2, failed: [] })),
  },
}))

beforeEach(() => {
  setActivePinia(createPinia())
  vi.clearAllMocks()
  mockNetwork.mode = "auto"
  mockNetwork.bypass = []
  mockNetwork.passToServices = false
})

function paneButton(wrapper: ReturnType<typeof mount>, label: string) {
  const btn = wrapper
    .find('[data-parity="settings-sidebar"]')
    .findAll("button")
    .find((b) => b.text() === label)
  if (!btn) throw new Error(`pane not rendered: ${label}`)
  return btn
}

describe("SettingsWindow standalone window", () => {
  it("four pane nav entries present (colored icons + selection state), General (language group) by default", async () => {
    const wrapper = mount(SettingsWindow)
    await flushPromises()
    const nav = wrapper.find('[data-parity="settings-sidebar"]')
    const labels = nav.findAll("button").map((b) => b.text())
    expect(labels).toEqual([
      t("settings.paneGeneral"),
      t("settings.paneTerminal"),
      t("settings.paneNetwork"),
      t("settings.paneAi"),
    ])
    // Default pane: General → the language row is present, the terminal dropdown isn't; the selection carries aria-current
    expect(wrapper.text()).toContain(t("settings.language"))
    expect(wrapper.find("select").exists()).toBe(false)
    expect(paneButton(wrapper, t("settings.paneGeneral")).attributes("aria-current")).toBe("true")
    // The platform flag (Windows extension point) is always present and one of the two enum values (happy-dom's UA carries no platform token, so the exact value isn't asserted — on-device behavior is locked by the e2e screenshot baseline)
    expect(wrapper.attributes("data-os")).toMatch(/^(mac|win)$/)
  })

  it("terminal pane: native pop-up lists detected terminals, switching persists immediately", async () => {
    const wrapper = mount(SettingsWindow)
    await flushPromises()
    expect(api.terminalList).toHaveBeenCalled()

    await paneButton(wrapper, t("settings.paneTerminal")).trigger("click")
    const select = wrapper.find<HTMLSelectElement>(`select[aria-label="${t("settings.terminal")}"]`)
    expect(Array.from(select.element.options).map((o) => o.text)).toEqual(["Terminal", "iTerm2"])
    expect(select.element.value).toBe("Terminal")

    await select.setValue("iTerm")
    await flushPromises()
    expect(api.terminalSetDefault).toHaveBeenCalledWith("iTerm")
  })

  it("network pane: source transparency + status row + test result + bypass editor + service toggle", async () => {
    const wrapper = mount(SettingsWindow)
    await flushPromises()
    // Lazy loading: network settings aren't fetched before activation
    expect(api.networkSettings).not.toHaveBeenCalled()

    await paneButton(wrapper, t("settings.paneNetwork")).trigger("click")
    await flushPromises()
    expect(api.networkSettings).toHaveBeenCalled()
    // Auto source transparency: shell-detected value + system proxy unset (dimmed row)
    expect(wrapper.text()).toContain(t("settings.autoShellRow"))
    expect(wrapper.text()).toContain("127.0.0.1:20501")
    expect(wrapper.text()).toContain(t("settings.notSet"))
    // Status row: in use + source small print
    expect(wrapper.text()).toContain(t("settings.statusUsing", { host: "127.0.0.1:20501" }))
    expect(wrapper.text()).toContain(t("settings.fromShell"))

    // Test connection: the result row expands in place (reachable + elapsed)
    const testBtn = wrapper.findAll("button").find((b) => b.text().includes(t("settings.testConn")))
    if (!testBtn) throw new Error("test button not rendered")
    await testBtn.trigger("click")
    await flushPromises()
    expect(api.networkTestProxy).toHaveBeenCalledWith({ mode: "auto" })
    expect(wrapper.text()).toContain(t("settings.connVia", { host: "127.0.0.1:20501" }))

    // Bypass list: the three locked entries present; Enter-add persists immediately
    expect(wrapper.text()).toContain("localhost")
    const bypassInput = wrapper.find<HTMLInputElement>(
      `input[aria-label="${t("settings.bypassAdd")}"]`,
    )
    await bypassInput.setValue("*.corp.com")
    await bypassInput.trigger("keydown", { key: "Enter" })
    await flushPromises()
    expect(api.networkSet).toHaveBeenCalledWith(expect.objectContaining({ bypass: ["*.corp.com"] }))
    // A bypass entry added + service toggle off → no restart hint; the service toggle is present
    expect(wrapper.text()).not.toContain(t("settings.noteNeedRestart", { n: 2 }))
    expect(wrapper.find(".set-sw").attributes("aria-checked")).toBe("false")

    // Turn the service toggle on → running services exist → restart hint + restart button; the hint clears after clicking
    await wrapper.find(".set-sw").trigger("click")
    await flushPromises()
    expect(api.networkSet).toHaveBeenLastCalledWith(
      expect.objectContaining({ pass_to_services: true }),
    )
    expect(wrapper.text()).toContain(t("settings.noteNeedRestart", { n: 2 }))
    const restartBtn = wrapper
      .findAll("button")
      .find((b) => b.text() === t("settings.restartN", { n: 2 }))
    if (!restartBtn) throw new Error("restart button not rendered")
    await restartBtn.trigger("click")
    await flushPromises()
    expect(api.networkRestartRunning).toHaveBeenCalled()
    expect(wrapper.text()).not.toContain(t("settings.noteNeedRestart", { n: 2 }))
  })

  it("network pane: bypass entry removal (× / Backspace) persists immediately", async () => {
    const wrapper = mount(SettingsWindow)
    await flushPromises()
    await paneButton(wrapper, t("settings.paneNetwork")).trigger("click")
    await flushPromises()
    const bypassInput = wrapper.find<HTMLInputElement>(
      `input[aria-label="${t("settings.bypassAdd")}"]`,
    )
    // × removal: anchored by aria-label, independent of DOM order; removal saves immediately
    await bypassInput.setValue("*.corp.com")
    await bypassInput.trigger("keydown", { key: "Enter" })
    await flushPromises()
    await wrapper
      .find(`button[aria-label="${t("settings.bypassRemove", { host: "*.corp.com" })}"]`)
      .trigger("click")
    await flushPromises()
    expect(api.networkSet).toHaveBeenLastCalledWith(expect.objectContaining({ bypass: [] }))
    // The tag disappears with it (the remove button no longer exists; the body contains wildcard examples, so text assertions won't work)
    expect(
      wrapper
        .find(`button[aria-label="${t("settings.bypassRemove", { host: "*.corp.com" })}"]`)
        .exists(),
    ).toBe(false)

    // Backspace on empty input deletes the last tag: two go in, one comes out, the earlier one remains
    await bypassInput.setValue("a.test")
    await bypassInput.trigger("keydown", { key: "Enter" })
    await bypassInput.setValue("b.test")
    await bypassInput.trigger("keydown", { key: "Enter" })
    await flushPromises()
    await bypassInput.setValue("")
    await bypassInput.trigger("keydown", { key: "Backspace" })
    await flushPromises()
    expect(api.networkSet).toHaveBeenLastCalledWith(expect.objectContaining({ bypass: ["a.test"] }))
    expect(wrapper.text()).not.toContain("b.test")
  })

  it("network pane: with an uncommitted custom address the other fields still save and the mode keeps its on-disk value", async () => {
    const wrapper = mount(SettingsWindow)
    await flushPromises()
    await paneButton(wrapper, t("settings.paneNetwork")).trigger("click")
    await flushPromises()
    // Switch to custom (address empty): nothing persists (Rust rejects empty addresses)
    const seg = wrapper.find(`div[aria-label="${t("settings.mode")}"]`)
    const customBtn = seg.findAll("button").find((b) => b.text() === t("settings.proxyCustom"))
    if (!customBtn) throw new Error("custom segment not rendered")
    await customBtn.trigger("click")
    await flushPromises()
    expect(api.networkSet).not.toHaveBeenCalled()

    // Adding a bypass while the address is uncommitted: the mode keeps its on-disk value (auto) and the bypass still saves — the pending-invalid Custom must not be sent and rejected wholesale by address validation
    const bypassInput = wrapper.find<HTMLInputElement>(
      `input[aria-label="${t("settings.bypassAdd")}"]`,
    )
    await bypassInput.setValue("x.test")
    await bypassInput.trigger("keydown", { key: "Enter" })
    await flushPromises()
    expect(api.networkSet).toHaveBeenLastCalledWith(
      expect.objectContaining({ mode: "auto", bypass: ["x.test"] }),
    )
  })

  it("AI access pane: MCP row-style info + snippet switches with the client (footnote follows)", async () => {
    const wrapper = mount(SettingsWindow)
    await flushPromises()
    expect(api.mcpInfo).toHaveBeenCalled()

    await paneButton(wrapper, t("settings.paneAi")).trigger("click")
    expect(wrapper.text()).toContain("127.0.0.1:19858")
    expect(wrapper.text()).toContain(t("settings.integration"))
    expect(wrapper.find("pre").text()).toContain("claude mcp add noterm")
    expect(wrapper.text()).toContain(t("settings.snipFtClaude"))
  })
})
