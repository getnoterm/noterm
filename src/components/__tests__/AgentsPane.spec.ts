import { mount } from "@vue/test-utils"
import { createPinia, setActivePinia } from "pinia"
import { beforeEach, describe, expect, it, vi } from "vitest"
import CliToolsPane from "@/components/CliToolsPane.vue"
import ProjectSidebar from "@/components/ProjectSidebar.vue"
import type { CliEntry, CliSnapshot, CliTool } from "@/lib/cliTypes"
import { api } from "@/lib/commands"
import { t } from "@/lib/i18n"
import { popupNativeMenu } from "@/lib/nativeMenu"
import { useCliToolsStore } from "@/stores/clitools"

// Tauri IPC / 事件层 mock（CliToolsPane.spec 同款骨架，细节注释见彼处）
const eventListeners: Array<{ event: string; handler: (e: { payload: unknown }) => void }> = []
vi.mock("@tauri-apps/api/event", () => ({
  listen: vi.fn(async (event: string, handler: (e: { payload: unknown }) => void) => {
    eventListeners.push({ event, handler })
    return () => {}
  }),
}))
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

/** 构造 Agent 域常用条目：默认是名录命中的 codex 形态 */
function agentEntry(partial: EntryFixture = {}): CliEntry {
  const { tool, ...rest } = partial
  return {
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
    checkable: true,
    pinned: false,
    ...rest,
  } as CliEntry
}

/** 普通工具条目（默认无 Agent 识别） */
function toolEntry(partial: EntryFixture = {}): CliEntry {
  const { tool, ...rest } = partial
  return {
    tool: {
      key: "brew:gh:gh",
      name: "gh",
      path: "/opt/homebrew/bin/gh",
      source: "homebrew",
      package: "gh",
      version: "2.97.0",
      installed_at_ms: Date.now() - 40 * 86_400_000,
      attribution: { kind: "agent", agent: "Codex", at_ms: Date.now() - 40 * 86_400_000 },
      ...tool,
    },
    status: "not_checked",
    checkable: true,
    pinned: false,
    ...rest,
  } as CliEntry
}

beforeEach(() => {
  setActivePinia(createPinia())
  vi.clearAllMocks()
  eventListeners.length = 0
})

async function mountAgents(
  tools: CliEntry[],
  filter = "all",
  domain: "tools" | "agents" = "agents",
): Promise<ReturnType<typeof mount>> {
  // 每次挂载用全新 pinia：同测试内多次挂载共享 store 会让 init() 早退、
  // 上一份快照残留（工具详情增强行用例实测踩过）
  setActivePinia(createPinia())
  vi.mocked(api.cliSnapshot).mockResolvedValue({ tools, seq: 1 } as CliSnapshot)
  const store = useCliToolsStore()
  await store.init()
  const wrapper = mount(CliToolsPane, {
    props: { search: "", filter, viewForm: "card", domain },
    attachTo: document.body,
  })
  await new Promise((r) => setTimeout(r, 0))
  return wrapper
}

