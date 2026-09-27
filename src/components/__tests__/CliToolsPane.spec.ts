import { flushPromises, mount } from "@vue/test-utils"
import { createPinia, setActivePinia } from "pinia"
import { beforeEach, describe, expect, it, vi } from "vitest"
import CliToolsPane from "@/components/CliToolsPane.vue"
import type { CliActionLog, CliEntry, CliSnapshot, CliTool } from "@/lib/cliTypes"
import { api } from "@/lib/commands"
import { t } from "@/lib/i18n"
import { popupNativeMenu } from "@/lib/nativeMenu"
import { useCliToolsStore } from "@/stores/clitools"
import { useToastsStore } from "@/stores/toasts"

// Tauri IPC / 事件层 mock：组件单测不触碰真实壳。监听器捕获进数组——
// 测试可模拟 Rust 侧事件广播（cli-action-log 等）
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
      // 暴露给测试侧：直接调用 onAction 模拟菜单选中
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
  eventListeners.length = 0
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
            status: "up_to_date",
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
    // 详情语境上报 TitleBar（返回键与操作组驻标题栏的依据）；brew + 有新版本
    // → canUpdate/canUninstall（更新按钮与卸载菜单的显示条件）
    const last = wrapper.emitted("detail-change")?.at(-1)?.[0]
    expect(last).toMatchObject({
      name: "demo",
      checking: false,
      ignored: false,
      canUpdate: true,
      canUninstall: true,
    })
    // 打开归因修正 sheet（入口在 TitleBar ⋯ 菜单，测试走 expose；
    // Teleport 到 body，不在 wrapper 树内）
    await wrapper
      .findAll("button")
      .find((b) => b.attributes("title") === t("cli.attribEditHint"))
      ?.trigger("click")
    await new Promise((r) => setTimeout(r, 0))
    expect(document.body.textContent).toContain("修正安装归因")
    wrapper.unmount()
    // 卸载自清：TitleBar 不残留在详情态
    const afterUnmount = wrapper.emitted("detail-change")?.at(-1)?.[0]
    expect(afterUnmount).toBeNull()
  })

  it("归因修正：选项是一组贴在一起的单选段，选 AI 出 Agent 名输入框", async () => {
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

  it("备注即点即编：点击占位进入输入，失焦自动保存（无保存按钮）", async () => {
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
    await input.setValue("公司内部工具")
    await input.trigger("blur")
    await flushPromises()
    expect(api.cliSetUser).toHaveBeenCalledWith("npm:demo:demo", { note: "公司内部工具" })
  })

  it("卡片 ⟳ 只检查该工具（携带身份键），不是全量", async () => {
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
    const checkBtn = wrapper.find(".control-btn")
    expect(checkBtn.exists()).toBe(true)
    await checkBtn.trigger("click")
    await flushPromises()
    expect(api.cliCheckUpdates).toHaveBeenCalledWith("npm:demo:demo")
  })

  it("Space 激活卡片（role=button 语义：不只 Enter）", async () => {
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
    const card = wrapper.find("article")
    expect(card.attributes("role")).toBe("button")
    await card.trigger("keydown", { key: " " })
    await new Promise((r) => setTimeout(r, 0))
    expect(wrapper.text()).toContain(t("cli.infoSource")) // Space 与 Enter 同路径进详情
  })

  it("归因 sheet：window 级 Esc 关闭 sheet，且不连带关掉详情", async () => {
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

    // sheet Teleport 到 body，Esc 必须由 window 级监听接住（挂 pane 根 div
    // 收不到——2026-09-27 评审修复）；同时 pane 的详情关闭监听须放行
    window.dispatchEvent(new KeyboardEvent("keydown", { key: "Escape" }))
    await new Promise((r) => setTimeout(r, 0))
    expect(document.body.textContent).not.toContain(t("cli.attrFixTitle"))
    expect(wrapper.text()).toContain(t("cli.infoSource")) // sheet 的 Esc 不吃掉详情
    wrapper.unmount()
  })

  it("右键菜单：状态动作置顶/危险沉底，终端动作携带二进制目录", async () => {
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
    // 与项目域右键同构：状态动作置顶（检查/更新）→ 查看/打开 → 配置 → 卸载沉底
    expect(ids[0]).toBe("check")
    expect(ids[1]).toBe("update")
    expect(ids).toContain("terminal")
    expect(ids).toContain("reveal")
    expect(ids).toContain("copyPath")
    expect(ids).toContain("pin")
    expect(ids).toContain("ignore")
    expect(ids.at(-1)).toBe("uninstall") // 危险动作沉底
    expect(ids).not.toContain("copyInstall") // 无安装命令原文时不出现
    const terminalItem = entries.find((e) => e.id === "terminal")
    expect(terminalItem?.disabled).toBeFalsy()

    // 选中「在终端中打开」→ 携带二进制所在目录（目录语义）
    const onAction = (popupNativeMenu as unknown as { lastAction: (id: string) => void }).lastAction
    onAction("terminal")
    await flushPromises()
    expect(api.terminalOpen).toHaveBeenCalledWith("/opt/homebrew/bin")
    wrapper.unmount()
  })

  it("无匹配文案说「工具」而不是复用项目域的「项目」", async () => {
    vi.mocked(api.cliSnapshot).mockResolvedValue({
      tools: [entry()],
      seq: 1,
    } as CliSnapshot)
    const store = useCliToolsStore()
    await store.init()
    const wrapper = mount(CliToolsPane, {
      props: { search: "zzz不存在的工具", filter: "all", viewForm: "card" },
    })
    await new Promise((r) => setTimeout(r, 0))
    expect(wrapper.text()).toContain(t("cli.noMatch", { query: "zzz不存在的工具" }))
  })
})

