import { mount } from "@vue/test-utils"
import { createPinia, setActivePinia } from "pinia"
import { beforeEach, describe, expect, it, vi } from "vitest"
import CliToolsPane from "@/components/CliToolsPane.vue"
import type { CliEntry, CliSnapshot, CliTool } from "@/lib/cliTypes"
import { t } from "@/lib/i18n"
import { api } from "@/lib/commands"
import { useCliToolsStore } from "@/stores/clitools"

// Tauri IPC / 事件层 mock：组件单测不触碰真实壳
vi.mock("@tauri-apps/api/event", () => ({
  listen: vi.fn(async () => () => {}),
}))
vi.mock("@tauri-apps/plugin-clipboard-manager", () => ({
  writeText: vi.fn(async () => {}),
}))
vi.mock("@/lib/opener", () => ({
  revealInFinder: vi.fn(async () => {}),
  openExternal: vi.fn(async () => {}),
}))
vi.mock("@/lib/commands", () => ({
  api: {
    cliSnapshot: vi.fn(async () => ({ tools: [], seq: 0 })),
    cliRescan: vi.fn(async () => true),
    cliCheckUpdates: vi.fn(async () => {}),
    cliSetUser: vi.fn(async () => {}),
  },
}))

type EntryFixture = Partial<Omit<CliEntry, "tool">> & { tool?: Partial<CliTool> }

/** 构造快照条目：tool 片段先并入底版，再展开外层字段（顺序错了会让片段覆盖整只 tool） */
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
      last_used_at_ms: Date.now() - 1000,
      attribution: { kind: "agent", agent: "Claude Code" },
      ...tool,
    },
    status: "update_available",
    pinned: false,
    ...rest,
  } as CliEntry
}

beforeEach(() => {
  setActivePinia(createPinia())
  vi.clearAllMocks()
})

describe("CliToolsPane 渲染", () => {
  it.each(["card", "list"] as const)(
    "挂载不崩（%s 视图，覆盖各状态/来源/归因）",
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
            status: "rarely_used",
            pinned: true,
            note: "备注",
            tool: {
              key: "c:b:b",
              name: "b",
              source: "cargo",
              attribution: { kind: "inferred", evidence: "brew install b" },
            },
          }),
          entry({ status: "ignored" }),
          entry({ status: "recently_installed", tool: { attribution: { kind: "manual" } } }),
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

  it("详情浮层与归因修正 sheet 打开不崩", async () => {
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
    // 点第一张卡片进详情（卡片为 article，键盘 Enter 同路径）
    const card = wrapper.find("article")
    await card.trigger("click")
    expect(wrapper.text()).toContain(t("cli.infoSource"))
    // 打开归因修正 sheet（Teleport 到 body，不在 wrapper 树内）
    const fixBtn = wrapper.findAll("button").find((b) => b.text() === "修正")
    await fixBtn?.trigger("click")
    await new Promise((r) => setTimeout(r, 0))
    expect(document.body.textContent).toContain("修正安装归因")
    wrapper.unmount()
  })
})
