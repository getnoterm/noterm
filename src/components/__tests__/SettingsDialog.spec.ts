import { flushPromises, mount } from "@vue/test-utils"
import { createPinia, setActivePinia } from "pinia"
import { beforeEach, describe, expect, it, vi } from "vitest"
import SettingsDialog from "@/components/SettingsDialog.vue"
import { api } from "@/lib/commands"
import { t } from "@/lib/i18n"

vi.mock("@tauri-apps/plugin-clipboard-manager", () => ({
  writeText: vi.fn(async () => {}),
}))
vi.mock("@/lib/commands", () => ({
  api: {
    mcpInfo: vi.fn(async () => ({ port: 19858, token: "x".repeat(32), bin_path: "/mcp" })),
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

describe("SettingsDialog 终端 section", () => {
  it("下拉列出检测到的终端、当前默认选中，切换即持久化", async () => {
    const wrapper = mount(SettingsDialog, { attachTo: document.body })
    await flushPromises()

    // 读取清单 + 默认值回填（对话框 Teleport 到 body，不在 wrapper 树内）
    expect(api.terminalList).toHaveBeenCalled()
    const select = document.body.querySelector<HTMLSelectElement>(
      `select[aria-label="${t("settings.terminal")}"]`,
    )
    if (!select) throw new Error("终端下拉未渲染")
    expect(Array.from(select.options).map((o) => o.text)).toEqual(["Terminal", "iTerm2"])
    expect(select.value).toBe("Terminal")

    // 切换默认终端 → 壳层持久化（原生 select 的 change 事件驱动 v-model）
    select.value = "iTerm"
    select.dispatchEvent(new Event("change"))
    await flushPromises()
    expect(api.terminalSetDefault).toHaveBeenCalledWith("iTerm")
    wrapper.unmount()
  })
})
