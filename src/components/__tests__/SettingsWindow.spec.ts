import { flushPromises, mount } from "@vue/test-utils"
import { createPinia, setActivePinia } from "pinia"
import { beforeEach, describe, expect, it, vi } from "vitest"
import SettingsWindow from "@/components/SettingsWindow.vue"
import { api } from "@/lib/commands"
import { t } from "@/lib/i18n"

vi.mock("@tauri-apps/plugin-clipboard-manager", () => ({
  writeText: vi.fn(async () => {}),
}))
// 有状态 mock（mock 前缀是 vitest 工厂提升的硬要求）：保存后重新拉取
// 才不会把界面选择弹回旧值（真实链路语义）
const mockNetworkState = { mode: "auto" }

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
    networkSettings: vi.fn(async () => ({
      mode: { mode: mockNetworkState.mode },
      effective_source: "shell_env",
      effective_address: "http://127.0.0.1:20501",
    })),
    networkSet: vi.fn(async (mode: { mode: string }) => {
      mockNetworkState.mode = mode.mode
    }),
    networkTestProxy: vi.fn(async () => ({ ok: true, elapsed_ms: 312, detail: null })),
  },
}))

beforeEach(() => {
  setActivePinia(createPinia())
  vi.clearAllMocks()
  mockNetworkState.mode = "auto"
})

describe("SettingsWindow 独立窗口", () => {
  it("四个 pane 导航在场，默认落通用（语言分段）", async () => {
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
    // 默认 pane：通用 → 语言分段在场，终端下拉不在场
    expect(wrapper.text()).toContain(t("settings.language"))
    expect(wrapper.find("select").exists()).toBe(false)
    // 平台标记（Windows 扩展点）恒在场且为两枚举之一（happy-dom 的 UA
    // 不带平台字样，具体值不设断言——真机行为由 e2e 截图基准锁定）
    expect(wrapper.attributes("data-os")).toMatch(/^(mac|win)$/)
  })

  it("网络 pane：模式分段 + 生效来源行 + 测试连接（懒加载——激活才拉设置）", async () => {
    const wrapper = mount(SettingsWindow)
    await flushPromises()
    // 激活前不拉网络设置（懒加载契约：其它 pane 的访客不付这条命令的钱）
    expect(api.networkSettings).not.toHaveBeenCalled()

    const networkPane = wrapper
      .find('[data-parity="settings-sidebar"]')
      .findAll("button")
      .find((b) => b.text() === t("settings.paneNetwork"))
    if (!networkPane) throw new Error("网络 pane 未渲染")
    await networkPane.trigger("click")
    await flushPromises()
    expect(api.networkSettings).toHaveBeenCalled()
    // 生效来源行：shell 环境代理 + 抹过凭据的地址
    expect(wrapper.text()).toContain(
      t("settings.proxyViaShell", { address: "http://127.0.0.1:20501" }),
    )
    // 默认 auto；切 direct 即持久化
    const directBtn = wrapper.findAll("button").find((b) => b.text() === t("settings.proxyDirect"))
    if (!directBtn) throw new Error("直接连接选项未渲染")
    await directBtn.trigger("click")
    await flushPromises()
    expect(api.networkSet).toHaveBeenCalledWith({ mode: "direct" })
    // 测试连接走候选模式直测（不落盘）
    const testBtn = wrapper.findAll("button").find((b) => b.text() === t("settings.proxyTest"))
    if (!testBtn) throw new Error("测试按钮未渲染")
    await testBtn.trigger("click")
    await flushPromises()
    expect(api.networkTestProxy).toHaveBeenCalledWith({ mode: "direct" })
    expect(wrapper.text()).toContain(t("settings.proxyTestOk", { ms: 312 }))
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
