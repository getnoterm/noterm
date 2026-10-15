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
  if (!btn) throw new Error(`pane 未渲染：${label}`)
  return btn
}

describe("SettingsWindow 独立窗口", () => {
  it("四个 pane 导航在场（彩色图标 + 选中态），默认落通用（语言分组）", async () => {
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
    // 默认 pane：通用 → 语言行在场，终端下拉不在场；选中态挂 aria-current
    expect(wrapper.text()).toContain(t("settings.language"))
    expect(wrapper.find("select").exists()).toBe(false)
    expect(paneButton(wrapper, t("settings.paneGeneral")).attributes("aria-current")).toBe("true")
    // 平台标记（Windows 扩展点）恒在场且为两枚举之一（happy-dom 的 UA
    // 不带平台字样，具体值不设断言——真机行为由 e2e 截图基准锁定）
    expect(wrapper.attributes("data-os")).toMatch(/^(mac|win)$/)
  })

  it("终端 pane：原生 pop-up 列出检测到的终端、切换即持久化", async () => {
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

  it("网络 pane：来源透明化 + 状态行 + 测试结果 + 绕过编辑器 + 服务开关", async () => {
    const wrapper = mount(SettingsWindow)
    await flushPromises()
    // 懒加载：激活前不拉网络设置
    expect(api.networkSettings).not.toHaveBeenCalled()

    await paneButton(wrapper, t("settings.paneNetwork")).trigger("click")
    await flushPromises()
    expect(api.networkSettings).toHaveBeenCalled()
    // Auto 来源透明化：shell 检出值 + 系统代理未设置（置灰行）
    expect(wrapper.text()).toContain(t("settings.autoShellRow"))
    expect(wrapper.text()).toContain("127.0.0.1:20501")
    expect(wrapper.text()).toContain(t("settings.notSet"))
    // 状态行：正在使用 + 来源小字
    expect(wrapper.text()).toContain(t("settings.statusUsing", { host: "127.0.0.1:20501" }))
    expect(wrapper.text()).toContain(t("settings.fromShell"))

    // 测试连接：结果行就地展开（连通 + 耗时）
    const testBtn = wrapper.findAll("button").find((b) => b.text().includes(t("settings.testConn")))
    if (!testBtn) throw new Error("测试按钮未渲染")
    await testBtn.trigger("click")
    await flushPromises()
    expect(api.networkTestProxy).toHaveBeenCalledWith({ mode: "auto" })
    expect(wrapper.text()).toContain(t("settings.connVia", { host: "127.0.0.1:20501" }))

    // 绕过列表：锁定三项在场；Enter 添加即持久化
    expect(wrapper.text()).toContain("localhost")
    const bypassInput = wrapper.find<HTMLInputElement>(
      `input[aria-label="${t("settings.bypassAdd")}"]`,
    )
    await bypassInput.setValue("*.corp.com")
    await bypassInput.trigger("keydown", { key: "Enter" })
    await flushPromises()
    expect(api.networkSet).toHaveBeenCalledWith(expect.objectContaining({ bypass: ["*.corp.com"] }))
    // 添加了绕过条目 + 服务未开 → 不出重启提示；服务开关在场
    expect(wrapper.text()).not.toContain(t("settings.noteNeedRestart", { n: 2 }))
    expect(wrapper.find(".set-sw").attributes("aria-checked")).toBe("false")

    // 打开服务开关 → 有运行中服务 → 重启提示 + 重启按钮；点击后提示消散
    await wrapper.find(".set-sw").trigger("click")
    await flushPromises()
    expect(api.networkSet).toHaveBeenLastCalledWith(
      expect.objectContaining({ pass_to_services: true }),
    )
    expect(wrapper.text()).toContain(t("settings.noteNeedRestart", { n: 2 }))
    const restartBtn = wrapper
      .findAll("button")
      .find((b) => b.text() === t("settings.restartN", { n: 2 }))
    if (!restartBtn) throw new Error("重启按钮未渲染")
    await restartBtn.trigger("click")
    await flushPromises()
    expect(api.networkRestartRunning).toHaveBeenCalled()
    expect(wrapper.text()).not.toContain(t("settings.noteNeedRestart", { n: 2 }))
  })

  it("AI 接入 pane：MCP 行式信息 + 片段随客户端切换（组下说明跟随）", async () => {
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