it("卸载两步确认：expose 触发 → ConfirmDialog → 确认走 cli_run_action", async () => {
  vi.mocked(api.cliSnapshot).mockResolvedValue({ tools: [entry()], seq: 1 } as CliSnapshot)
  const store = useCliToolsStore()
  await store.init()
  const wrapper = mount(CliToolsPane, {
    props: { search: "", filter: "all", viewForm: "card" },
    attachTo: document.body,
  })
  await new Promise((r) => setTimeout(r, 0))
  await wrapper.find("article").trigger("click")
  // 第一步意图（⋯ 菜单项的等价入口）→ 确认框出现（危险语义）
  wrapper.vm.confirmUninstallSelected()
  await new Promise((r) => setTimeout(r, 0))
  expect(document.body.textContent).toContain("卸载 demo？")
  expect(document.body.textContent).toContain("此操作不可撤销")
  // 第二步：确认 → cli_run_action(key, uninstall)
  const confirmBtn = Array.from(document.body.querySelectorAll("button")).find((b) =>
    b.textContent?.includes("卸载"),
  )
  confirmBtn?.dispatchEvent(new Event("click"))
  await new Promise((r) => setTimeout(r, 0))
  await Promise.resolve()
  expect(api.cliRunAction).toHaveBeenCalledWith("npm:demo:demo", "uninstall")
  wrapper.unmount()
})

it("动作边界：已忽略不出更新按钮语义、独立二进制无卸载、取消确认不执行", async () => {
  // ignored：状态非 update_available → canUpdate 关，但卸载仍可用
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
  // 第一张卡（demo，brew+ignored）：canUpdate 关
  await wrapper.findAll("article")[0].trigger("click")
  let ctx = wrapper.emitted("detail-change")?.at(-1)?.[0]
  expect(ctx).toMatchObject({ canUpdate: false, canUninstall: true })
  await wrapper.vm.closeDetail()
  // 第二张卡（standalone）：无包语义 → 两个动作都不可用
  await wrapper.findAll("article")[1].trigger("click")
  ctx = wrapper.emitted("detail-change")?.at(-1)?.[0]
  expect(ctx).toMatchObject({ canUpdate: false, canUninstall: false })
  // 取消确认：不打 cli_run_action
  wrapper.vm.confirmUninstallSelected()
  await new Promise((r) => setTimeout(r, 0))
  const cancel = Array.from(document.body.querySelectorAll("button")).find((b) =>
    b.textContent?.includes("取消"),
  )
  cancel?.dispatchEvent(new Event("click"))
  await new Promise((r) => setTimeout(r, 0))
  expect(api.cliRunAction).not.toHaveBeenCalled()
  wrapper.unmount()
})