describe("Agents 域清单（CliToolsPane domain=agents）", () => {
  it("列表只渲染识别出的 Agent；filter=updatable/ai 在子集内再过滤", async () => {
    const wrapper = await mountAgents([
      agentEntry(),
      agentEntry({
        status: "update_available",
        tool: {
          key: "npm:@google/gemini-cli:gemini",
          name: "gemini",
          package: "@google/gemini-cli",
        },
      }),
      agentEntry({
        tool: {
          key: "npm:askdev:askdev",
          name: "askdev",
          package: "askdev",
          agent_confidence: "known",
          attribution: { kind: "agent", agent: "Codex" },
        },
      }),
      toolEntry(), // 普通 tool：无 agent_confidence，不出现在 Agent 域
      toolEntry({
        tool: {
          key: "npm:x:x",
          name: "x",
          attribution: { kind: "agent", agent: "Codex" },
        },
      }),
    ])
    const names = wrapper.findAll("article").map((a) => a.text())
    expect(names).toHaveLength(3)
    expect(wrapper.text()).toContain("codex")
    expect(wrapper.text()).toContain("gemini")
    expect(wrapper.text()).toContain("askdev")
    expect(wrapper.text()).not.toContain("gh")
    wrapper.unmount()

    // updatable：只剩有新版本的 Agent
    const upd = await mountAgents(
      [
        agentEntry(),
        agentEntry({
          status: "update_available",
          tool: { key: "npm:g:g", name: "g", package: "g" },
        }),
      ],
      "updatable",
    )
    expect(upd.findAll("article")).toHaveLength(1)
    upd.unmount()

    // ai：只剩归因为 AI 安装的 Agent（attribution agent/manual_ai）
    const ai = await mountAgents(
      [
        agentEntry(),
        agentEntry({
          tool: {
            key: "npm:askdev:askdev",
            name: "askdev",
            package: "askdev",
            agent_confidence: "known",
            attribution: { kind: "agent", agent: "Codex" },
          },
        }),
      ],
      "ai",
    )
    expect(ai.findAll("article")).toHaveLength(1)
    expect(ai.text()).toContain("askdev")
    ai.unmount()
  })

  it("空态文案按三态分流：无 Agent / 无命中（搜索词进入文案）", async () => {
    // 有工具但没有 Agent
    const noAgents = await mountAgents([toolEntry()])
    expect(noAgents.text()).toContain(t("agents.emptyTitle"))
    noAgents.unmount()

    // 有 Agent 但搜索无命中
    const noMatch = await mountAgents([agentEntry()], "all")
    await noMatch.setProps({ search: "zzz不存在的" })
    expect(noMatch.text()).toContain(t("agents.noMatch", { query: "zzz不存在的" }))
    noMatch.unmount()
  })

  it("详情反向索引：归因为该 Agent 的工具成行，行点击 emit open-tool 跳工具详情", async () => {
    const wrapper = await mountAgents([
      agentEntry(),
      toolEntry(), // attribution agent "Codex" —— 整词命中 codex
      toolEntry({
        status: "up_to_date",
        tool: {
          key: "npm:chalk:chalk",
          name: "chalk",
          package: "chalk",
          // 词边界感知的前缀匹配（2026-09-28 评审 P2-4）：品牌词开头命中。
          // 注意旧"互含"形态 "OpenAI Codex" 已不再命中（品牌不在句首，
          // 跨位认领是误配源——见下方反向断言与 lib/agentMatch.ts）
          attribution: { kind: "agent", agent: "Codex CLI" },
        },
      }),
      toolEntry({
        tool: {
          key: "npm:other:other",
          name: "other",
          attribution: { kind: "agent", agent: "Claude Code" }, // 别家 Agent，不进清单
        },
      }),
      toolEntry({
        tool: {
          key: "npm:brandless:brandless",
          name: "brandless",
          // 非品牌词开头的上报名不认领（评审点名收紧："code"⊄"Claude Code"
          // 同构——词形相等但不在开头，不足以跨位认领）
          attribution: { kind: "agent", agent: "OpenAI Codex" },
        },
      }),
      toolEntry({
        tool: {
          key: "npm:mine:mine",
          name: "mine",
          attribution: { kind: "manual" }, // 非上报归因，不进清单
        },
      }),
    ])
    await wrapper.find("article").trigger("click")
    expect(wrapper.text()).toContain(t("agents.installedBy"))

    // 反向索引行：gh + chalk（Codex / Codex CLI 命中），无 other/brandless/mine
    const section = wrapper.findAll("h3").find((h) => h.text() === t("agents.installedBy"))
    expect(section).toBeTruthy()
    const list = section?.element.parentElement
    expect(list?.textContent).toContain("gh")
    expect(list?.textContent).toContain("chalk")
    expect(list?.textContent).not.toContain("other")
    expect(list?.textContent).not.toContain("brandless")
    expect(list?.textContent).not.toContain("mine")

    // 行可点：跳工具详情（emit open-tool，App 侧切域 + openToolDetail）
    const row = wrapper.find('button[title="gh"]')
    expect(row.exists()).toBe(true)
    await row.trigger("click")
    const events = wrapper.emitted("open-tool")
    expect(events).toBeTruthy()
    expect(events?.at(-1)?.[0]).toBe("brew:gh:gh")
    wrapper.unmount()
  })

  it("反向索引空态：诚实陈述，不出引导语", async () => {
    const wrapper = await mountAgents([
      agentEntry(),
      toolEntry({
        tool: { attribution: { kind: "agent", agent: "Claude Code" } },
      }),
    ])
    await wrapper.find("article").trigger("click")
    expect(wrapper.text()).toContain(t("agents.installedByEmpty"))
    wrapper.unmount()
  })

  it("跨域跳转落位：openToolDetail 在详情态直达目标（详情→详情），清单态走常规形变", async () => {
    const wrapper = await mountAgents([agentEntry(), toolEntry({ status: "up_to_date" })])
    await wrapper.find("article").trigger("click") // 打开 codex 详情
    expect(wrapper.text()).toContain(t("cli.infoSource"))
    // 挂载助手返回类型擦除了组件实例类型，这里取 expose 的方法位形
    const vm = wrapper.vm as unknown as { openToolDetail: (key: string) => Promise<void> }

    // 详情态直达 gh：详情标题切换（同名锚点交叉淡化由 VT 编排，组件测试只验证状态）
    await vm.openToolDetail("brew:gh:gh")
    await new Promise((r) => setTimeout(r, 0))
    const ctx = wrapper.emitted("detail-change")?.at(-1)?.[0] as { name: string }
    expect(ctx.name).toBe("gh")
    // 同键直达是幂等空操作
    await vm.openToolDetail("brew:gh:gh")
    const ctx2 = wrapper.emitted("detail-change")?.at(-1)?.[0] as { name: string }
    expect(ctx2.name).toBe("gh")
    wrapper.unmount()

    // 清单态（无详情打开）→ 走常规 openDetail 路径
    const wrapper2 = await mountAgents([agentEntry(), toolEntry()])
    const vm2 = wrapper2.vm as unknown as { openToolDetail: (key: string) => Promise<void> }
    await vm2.openToolDetail("brew:gh:gh")
    await new Promise((r) => setTimeout(r, 0))
    const ctx3 = wrapper2.emitted("detail-change")?.at(-1)?.[0] as { name: string }
    expect(ctx3.name).toBe("gh")
    wrapper2.unmount()
  })
})

