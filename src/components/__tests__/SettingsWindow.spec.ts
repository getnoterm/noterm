import { flushPromises, mount } from "@vue/test-utils"
import { createPinia, setActivePinia } from "pinia"
import { beforeEach, describe, expect, it, vi } from "vitest"
import SettingsWindow from "@/components/SettingsWindow.vue"
import { api } from "@/lib/commands"
import { t } from "@/lib/i18n"

vi.mock("@tauri-apps/plugin-clipboard-manager", () => ({
  writeText: vi.fn(async () => {}),
}))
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
  },
}))

beforeEach(() => {
  setActivePinia(createPinia())
  vi.clearAllMocks()
})

describe("SettingsWindow 独立窗口", () => {
  it("三个 pane 导航在场，默认落通用（语言分段）", async () => {
    const wrapper = mount(SettingsWindow)
    await flushPromises()
    const nav = wrapper.find('[data-parity="settings-sidebar"]')
    const labels = nav.findAll("button").map((b) => b.text())
    expect(labels).toEqual([
      t("settings.paneGeneral"),
      t("settings.paneTerminal"),
      t("settings.paneAi"),
    ])
    // 默认 pane：通用 → 语言分段在场，终端下拉不在场
    expect(wrapper.text()).toContain(t("settings.language"))
    expect(wrapper.find("select").exists()).toBe(false)
    // 平台标记（Windows 扩展点）恒在场且为两枚举之一（happy-dom 的 UA
    // 不带平台字样，具体值不设断言——真机行为由 e2e 截图基准锁定）
    expect(wrapper.attributes("data-os")).toMatch(/^(mac|win)$/)
  })

  it("终端 pane：下拉列出检测到的终端、当前默认选中，切换即持久化", async () => {
    const wrapper = mount(SettingsWindow)
    await flushPromises()
    expect(api.terminalList).toHaveBeenCalled()

    const terminalPane = wrapper
      .find('[data-parity="settings-sidebar"]')
      .findAll("button")
      .find((b) => b.text() === t("settings.paneTerminal"))
    if (!terminalPane) throw new Error("终端 pane 未渲染")
    await terminalPane.trigger("click")
    const select = wrapper.find<HTMLSelectElement>(`select[aria-label="${t("settings.terminal")}"]`)
    expect(Array.from(select.element.options).map((o) => o.text)).toEqual(["Terminal", "iTerm2"])
    expect(select.element.value).toBe("Terminal")

    await select.setValue("iTerm")
    await flushPromises()
    expect(api.terminalSetDefault).toHaveBeenCalledWith("iTerm")
  })

  it("AI 接入 pane：MCP 端口/令牌与接入配置在场（数据来自 mcp_info）", async () => {
    const wrapper = mount(SettingsWindow)
    await flushPromises()
    expect(api.mcpInfo).toHaveBeenCalled()

    const aiPane = wrapper
      .find('[data-parity="settings-sidebar"]')
      .findAll("button")
      .find((b) => b.text() === t("settings.paneAi"))
    if (!aiPane) throw new Error("AI 接入 pane 未渲染")
    await aiPane.trigger("click")
    expect(wrapper.text()).toContain("127.0.0.1:19858")
    expect(wrapper.text()).toContain(t("settings.snippets"))
    expect(wrapper.find("pre").text()).toContain("claude mcp add noterm")
  })
})