describe("CliToolsPane 动作反馈（状态徽章位就近提示）", () => {
  /** 可变快照：模拟引擎事件回流后的状态推进 */
  function mutableSnapshot() {
    const base = entry()
    const snap = { tools: [base], seq: 1, running_actions: {} } as CliSnapshot
    vi.mocked(api.cliSnapshot).mockImplementation(async () => structuredClone(snap) as CliSnapshot)
    return snap
  }

  it("更新执行中：状态徽章位转 spinner（更新中…）、⟳ 禁用", async () => {
    const snap = mutableSnapshot()
    snap.running_actions = { "npm:demo:demo": "update" }
    const store = useCliToolsStore()
    await store.init()
    const wrapper = mount(CliToolsPane, {
      props: { search: "", filter: "all", viewForm: "card" },
    })
    await new Promise((r) => setTimeout(r, 0))
    expect(wrapper.text()).toContain(t("cli.updating"))
    const checkBtn = wrapper.find(".control-btn")
    expect((checkBtn.element as HTMLButtonElement).disabled).toBe(true)
    wrapper.unmount()
  })

  it("检查：徽章位转检测中，落地后回到结果徽章（无关引用变化不误判、无 toast）", async () => {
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

    // 点卡片 ⟳：徽章位进入检测中
    await wrapper.find(".control-btn").trigger("click")
    await flushPromises()
    expect(api.cliCheckUpdates).toHaveBeenCalledWith("npm:demo:demo")
    expect(wrapper.text()).toContain(t("cli.checking"))

    // 无关事件回流（checked_at/latest 均未变，仅引用变化）：仍检测中、不 toast
    snap.seq = 2
    await store.refresh()
    await new Promise((r) => setTimeout(r, 0))
    expect(wrapper.text()).toContain(t("cli.checking"))
    expect(toasts.items).toHaveLength(0)

    // 结果落地（checked_at 刷新 + latest 变化）：回到结果徽章，检测中消失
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

  it("动作输出卡：执行中/失败可见，成功随 end 收起，失败可手动关闭", async () => {
    mutableSnapshot()
    const store = useCliToolsStore()
    await store.init()
    const wrapper = mount(CliToolsPane, {
      props: { search: "", filter: "all", viewForm: "card" },
    })
    await new Promise((r) => setTimeout(r, 0))
    await wrapper.find("article").trigger("click")
    await flushPromises()

    // 冷开回填不对称：成功过的留档不建卡（结局由徽章位呈现）
    vi.mocked(api.cliActionLog).mockResolvedValue({
      kind: "update",
      running: false,
      ok: true,
      text: "Upgrading demo…\nDone",
    } as CliActionLog)
    await store.backfillActionLog("npm:demo:demo")
    await new Promise((r) => setTimeout(r, 0))
    expect(wrapper.text()).not.toContain(t("cli.actionLogTitle"))

    // 实时事件：begin 重置 + 块追加 → 执行中可见
    const emitLog = eventListeners.find((l) => l.event === "cli-action-log")?.handler
    expect(emitLog).toBeTruthy()
    const key = "npm:demo:demo"
    emitLog?.({ payload: { key, kind: "check", text: "", running: true, ok: null } })
    await new Promise((r) => setTimeout(r, 0))
    emitLog?.({ payload: { key, kind: "check", text: "probe 1.2.3", running: true, ok: null } })
    await new Promise((r) => setTimeout(r, 0))
    expect(wrapper.text()).toContain(t("cli.actionLogTitle"))
    expect(wrapper.text()).toContain("probe 1.2.3")

    // 成功 end（ok=true）：卡收起，结果交给徽章位
    emitLog?.({ payload: { key, kind: "check", text: "", running: false, ok: true } })
    await new Promise((r) => setTimeout(r, 0))
    expect(wrapper.text()).not.toContain(t("cli.actionLogTitle"))

    // 失败 end（ok=false）：卡长驻 + 失败标记；× 手动关闭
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

  it("帮助手册：默认不出，点 📖 实时拉全文，再点收起", async () => {
    mutableSnapshot()
    const store = useCliToolsStore()
    await store.init()
    const wrapper = mount(CliToolsPane, {
      props: { search: "", filter: "all", viewForm: "card" },
    })
    await new Promise((r) => setTimeout(r, 0))
    await wrapper.find("article").trigger("click")
    await flushPromises()

    // 默认不展示任何子命令/手册内容
    expect(wrapper.text()).not.toContain(t("cli.helpManual"))
    expect(api.cliFetchHelp).not.toHaveBeenCalled()

    // 点开（TitleBar 📖 经 App 路由到 expose）→ 实时拉取全文
    vi.mocked(api.cliFetchHelp).mockResolvedValue(
      "Usage: demo [options]\nCommands:\n  start    Start demo",
    )
    await wrapper.vm.toggleHelpManual()
    await flushPromises()
    expect(api.cliFetchHelp).toHaveBeenCalledWith("npm:demo:demo")
    expect(wrapper.text()).toContain(t("cli.helpManual"))
    expect(wrapper.text()).toContain("Usage: demo [options]")
    expect(wrapper.text()).toContain("start    Start demo")

    // 再点收起
    await wrapper.vm.toggleHelpManual()
    await new Promise((r) => setTimeout(r, 0))
    expect(wrapper.text()).not.toContain(t("cli.helpManual"))

    // 失败态：面板内呈现不可用文案，不静默
    vi.mocked(api.cliFetchHelp).mockRejectedValue(new Error("no help"))
    await wrapper.vm.toggleHelpManual()
    await flushPromises()
    expect(wrapper.text()).toContain(t("cli.helpUnavailable"))
    wrapper.unmount()
  })

  it("更新完成：徽章位回到已是最新（终态就近呈现，无 toast）", async () => {
    const snap = mutableSnapshot()
    const store = useCliToolsStore()
    await store.init()
    const toasts = useToastsStore()
    const wrapper = mount(CliToolsPane, {
      props: { search: "", filter: "all", viewForm: "card" },
    })
    await new Promise((r) => setTimeout(r, 0))

    // 右键菜单「更新」→ 引擎完成（promise resolve）→ 事件回流翻终态徽章
    await wrapper.find("article").trigger("contextmenu")
    await new Promise((r) => setTimeout(r, 0))
    const onAction = (popupNativeMenu as unknown as { lastAction: (id: string) => void }).lastAction
    snap.tools[0].tool.version = "2.0.0"
    snap.tools[0].tool.latest = "2.0.0"
    snap.tools[0].status = "up_to_date"
    snap.seq = 2
    onAction("update")
    await flushPromises()
    // mock 的 cli-event 是 300ms 真延迟，测试里手动重拉模拟事件回流后的取快照
    await store.refresh()
    await new Promise((r) => setTimeout(r, 0))
    expect(api.cliRunAction).toHaveBeenCalledWith("npm:demo:demo", "update")
    expect(wrapper.text()).toContain(t("cli.statusLatest"))
    expect(wrapper.text()).not.toContain(t("cli.updating"))
    expect(toasts.items).toHaveLength(0) // 成功路径就近呈现，不刷 toast
    wrapper.unmount()
  })
})