describe("工具详情增强行（两域共用）", () => {
  async function openDetailWith(tool: Partial<CliTool>) {
    const wrapper = await mountAgents([agentEntry({ tool })])
    await wrapper.find("article").trigger("click")
    return wrapper
  }

  it("简介/License/文件大小/代码签名：有值渲染、无值不占行", async () => {
    const full = await openDetailWith({
      description: "OpenAI 的编程 Agent 命令行",
      license: "Apache-2.0",
      file_size: 18_874_368,
      code_signed: true,
    })
    expect(full.text()).toContain("OpenAI 的编程 Agent 命令行")
    expect(full.text()).toContain(t("cli.infoLicense"))
    expect(full.text()).toContain("Apache-2.0")
    expect(full.text()).toContain(t("cli.infoFileSize"))
    expect(full.text()).toContain("18 MB")
    expect(full.text()).toContain(t("cli.infoCodeSigned"))
    expect(full.text()).toContain(t("cli.codeSigned"))
    full.unmount()

    // 空值：全部不渲染（不留"未知"占位行）
    const bare = await openDetailWith({})
    expect(bare.text()).not.toContain(t("cli.infoLicense"))
    expect(bare.text()).not.toContain(t("cli.infoFileSize"))
    expect(bare.text()).not.toContain(t("cli.infoCodeSigned"))
    bare.unmount()
  })

  it("代码签名双态：未签名=警告点+文字（None 不渲染）", async () => {
    const unsigned = await openDetailWith({ code_signed: false, file_size: 1024 })
    expect(unsigned.text()).toContain(t("cli.codeUnsigned"))
    expect(unsigned.text()).not.toContain(t("cli.codeSigned"))
    const badge = unsigned.findAll("span").find((s) => s.text() === t("cli.codeUnsigned"))
    expect(badge?.attributes("class")).toContain("text-status-warning-deep")
    unsigned.unmount()

    // code_signed 未探得（undefined）：行不渲染，大小照常
    const unknownSign = await openDetailWith({ file_size: 2048 })
    expect(unknownSign.text()).not.toContain(t("cli.infoCodeSigned"))
    expect(unknownSign.text()).toContain("2 KB")
    unknownSign.unmount()
  })

  it("文件大小格式化：KB/MB/GB 递进", async () => {
    const w = await openDetailWith({ file_size: 512 * 1024 * 1024 })
    expect(w.text()).toContain("512 MB")
    w.unmount()
    const w2 = await openDetailWith({ file_size: 3_221_225_472 })
    expect(w2.text()).toContain("3 GB")
    w2.unmount()
  })
})

describe("Agent 识别的人工兜底（右键菜单 → cli_set_user kind）", () => {
  it("未标记时给两个方向；标记后只给恢复自动识别", async () => {
    const wrapper = await mountAgents([agentEntry()])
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

  it("已人工标记（kind 有值）→ 菜单只出恢复自动识别，点击走 clear_kind", async () => {
    const wrapper = await mountAgents([agentEntry({ kind: "tool" })])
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

describe("侧栏 Agents 域分组", () => {
  it("三组带计数、激活态随 agentsFilter、点选 emit selectAgents（再点取消回 all）", async () => {
    setActivePinia(createPinia())
    const wrapper = mount(ProjectSidebar, {
      props: {
        activeDomain: "agents",
        totalCount: 0,
        tags: [],
        stacks: [],
        filter: { group: "all", value: "all" },
        agentsCount: 3,
        agentsUpdatable: 1,
        agentsAi: 2,
        agentsFilter: "all",
      },
      attachTo: document.body,
    })
    await new Promise((r) => setTimeout(r, 0))
    // 三组：全部 Agent / 可更新 / AI 安装（复用工具域的可更新/AI 文案）
    expect(wrapper.text()).toContain(t("agents.navAll"))
    expect(wrapper.text()).toContain(t("cli.navUpdatable"))
    expect(wrapper.text()).toContain(t("cli.navAiInstalled"))
    // 计数尾随
    expect(wrapper.find('[data-nav-key="agent:all"] .nav-count').text()).toBe("3")
    expect(wrapper.find('[data-nav-key="agent:updatable"] .nav-count').text()).toBe("1")
    expect(wrapper.find('[data-nav-key="agent:ai"] .nav-count').text()).toBe("2")
    // 工具域分组不渲染（单域可见）
    expect(wrapper.text()).not.toContain(t("cli.navAll"))

    // 点「可更新」→ emit selectAgents；再点同项 → 取消回 all
    await wrapper.find('[data-nav-key="agent:updatable"]').trigger("click")
    let events = wrapper.emitted("selectAgents")
    expect(events?.at(-1)?.[0]).toBe("updatable")
    await wrapper.setProps({ agentsFilter: "updatable" })
    await wrapper.find('[data-nav-key="agent:updatable"]').trigger("click")
    events = wrapper.emitted("selectAgents")
    expect(events?.at(-1)?.[0]).toBe("all")
    wrapper.unmount()
  })
})

describe("详情态 ⋯ 菜单的 Agent 标记（2026-09-28 评审 P1-2）", () => {
  async function openCodexDetail(entry: CliEntry) {
    const wrapper = await mountAgents([entry])
    await wrapper.find("article").trigger("click")
    await new Promise((r) => setTimeout(r, 0))
    return wrapper
  }

  it("detail-change 携带 agentState 三态：none / auto / manual（TitleBar ⋯ 菜单据此出项）", async () => {
    // auto：名录识别、无人工标记
    const auto = await openCodexDetail(agentEntry())
    const autoCtx = wrapperCtx(auto)
    expect(autoCtx.agentState).toBe("auto")
    auto.unmount()

    // none：无识别、无标记——这种条目不在 Agent 清单里（kind=tool 一票
    // 否决后已离开 agents 子集），在工具域打开详情验证
    const none = await mountAgents(
      [toolEntry({ tool: { agent_confidence: undefined } })],
      "all",
      "tools",
    )
    await none.find("article").trigger("click")
    await new Promise((r) => setTimeout(r, 0))
    expect(wrapperCtx(none).agentState).toBe("none")
    none.unmount()

    // manual：人工标记在场（kind 有值即 manual，无论方向）
    const manual = await openCodexDetail(agentEntry({ kind: "agent" }))
    expect(wrapperCtx(manual).agentState).toBe("manual")
    manual.unmount()
  })

  it("暴露的详情标记方法走同一写入口（kind / clear_kind）", async () => {
    const wrapper = await openCodexDetail(agentEntry())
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

  function wrapperCtx(wrapper: ReturnType<typeof mount>) {
    return wrapper.emitted("detail-change")?.at(-1)?.[0] as { agentState: string }
  }
})

describe("识别方式信息行（2026-09-28 评审 P2-6）", () => {
  it("agent_confidence 有值渲染对应文案；None 不渲染（未知留尊严）", async () => {
    // 识别只剩 manual（人工标记）/ known（内置名录）两态——依赖嗅探已按
    // 2026-09-29 裁定删除，引擎不再产出 sniffed
    for (const [confidence, label] of [
      ["manual", t("cli.agentConfManual")],
      ["known", t("cli.agentConfKnown")],
    ] as const) {
      const wrapper = await mountAgents([agentEntry({ tool: { agent_confidence: confidence } })])
      await wrapper.find("article").trigger("click")
      expect(wrapper.text()).toContain(t("cli.infoAgentConfidence"))
      expect(wrapper.text()).toContain(label)
      wrapper.unmount()
    }

    // None：不渲染（未知留尊严）——非 Agent 条目在工具域打开详情
    const bare = await mountAgents(
      [toolEntry({ tool: { agent_confidence: undefined } })],
      "all",
      "tools",
    )
    await bare.find("article").trigger("click")
    expect(bare.text()).not.toContain(t("cli.infoAgentConfidence"))
    bare.unmount()
  })
})
