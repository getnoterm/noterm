import { writeText } from "@tauri-apps/plugin-clipboard-manager"
import { flushPromises, mount } from "@vue/test-utils"
import { createPinia, setActivePinia } from "pinia"
import { beforeEach, describe, expect, it, vi } from "vitest"
import CliToolsPane from "@/components/CliToolsPane.vue"
import ProjectSidebar from "@/components/ProjectSidebar.vue"
import type { CliActionLog, CliEntry, CliSnapshot, CliTool } from "@/lib/cliTypes"
import { api } from "@/lib/commands"
import { t } from "@/lib/i18n"
import { popupNativeMenu } from "@/lib/nativeMenu"
import { revealInFinder } from "@/lib/opener"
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
    // 详情语境上报 TitleBar（v6 收敛后只剩 ⋯ 菜单/置顶所需的最小集）；
    // brew + 有新版本 → 可卸载、注册表页可开；canReveal 随路径在场
    //（2026-09-29 频率归位对调：工具域 Finder 收 ⋯ 菜单）
    const last = wrapper.emitted("detail-change")?.at(-1)?.[0]
    expect(last).toMatchObject({
      name: "demo",
      ignored: false,
      canTerminal: true,
      canReveal: true,
      canRegistry: true,
      canUninstall: true,
    })
    // 页头动作行（v6 动作归位）：更新（有新版本）+ 检查更新在场；Finder
    // 不在动作行（频率归位对调收 ⋯ 菜单）（按钮文案精确匹配——「更新」是
    // 「检查更新」的子串，不能用 contains 糊弄）
    const actionButtons = wrapper
      .find('[data-parity="detail-actions"]')
      .findAll("button")
      .map((b) => b.text().trim())
    expect(actionButtons).toContain(t("cli.update"))
    expect(actionButtons).toContain(t("cli.checkUpdates"))
    expect(actionButtons).not.toContain(t("cli.revealInFinder"))
    // 更新 = accent 实底主按钮（2026-10-05 detail-fix 裁定），检查更新保持中性
    const updateBtn = wrapper
      .find('[data-parity="detail-actions"]')
      .findAll("button")
      .find((b) => b.text().trim() === t("cli.update"))
    expect(updateBtn?.classes()).toContain("bg-accent")
    // 常用指令卡（右栏）：label 上 value 下；点命令行 = 框选 + 复制，
    // 卡内不再出现 CopyValue 的复制图标（.copy-item）
    const cmdCard = wrapper.findAll("section").find((s) => s.text().includes(t("cli.cmdCard")))
    expect(cmdCard).toBeTruthy()
    expect(cmdCard?.findAll(".copy-item") ?? []).toHaveLength(0)
    const cmdRow = cmdCard?.find('[role="button"]')
    expect(cmdRow?.text()).toContain("brew install demo")
    await cmdRow?.trigger("click")
    expect(writeText).toHaveBeenCalledWith("brew install demo")
    // 打开归因修正 sheet（入口在归因值区；Teleport 到 body，不在 wrapper 树内）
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

  it("卡片更新钮：有新版本时先于检查钮出现，点击走 update 动作", async () => {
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
    // 更新钮在前（最高频动作），检查钮在后
    const btns = wrapper.findAll(".control-btn")
    expect(btns.length).toBe(2)
    expect(btns[0].attributes("title")).toBe(t("cli.update"))
    await btns[0].trigger("click")
    await flushPromises()
    expect(api.cliRunAction).toHaveBeenCalledWith("npm:demo:demo", "update")
    wrapper.unmount()
  })

  it("卡片更新钮：无新版且无自配升级命令时不出（仅检查钮）", async () => {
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
    const checkBtn = wrapper.find('[title="检查更新"]')
    expect(checkBtn.exists()).toBe(true)
    await checkBtn.trigger("click")
    await flushPromises()
    expect(api.cliCheckUpdates).toHaveBeenCalledWith("npm:demo:demo")
  })

  it("区域键盘：方向键移动游标选中（列表视图 role=option + aria-activedescendant）", async () => {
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

    // 首次 ArrowDown 落位第一行（游标空 → 0），再按到第二行
    await region.trigger("keydown", { key: "ArrowDown" })
    expect(rows[0].classes()).toContain("row-selected")
    expect(rows[0].attributes("aria-selected")).toBe("true")
    await region.trigger("keydown", { key: "ArrowDown" })
    expect(rows[1].classes()).toContain("row-selected")
    expect(rows[0].classes()).not.toContain("row-selected")
    // 键盘游标随行推进（屏幕阅读器位置）
    const listbox = wrapper.find('[role="listbox"]')
    expect(listbox.attributes("aria-activedescendant")).toBe("cli-row-s:a:a")
    // 列表视图左右键不消费（仅上下移动）
    await region.trigger("keydown", { key: "ArrowRight" })
    expect(rows[1].classes()).toContain("row-selected")
  })

  it("区域键盘：卡片网格方向键 + Enter 进详情（区域模型，卡片自身不可聚焦）", async () => {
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
    // 区域模型：卡片不再是独立按钮（Tab 停靠点收敛到区域容器）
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

    // Enter 打开游标行详情；进入详情即清空列表选中
    await region.trigger("keydown", { key: "Enter" })
    await new Promise((r) => setTimeout(r, 0))
    expect(wrapper.text()).toContain(t("cli.infoSource"))
    expect(wrapper.find("article").exists()).toBe(false)
  })

  it("⌘/⇧ 点击多选、⌘A 全选、空白点击清空（Finder 惯例）", async () => {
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

    // ⌘ 点击第二张：加减选该卡（不进详情）
    await cards[1].trigger("click", { metaKey: true })
    expect(cards[1].classes()).toContain("is-selected")
    expect(cards[0].classes()).not.toContain("is-selected")
    // ⇧ 点击第三张：从锚点（第二张）起范围选
    await cards[2].trigger("click", { shiftKey: true })
    expect(cards[1].classes()).toContain("is-selected")
    expect(cards[2].classes()).toContain("is-selected")
    // 选中数上报（App 状态栏消费）
    expect(wrapper.emitted("selection-change")?.at(-1)).toEqual([2])

    // ⌘A 全选
    await region.trigger("keydown", { key: "a", metaKey: true })
    for (const c of cards) expect(c.classes()).toContain("is-selected")
    expect(wrapper.emitted("selection-change")?.at(-1)).toEqual([3])

    // 点击区域空白（非行非按钮）清空多选
    await region.trigger("click")
    for (const c of cards) expect(c.classes()).not.toContain("is-selected")
    expect(wrapper.emitted("selection-change")?.at(-1)).toEqual([0])
  })

  it("右键未选中的行：选择重置为该行（Finder 惯例）", async () => {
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
  // ignored：状态非 update_available → 动作行不出「更新」，但卸载仍可用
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
  // 第一张卡（demo，brew+ignored）：动作行无「更新」按钮（检查更新仍在；
  // 「更新」是「检查更新」的子串，须按整钮文案精确比对）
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
  // 第二张卡（standalone）：无包语义 → 卸载不可用；动作行不出现
  await wrapper.findAll("article")[1].trigger("click")
  ctx = wrapper.emitted("detail-change")?.at(-1)?.[0]
  expect(ctx).toMatchObject({ canUninstall: false })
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
    const checkBtn = wrapper.find('[title="检查更新"]')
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
    await wrapper.find('[title="检查更新"]').trigger("click")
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

  it("帮助手册（v6 右栏折叠卡）：默认不出，点卡片头实时拉全文，再点收起", async () => {
    mutableSnapshot()
    const store = useCliToolsStore()
    await store.init()
    const wrapper = mount(CliToolsPane, {
      props: { search: "", filter: "all", viewForm: "card" },
    })
    await new Promise((r) => setTimeout(r, 0))
    await wrapper.find("article").trigger("click")
    await flushPromises()

    // 折叠卡头部在场（右栏），正文默认不渲染、不拉取
    const helpHeader = wrapper.findAll("button").find((b) => b.text().includes(t("cli.helpManual")))
    expect(helpHeader).toBeTruthy()
    expect(wrapper.text()).not.toContain("Usage: demo")
    expect(api.cliFetchHelp).not.toHaveBeenCalled()

    // 点开卡片头 → 实时拉取全文
    vi.mocked(api.cliFetchHelp).mockResolvedValue(
      "Usage: demo [options]\nCommands:\n  start    Start demo",
    )
    await helpHeader?.trigger("click")
    await flushPromises()
    expect(api.cliFetchHelp).toHaveBeenCalledWith("npm:demo:demo")
    expect(wrapper.text()).toContain(t("cli.helpManual"))
    expect(wrapper.text()).toContain("Usage: demo [options]")
    expect(wrapper.text()).toContain("start    Start demo")

    // 再点收起
    await wrapper
      .findAll("button")
      .find((b) => b.text().includes(t("cli.helpManual")))
      ?.trigger("click")
    await new Promise((r) => setTimeout(r, 0))
    expect(wrapper.text()).not.toContain("Usage: demo [options]")

    // 失败态：面板内呈现不可用文案，不静默
    vi.mocked(api.cliFetchHelp).mockRejectedValue(new Error("no help"))
    await wrapper
      .findAll("button")
      .find((b) => b.text().includes(t("cli.helpManual")))
      ?.trigger("click")
    await flushPromises()
    expect(wrapper.text()).toContain(t("cli.helpUnavailable"))
    wrapper.unmount()
  })

  it("fgrid 结构：短事实两列成对、可执行文件跨列收尾、行条件渲染不占格", async () => {
    // 完整行：包名/来源/安装于/License/归因/备注/识别方式/仓库(有 repo)…
    const wrapper = await mountWithTools([
      agentEntry({
        repo_url: undefined,
        tool: {
          description: "OpenAI 的编程 Agent 命令行",
          license: "Apache-2.0",
          agent_confidence: "known",
        },
        note: "备注值",
      }),
    ])
    await wrapper.find("article").trigger("click")
    const grid = wrapper.find('[data-parity="detail-fgrid"]')
    expect(grid.exists()).toBe(true)
    expect(grid.classes()).toContain("fgrid")
    const cells = grid.findAll(".fcell")
    expect(cells.length).toBeGreaterThanOrEqual(8)
    const labels = cells.map((c) => c.find("small").text())
    // 首行两列成对：包名 | 来源（grid 自动配对，DOM 序即列序）
    expect(labels[0]).toBe(t("cli.infoPackage"))
    expect(labels[1]).toBe(t("cli.infoSource"))
    // 每格结构：small 标签 + fval 值（标签骑在值上方）
    expect(cells[0].find(".fval").exists()).toBe(true)
    expect(cells[0].find(".fval").classes()).toContain("mono")
    // 长值收尾：最后一格 = 可执行文件，且 .wide 跨两列
    const last = cells[cells.length - 1]
    expect(last.classes()).toContain("wide")
    expect(last.find("small").text()).toBe(t("cli.infoPath"))
    // 版本不在信息块（页头已说，不重复）
    expect(labels).not.toContain(t("cli.infoVersion"))
    // License 无值的条目：行不渲染（不占格）
    wrapper.unmount()

    const bare = await mountWithTools([entry({ tool: { license: undefined } })])
    await bare.find("article").trigger("click")
    expect(bare.find('[data-parity="detail-fgrid"]').text()).not.toContain(t("cli.infoLicense"))
    bare.unmount()
  })

  it("独立安装工具：自定义命令两格成对 + 文件事实成对，动作行出检查/更新", async () => {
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
    // 仓库(提示)/检查命令/升级命令/文件大小/代码签名 都在场；
    // 检查命令与升级命令各占一格（成对同排）
    expect(labels).toContain(t("cli.infoCheckCmd"))
    expect(labels).toContain(t("cli.infoUpdateCmd"))
    expect(labels).toContain(t("cli.infoFileSize"))
    expect(labels).toContain(t("cli.infoCodeSigned"))
    // 动作行：自配检查/升级命令 → 检查更新 + 更新都在；Finder 不在动作行
    //（2026-09-29 频率归位对调——工具域收 ⋯ 菜单，canReveal 上报菜单可用性）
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

// ---------- Agent 语义并入工具域（2026-09-29 IA 收敛，折叠自 AgentsPane.spec） ----------

/** 构造识别为 Agent 的条目（agent_confidence 有值 = 名录/人工识别命中） */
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

/** 独立 pinia 挂载助手：每次全新 store（同测试内多次挂载共享 store 会让
 *  init() 早退、上一份快照残留）；attachTo 保证事件派发生效 */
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

describe("详情反向索引（识别为 Agent 的工具详情专属）", () => {
  it("归因到该 Agent 的工具成行（词边界感知匹配），行点击同 pane 落到工具详情", async () => {
    const wrapper = await mountWithTools([
      agentEntry(), // codex：详情主体
      entry(), // demo：attribution "Claude Code"，与 codex 无词关系
      entry({
        status: "up_to_date",
        tool: {
          key: "npm:chalk:chalk",
          name: "chalk",
          package: "chalk",
          // 词边界感知的前缀匹配（2026-09-28 评审 P2-4）：品牌词开头命中。
          // 旧"互含"形态 "OpenAI Codex" 已不再命中（见下方反向断言）
          attribution: { kind: "agent", agent: "Codex CLI" },
        },
      }),
      entry({
        tool: {
          key: "brew:gh:gh",
          name: "gh",
          attribution: { kind: "agent", agent: "Codex" }, // 整词命中
        },
      }),
      entry({
        tool: {
          key: "npm:other:other",
          name: "other",
          attribution: { kind: "agent", agent: "Claude Code" }, // 别家 Agent
        },
      }),
      entry({
        tool: {
          key: "npm:brandless:brandless",
          name: "brandless",
          // 非品牌词开头的上报名不认领（"code"⊄"Claude Code" 同构）
          attribution: { kind: "agent", agent: "OpenAI Codex" },
        },
      }),
      entry({
        tool: {
          key: "npm:mine:mine",
          name: "mine",
          attribution: { kind: "manual" }, // 非上报归因，不进清单
        },
      }),
    ])
    await wrapper.find("article").trigger("click") // codex 详情
    expect(wrapper.text()).toContain(t("cli.installedByAgent"))

    // 反向索引行：gh + chalk（Codex / Codex CLI 命中），无其余
    const section = wrapper.findAll("h3").find((h) => h.text() === t("cli.installedByAgent"))
    expect(section).toBeTruthy()
    const list = section?.element.parentElement
    expect(list?.textContent).toContain("chalk")
    expect(list?.textContent).toContain("gh")
    expect(list?.textContent).not.toContain("other")
    expect(list?.textContent).not.toContain("brandless")
    expect(list?.textContent).not.toContain("mine")

    // 行点击 → 同 pane 直达该工具详情（无跨域：detail-change 跟随目标）
    await wrapper.find('button[title="chalk"]').trigger("click")
    await new Promise((r) => setTimeout(r, 0))
    const ctx = wrapper.emitted("detail-change")?.at(-1)?.[0] as { name: string }
    expect(ctx.name).toBe("chalk")
    wrapper.unmount()
  })

  it("普通工具详情不渲染反向索引块", async () => {
    const wrapper = await mountWithTools([entry()])
    await wrapper.find("article").trigger("click")
    expect(wrapper.text()).not.toContain(t("cli.installedByAgent"))
    wrapper.unmount()
  })

  it("反向索引空态：诚实陈述「暂无安装记录」，不出引导语", async () => {
    const wrapper = await mountWithTools([
      agentEntry(),
      entry({ tool: { attribution: { kind: "agent", agent: "Claude Code" } } }),
    ])
    await wrapper.find("article").trigger("click")
    expect(wrapper.text()).toContain(t("cli.installedByEmpty"))
    wrapper.unmount()
  })
})

describe("归因链接（同域跳转到归因 Agent 的详情）", () => {
  it("归因到识别名录中的 Agent：卡片归因行可点，点击打开该 Agent 详情", async () => {
    const wrapper = await mountWithTools([
      agentEntry(), // codex：名录在册
      entry({
        tool: {
          key: "brew:gh:gh",
          name: "gh",
          attribution: { kind: "agent", agent: "Codex" }, // 在册 → 链接
        },
      }),
    ])
    const ghCard = wrapper.findAll("article").find((a) => a.text().includes("gh"))
    const link = ghCard?.findAll("button").find((b) => b.text() === "Codex 装的")
    expect(link).toBeTruthy()
    await link?.trigger("click") // .stop：不触发卡片自身的进详情
    await new Promise((r) => setTimeout(r, 0))
    const ctx = wrapper.emitted("detail-change")?.at(-1)?.[0] as { name: string }
    expect(ctx.name).toBe("codex")
    wrapper.unmount()
  })

  it("归因的 Agent 不在识别名录：纯文本不出链接（跳不到的链接是死链接）", async () => {
    const wrapper = await mountWithTools([entry()]) // demo：attribution "Claude Code" 无在册条目
    const card = wrapper.find("article")
    const btn = Array.from(card.element.querySelectorAll("button")).find(
      (b) => b.textContent?.trim() === "Claude Code 装的",
    )
    expect(btn).toBeUndefined()
    wrapper.unmount()
  })

  it("详情信息表归因行保留修正 sheet 入口，↗ 链接跳该 Agent 详情", async () => {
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
    // 修正 sheet 入口原样在场
    expect(
      wrapper.findAll("button").find((b) => b.attributes("title") === t("cli.attribEditHint")),
    ).toBeTruthy()
    // ↗ 同域跳转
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

describe("侧栏与名录落位入口（openAgentDetail / openToolDetail）", () => {
  it("openAgentDetail：按名字打开识别出的 Agent 详情；名录没有的名字静默不动", async () => {
    const wrapper = await mountWithTools([agentEntry(), entry()])
    const vm = wrapper.vm as unknown as { openAgentDetail: (name: string) => Promise<void> }
    await vm.openAgentDetail("codex")
    await new Promise((r) => setTimeout(r, 0))
    const ctx = wrapper.emitted("detail-change")?.at(-1)?.[0] as { name: string }
    expect(ctx.name).toBe("codex")
    // 名录里没有的名字：不改变任何状态
    const count = wrapper.emitted("detail-change")?.length ?? 0
    await vm.openAgentDetail("不存在的名字")
    await new Promise((r) => setTimeout(r, 0))
    expect(wrapper.emitted("detail-change")?.length).toBe(count)
    wrapper.unmount()
  })

  it("openToolDetail：详情态直达目标详情（详情→详情），同键幂等空操作", async () => {
    const wrapper = await mountWithTools([agentEntry(), entry()])
    await wrapper.find("article").trigger("click") // 打开 codex 详情
    expect(wrapper.text()).toContain(t("cli.infoSource"))
    const vm = wrapper.vm as unknown as { openToolDetail: (key: string) => Promise<void> }
    await vm.openToolDetail("npm:demo:demo")
    await new Promise((r) => setTimeout(r, 0))
    const ctx = wrapper.emitted("detail-change")?.at(-1)?.[0] as { name: string }
    expect(ctx.name).toBe("demo")
    // 同键直达是幂等空操作
    await vm.openToolDetail("npm:demo:demo")
    const ctx2 = wrapper.emitted("detail-change")?.at(-1)?.[0] as { name: string }
    expect(ctx2.name).toBe("demo")
    wrapper.unmount()
  })
})

describe("工具详情增强行（registry 元数据与文件事实）", () => {
  async function openDetailWith(tool: Partial<CliTool>) {
    const wrapper = await mountWithTools([agentEntry({ tool })])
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
    // v6 fgrid：着色在 .fval 值容器上（色点 + 文字同格）
    const cell = unsigned
      .findAll(".fcell")
      .find((c) => c.find("small").text() === t("cli.infoCodeSigned"))
    expect(cell?.find(".fval").classes()).toContain("text-status-warning-deep")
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

  it("已人工标记（kind 有值）→ 菜单只出恢复自动识别，点击走 clear_kind", async () => {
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

describe("Finder 频率归位对调（2026-09-29：工具域收 ⋯ 菜单）", () => {
  it("动作行无 Finder；expose 的 revealSelected 供 TitleBar ⋯ 菜单调用（revealInFinder 携二进制路径）", async () => {
    const wrapper = await mountWithTools([entry()])
    await wrapper.find("article").trigger("click")
    // 动作行不再有 Finder（对调：项目域进动作行、工具域收菜单）
    const actionButtons = wrapper
      .find('[data-parity="detail-actions"]')
      .findAll("button")
      .map((b) => b.text().trim())
    expect(actionButtons).not.toContain(t("cli.revealInFinder"))
    // ⋯ 菜单路径：App 经 onCliDetailAction("reveal") 调 expose 方法
    const vm = wrapper.vm as unknown as { revealSelected: () => void }
    vm.revealSelected()
    await flushPromises()
    expect(revealInFinder).toHaveBeenCalledWith("/opt/homebrew/bin/demo")
    wrapper.unmount()
  })
})

describe("详情态 ⋯ 菜单的 Agent 标记（2026-09-28 评审 P1-2）", () => {
  function wrapperCtx(wrapper: ReturnType<typeof mount>) {
    return wrapper.emitted("detail-change")?.at(-1)?.[0] as { agentState: string }
  }

  it("detail-change 携带 agentState 三态：none / auto / manual（TitleBar ⋯ 菜单据此出项）", async () => {
    // auto：名录识别、无人工标记
    const auto = await mountWithTools([agentEntry()])
    await auto.find("article").trigger("click")
    await new Promise((r) => setTimeout(r, 0))
    expect(wrapperCtx(auto).agentState).toBe("auto")
    auto.unmount()

    // none：无识别、无标记
    const none = await mountWithTools([entry({ tool: { agent_confidence: undefined } })])
    await none.find("article").trigger("click")
    await new Promise((r) => setTimeout(r, 0))
    expect(wrapperCtx(none).agentState).toBe("none")
    none.unmount()

    // manual：人工标记在场（kind 有值即 manual，无论方向）
    const manual = await mountWithTools([agentEntry({ kind: "agent" })])
    await manual.find("article").trigger("click")
    await new Promise((r) => setTimeout(r, 0))
    expect(wrapperCtx(manual).agentState).toBe("manual")
    manual.unmount()
  })

  it("暴露的详情标记方法走同一写入口（kind / clear_kind）", async () => {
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

describe("识别方式信息行（2026-09-28 评审 P2-6）", () => {
  it("agent_confidence 有值渲染对应文案；None 不渲染（未知留尊严）", async () => {
    // 识别只剩 manual（人工标记）/ known（内置名录）两态——依赖嗅探已按
    // 2026-09-29 裁定删除，引擎不再产出 sniffed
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

    // None：不渲染（未知留尊严）
    const bare = await mountWithTools([entry({ tool: { agent_confidence: undefined } })])
    await bare.find("article").trigger("click")
    expect(bare.text()).not.toContain(t("cli.infoAgentConfidence"))
    bare.unmount()
  })
})

describe("Agent 元数据（登录态与 MCP 挂载，P1 循环 A）", () => {
  it("登录态三态：true=绿点已登录、false=灰点未登录、undefined 不渲染", async () => {
    // true：绿点 + 已登录（色点+文字，同代码签名行语言）
    const signedIn = await mountWithTools([agentEntry({ tool: { login_state: true } })])
    await signedIn.find("article").trigger("click")
    expect(signedIn.text()).toContain(t("cli.infoLoginState"))
    expect(signedIn.text()).toContain(t("cli.loggedIn"))
    const cellTrue = signedIn
      .findAll(".fcell")
      .find((c) => c.find("small").text() === t("cli.infoLoginState"))
    expect(cellTrue?.find(".fval").classes()).toContain("text-status-running-deep")
    signedIn.unmount()

    // false：灰点 + 未登录
    const signedOut = await mountWithTools([agentEntry({ tool: { login_state: false } })])
    await signedOut.find("article").trigger("click")
    expect(signedOut.text()).toContain(t("cli.loggedOut"))
    const cellFalse = signedOut
      .findAll(".fcell")
      .find((c) => c.find("small").text() === t("cli.infoLoginState"))
    expect(cellFalse?.find(".fval").classes()).toContain("text-ink-muted")
    signedOut.unmount()

    // undefined（未适配/配置文件缺失）：行不渲染（未知留尊严）
    const unknown = await mountWithTools([agentEntry({ tool: { login_state: undefined } })])
    await unknown.find("article").trigger("click")
    expect(unknown.text()).not.toContain(t("cli.infoLoginState"))
    unknown.unmount()
  })

  it("MCP 挂载三态：名单渲染（noterm 行带徽标）/ 空名单诚实空态 / undefined 不渲染", async () => {
    const mounted = await mountWithTools([agentEntry({ tool: { mcp_servers: ["exa", "noterm"] } })])
    await mounted.find("article").trigger("click")
    const section = mounted.findAll("h3").find((h) => h.text() === t("cli.mcpMounts"))
    expect(section).toBeTruthy()
    const container = section?.element.nextElementSibling as HTMLElement | undefined
    const rows = Array.from(container?.children ?? [])
    expect(rows).toHaveLength(2)
    // noterm 徽标只落在 noterm 行（自举通道：名单含 noterm = 已接入）
    const notermRow = rows.find((r) => r.textContent?.includes("noterm"))
    expect(notermRow?.textContent).toContain(t("cli.mcpNoterm"))
    const exaRow = rows.find((r) => r.textContent?.includes("exa"))
    expect(exaRow?.textContent).not.toContain(t("cli.mcpNoterm"))
    // 行首图标真实渲染（模板引用未导入的组件会静默渲染为空——AGENTS.md 已知坑）
    expect(rows.every((r) => r.querySelector("svg") !== null)).toBe(true)
    mounted.unmount()

    // Some([])：区块渲染 + 诚实空态（读了配置、没有挂载）
    const empty = await mountWithTools([agentEntry({ tool: { mcp_servers: [] } })])
    await empty.find("article").trigger("click")
    expect(empty.text()).toContain(t("cli.mcpMounts"))
    expect(empty.text()).toContain(t("cli.mcpEmpty"))
    empty.unmount()

    // undefined（未适配/无配置文件）：区块不渲染
    const none = await mountWithTools([agentEntry({ tool: { mcp_servers: undefined } })])
    await none.find("article").trigger("click")
    expect(none.text()).not.toContain(t("cli.mcpMounts"))
    none.unmount()
  })

  it("非 Agent 工具不渲染登录态行与 MCP 区块（即使字段有值）", async () => {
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

describe("侧栏工具域的 Agents 筛选项", () => {
  function mountSidebar(props: Record<string, unknown>) {
    return mount(ProjectSidebar, {
      props: {
        activeDomain: "tools",
        totalCount: 0,
        tags: [],
        stacks: [],
        filter: { group: "all", value: "all" },
        ...props,
      },
      attachTo: document.body,
    })
  }

  it("Agents 筛选项：计数渲染；选中态随 toolsFilter；点击 emit selectTools（可再点取消）", async () => {
    const wrapper = mountSidebar({ toolsAgentsCount: 3, toolsFilter: "all" })
    await new Promise((r) => setTimeout(r, 0))
    expect(wrapper.find('[data-nav-key="tool:agents"] .nav-count').text()).toBe("3")
    expect(wrapper.text()).toContain(t("cli.navAgents"))
    // 非激活态
    expect(wrapper.find('[data-nav-key="tool:agents"]').classes()).not.toContain("is-active")
    // 非激活态点击 → selectTools("agents")（形式同「可更新」）
    await wrapper.find('[data-nav-key="tool:agents"]').trigger("click")
    expect(wrapper.emitted("selectTools")?.at(-1)?.[0]).toBe("agents")
    // 模拟 App 应用筛选回流：激活态出现，再点取消回 "all"（筛选项通用交互）
    await wrapper.setProps({ toolsFilter: "agents" })
    expect(wrapper.find('[data-nav-key="tool:agents"]').classes()).toContain("is-active")
    await wrapper.find('[data-nav-key="tool:agents"]').trigger("click")
    expect(wrapper.emitted("selectTools")?.at(-1)?.[0]).toBe("all")
    wrapper.unmount()
  })

  it("AI 安装位已由 Agents 取代：旧键与旧条目不在场；键盘导航键序含 tool:agents", async () => {
    const wrapper = mountSidebar({ toolsAgentsCount: 0 })
    await new Promise((r) => setTimeout(r, 0))
    expect(wrapper.text()).not.toContain("AI 安装")
    expect(wrapper.find('[data-nav-key="tool:ai"]').exists()).toBe(false)
    expect(wrapper.find('[data-nav-key^="agent:"]').exists()).toBe(false)
    // 键序含 Agents 筛选项（游标不断链）
    expect(wrapper.find('[data-nav-key="tool:agents"]').exists()).toBe(true)
    wrapper.unmount()
  })
})

describe("侧栏高亮唯一性（游标与选中项不双高亮，2026-09-30 真机事故回归）", () => {
  function mountSidebar(props: Record<string, unknown>) {
    return mount(ProjectSidebar, {
      props: {
        activeDomain: "tools",
        totalCount: 0,
        tags: [],
        stacks: [],
        filter: { group: "all", value: "all" },
        ...props,
      },
      attachTo: document.body,
    })
  }

  /** 任意时刻高亮条目（is-active ∪ is-cursor）的 nav 键集合 */
  function highlightedKeys(wrapper: ReturnType<typeof mount>): string[] {
    return wrapper
      .findAll(".nav-item")
      .filter((n) => n.classes().includes("is-active") || n.classes().includes("is-cursor"))
      .map((n) => n.attributes("data-nav-key") ?? "")
  }

  it("再点取消（toggle-off）后游标随选择结果落位：不残留第二高亮", async () => {
    const wrapper = mountSidebar({ toolsAgentsCount: 3, toolsFilter: "agents" })
    await new Promise((r) => setTimeout(r, 0))
    // 点已选中的 Agents = 取消 → 选择回「全部工具」
    await wrapper.find('[data-nav-key="tool:agents"]').trigger("click")
    expect(wrapper.emitted("selectTools")?.at(-1)?.[0]).toBe("all")
    // App 回流 toolsFilter="all" 后：高亮只有一条，落在选择项上
    await wrapper.setProps({ toolsFilter: "all" })
    expect(highlightedKeys(wrapper)).toEqual(["tool:all"])
    wrapper.unmount()
  })

  it("恢复性聚焦打回非选中条目（toggle-off 后 focusin Agents）不拖走游标", async () => {
    const wrapper = mountSidebar({ toolsAgentsCount: 3, toolsFilter: "all" })
    await new Promise((r) => setTimeout(r, 0))
    // 模拟窗口再激活：restoreRegionFocus 把焦点打回最后点过的 Agents 按钮
    const agents = wrapper.find('[data-nav-key="tool:agents"]').element as HTMLElement
    agents.focus()
    await wrapper.find('[data-nav-key="tool:agents"]').trigger("focusin")
    // Agents 不是选中项 → 游标回落选中项，仍只有一条高亮
    expect(highlightedKeys(wrapper)).toEqual(["tool:all"])
    wrapper.unmount()
  })

  it("键盘导航不断链：toggle-off 后方向键从选中项继续漫游并即时激活", async () => {
    const wrapper = mountSidebar({ toolsAgentsCount: 3, toolsFilter: "agents" })
    await new Promise((r) => setTimeout(r, 0))
    await wrapper.find('[data-nav-key="tool:agents"]').trigger("click")
    await wrapper.setProps({ toolsFilter: "all" })
    // 方向键：游标从「全部工具」下移一位并即时应用筛选（Finder 惯例）
    await wrapper.find("nav").trigger("keydown", { key: "ArrowDown" })
    expect(wrapper.emitted("selectTools")?.at(-1)?.[0]).toBe("updatable")
    await wrapper.setProps({ toolsFilter: "updatable" })
    expect(highlightedKeys(wrapper)).toEqual(["tool:updatable"])
    wrapper.unmount()
  })
})

describe("被项目使用（Tools×Projects 依赖索引）", () => {
  /** 打开指定名字工具的详情（卡片形态） */
  async function openTool(wrapper: Awaited<ReturnType<typeof mount>>, name: string) {
    const card = wrapper.findAll("article").find((a) => a.text().includes(name))
    if (!card) throw new Error(`找不到工具卡片 ${name}`)
    await card.trigger("click")
  }

  it("有值渲染项目行（图标+项目名），点击 emit open-project 携带稳定 id + 展示名", async () => {
    vi.mocked(api.cliSnapshot).mockResolvedValue({
      tools: [
        entry({
          tool: {
            key: "npm:esbuild:esbuild",
            name: "esbuild",
            used_by: [
              { id: "p1", name: "前端项目" },
              { id: "p2", name: "脚手架" },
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
    const row = wrapper.find(`button[title="${t("cli.usedByJump", { name: "前端项目" })}"]`)
    expect(row.exists()).toBe(true)
    expect(row.text()).toContain("前端项目")
    await row.trigger("click")
    expect(wrapper.emitted("open-project")?.at(-1)).toEqual([{ id: "p1", name: "前端项目" }])
    wrapper.unmount()
  })

  it("None 与空数组都不渲染区块（没有项目使用 = 无事可说，不出空态不出引导语）", async () => {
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

describe("独立工具删除（P1 循环 C，废纸篓语义）", () => {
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

  it("detail-change 携带 canRemove：独立无包语义可删，brew/无路径/有包名不可删", async () => {
    // 独立工具 → 可删（⋯ 菜单据此出「删除工具…」）
    const w = await mountWithTools([standaloneEntry()])
    await w.find("article").trigger("click")
    const ctx = w.emitted("detail-change")?.at(-1)?.[0]
    expect(ctx).toMatchObject({ canRemove: true, canUninstall: false })
    w.unmount()

    // brew：有包管理器归属 → 不可删（走卸载）
    const brew = await mountWithTools([entry()])
    await brew.find("article").trigger("click")
    expect(brew.emitted("detail-change")?.at(-1)?.[0]).toMatchObject({
      canRemove: false,
      canUninstall: true,
    })
    brew.unmount()

    // 无路径（pending 存根形态）/ 有包名（包语义在身）→ 均不可删
    const noPath = await mountWithTools([standaloneEntry({ tool: { path: "" } })])
    await noPath.find("article").trigger("click")
    expect(noPath.emitted("detail-change")?.at(-1)?.[0]).toMatchObject({ canRemove: false })
    noPath.unmount()
    const withPkg = await mountWithTools([standaloneEntry({ tool: { package: "dw2" } })])
    await withPkg.find("article").trigger("click")
    expect(withPkg.emitted("detail-change")?.at(-1)?.[0]).toMatchObject({ canRemove: false })
    withPkg.unmount()
  })

  it("两步确认：expose 触发 → danger 确认框（文案点废纸篓可撤销）→ 确认走 cli_run_action(remove)", async () => {
    const wrapper = await mountWithTools([standaloneEntry()])
    await wrapper.find("article").trigger("click")
    wrapper.vm.confirmRemoveSelected()
    await new Promise((r) => setTimeout(r, 0))
    expect(document.body.textContent).toContain("删除 dw2？")
    expect(document.body.textContent).toContain("废纸篓")
    // 确认（按钮文案「移到废纸篓」——与卸载的"不可撤销"区分）
    const confirmBtn = Array.from(document.body.querySelectorAll("button")).find((b) =>
      b.textContent?.includes(t("cli.removeConfirm")),
    )
    confirmBtn?.dispatchEvent(new Event("click"))
    await new Promise((r) => setTimeout(r, 0))
    await Promise.resolve()
    expect(api.cliRunAction).toHaveBeenCalledWith("bin:dw2:/Users/x/.local/bin", "remove")
    wrapper.unmount()
  })

  it("资格不符不弹确认；取消确认不执行", async () => {
    const wrapper = await mountWithTools([entry()]) // brew + package
    await wrapper.find("article").trigger("click")
    wrapper.vm.confirmRemoveSelected()
    await new Promise((r) => setTimeout(r, 0))
    expect(document.body.textContent).not.toContain("删除 demo？")
    expect(api.cliRunAction).not.toHaveBeenCalled()
    wrapper.unmount()

    // 独立工具：取消路径不打命令
    const w2 = await mountWithTools([standaloneEntry()])
    await w2.find("article").trigger("click")
    w2.vm.confirmRemoveSelected()
    await new Promise((r) => setTimeout(r, 0))
    const cancel = Array.from(document.body.querySelectorAll("button")).find((b) =>
      b.textContent?.includes("取消"),
    )
    cancel?.dispatchEvent(new Event("click"))
    await new Promise((r) => setTimeout(r, 0))
    expect(api.cliRunAction).not.toHaveBeenCalled()
    w2.unmount()
  })
})

describe("更新来源校验闭环（P1 循环 C，绑定即验证）", () => {
  /** standalone 条目底版（repo 绑定态由用例覆写；无源不可查是绑定前常态） */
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

  it("仓库绑定保存后自动触发单工具检查（携带身份键）", async () => {
    const wrapper = await mountWithTools([repoEntry()])
    await wrapper.find("article").trigger("click")
    // 无仓库 → 仓库格出添加入口（即点即编）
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
    // 绑定即验证：自动一次单工具检查（force 语义在壳层，此处只见调用形状）
    expect(api.cliCheckUpdates).toHaveBeenCalledWith("bin:tman:/Users/x/.local/bin")
    wrapper.unmount()
  })

  it("仓库形状不合格：toast 拦截，不写不查", async () => {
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

  it("副文案条件渲染：绑定且未检查在场；查到（已是最新/有新版本）与未绑定不在场", async () => {
    const bound = await mountWithTools([
      repoEntry({ status: "not_checked", checkable: true, repo_url: "github.com/any/tman" }),
    ])
    await bound.find("article").trigger("click")
    expect(bound.text()).toContain(t("cli.repoNoResult"))
    bound.unmount()

    // 查到了（已是最新）→ 绑定有效，副文案退场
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

    // 未绑定（无仓库值的独立工具）→ 副文案不在场
    const unbound = await mountWithTools([repoEntry()])
    await unbound.find("article").trigger("click")
    expect(unbound.text()).not.toContain(t("cli.repoNoResult"))
    unbound.unmount()
  })

  it("绑定时恰有检查在跑：验证排队，当前检查落地后补发（P2-2）", async () => {
    // 单工具检查是全局单槽（checkingKey）：A 的手动检查在跑时保存 B 的
    // 仓库绑定——验证必须排队等 A 落地后补发，不能被在跑的检查吞掉
    //（吞掉即"绑定保存了却没验证"的静默漏洞）
    const a = entry() // npm:demo:demo，checkable → 手动检查可发起
    const b = repoEntry() // standalone 无源 → 仓库行可绑定
    const snap = { tools: [a, b], seq: 1, running_actions: {} } as CliSnapshot
    vi.mocked(api.cliSnapshot).mockImplementation(async () => structuredClone(snap) as CliSnapshot)
    const store = useCliToolsStore()
    await store.init()
    const wrapper = mount(CliToolsPane, {
      props: { search: "", filter: "all", viewForm: "card" },
      attachTo: document.body,
    })
    await new Promise((r) => setTimeout(r, 0))

    // A 的手动检查（卡片 ⟳）：在跑、不落地
    await wrapper.find('[title="检查更新"]').trigger("click")
    await flushPromises()
    expect(api.cliCheckUpdates).toHaveBeenCalledTimes(1)
    expect(api.cliCheckUpdates).toHaveBeenLastCalledWith("npm:demo:demo")

    // 检查未落地时保存 B 的仓库绑定：绑定落库，验证排队（尚未补发）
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

    // A 的检查落地（checked_at 刷新）→ 排队的 B 绑定验证补发
    snap.seq = 2
    snap.tools[0].tool.checked_at_ms = 1_234
    await store.refresh()
    await new Promise((r) => setTimeout(r, 0))
    expect(api.cliCheckUpdates).toHaveBeenCalledTimes(2)
    expect(api.cliCheckUpdates).toHaveBeenLastCalledWith("bin:tman:/Users/x/.local/bin")
    wrapper.unmount()
  })

  it("失败反馈分路：校验失败静默（副文案唯一反馈）、手动失败 toast（P2-3）", async () => {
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

    // 手动检查失败：error toast 保留（点检查必须有可见反馈）
    await wrapper.find('[title="检查更新"]').trigger("click")
    await flushPromises()
    expect(toasts.items).toHaveLength(1)
    expect(toasts.items[0].kind).toBe("error")

    // 绑定校验路径失败：不 toast——校验是探索性的，失败是合法结果，
    // error toast 与仓库格副文案并出就是双重信号打架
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
    // 校验失败不再加 toast（仍只有手动那条）
    expect(toasts.items).toHaveLength(1)
    wrapper.unmount()
  })

  it("15s 兜底熄火分路：手动超时 toast、校验超时静默（P2-3）", async () => {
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

      // 手动检查不落地：15s 兜底熄火 + error toast
      await wrapper.find('[title="检查更新"]').trigger("click")
      await flushPromises()
      vi.advanceTimersByTime(15_000)
      await flushPromises()
      expect(pushSpy).toHaveBeenCalledWith(t("cli.checkFailed"), "error")

      // 绑定校验同样不落地：兜底熄火但静默（副文案是唯一反馈）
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

describe("版本历史时间线（v6 .tl 形态）", () => {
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

  /** 时间线行的标记 span（按文案收窄） */
  function tagSpans(wrapper: Awaited<ReturnType<typeof mount>>, text: string) {
    return wrapper.findAll("span").filter((s) => s.text() === text)
  }

  it("有值渲染：版本号 + 相对时间 + 标记（首位≠当前=最新 accent、当前安装版=中性）", async () => {
    const wrapper = await mountHistoryDetail({ version: "2.97.0", version_history: history })
    expect(wrapper.text()).toContain(t("cli.versionHistory"))
    expect(wrapper.text()).toContain("2.98.0")
    // 相对时间（muted 文案，relDate 的天级措辞）
    expect(wrapper.text()).toContain(t("cli.relDaysAgo", { n: DAYS }))
    // 标记各恰好一枚：最新（首位且 ≠ 当前安装 2.97.0）、当前安装（2.97.0 行）
    const latest = tagSpans(wrapper, t("cli.tlLatest"))
    const current = tagSpans(wrapper, t("cli.tlCurrent"))
    expect(latest).toHaveLength(1)
    expect(current).toHaveLength(1)
    // 顺序：最新（更新）在当前安装（更旧）之前——时间线按发布时间倒序
    expect(
      latest[0].element.compareDocumentPosition(current[0].element) &
        Node.DOCUMENT_POSITION_FOLLOWING,
    ).toBeTruthy()
    // 色点配方（v6 mockup）：最新 = accent、当前安装 = 运行绿
    const dotOf = (el: HTMLElement) => {
      const dot = el.parentElement?.parentElement?.querySelector("span")
      expect(dot, "时间线行里找不到色点").toBeTruthy()
      return dot as HTMLElement
    }
    expect(dotOf(latest[0].element).className).toContain("bg-accent")
    expect(dotOf(current[0].element).className).toContain("bg-status-running")
    wrapper.unmount()
  })

  it("已是最新（首位即当前版）：只标「当前安装」，不重复出「最新」", async () => {
    const wrapper = await mountHistoryDetail({ version: "2.98.0", version_history: history })
    expect(tagSpans(wrapper, t("cli.tlCurrent"))).toHaveLength(1)
    expect(tagSpans(wrapper, t("cli.tlLatest"))).toHaveLength(0)
    wrapper.unmount()
  })

  it("当前版不在最近条目里：只有「最新」，当前安装标记缺席（诚实）", async () => {
    const wrapper = await mountHistoryDetail({ version: "1.0.0", version_history: history })
    expect(tagSpans(wrapper, t("cli.tlLatest"))).toHaveLength(1)
    expect(tagSpans(wrapper, t("cli.tlCurrent"))).toHaveLength(0)
    wrapper.unmount()
  })

  it("None 与空数组不渲染区块（brew/git 源无逐版时间——诚实降级）", async () => {
    const none = await mountHistoryDetail({ version_history: undefined })
    expect(none.text()).not.toContain(t("cli.versionHistory"))
    none.unmount()
    const empty = await mountHistoryDetail({ version_history: [] })
    expect(empty.text()).not.toContain(t("cli.versionHistory"))
    empty.unmount()
  })
})

// ---------- 0.9.1 ②「全部更新」条（行为权威：迭代规划 §三 §四） ----------

describe("Update all 条（0.9.1 ②）", () => {
  /** 三只可更新工具（demo/aa/bb），快照可变以模拟引擎事件回流 */
  function updatableSnap() {
    const snap = {
      tools: [
        entry(), // npm:demo:demo demo 1.0.0 → 2.0.0（homebrew）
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

  /** 待命条里的「全部更新」主按钮 */
  const runButton = (wrapper: ReturnType<typeof mount>) =>
    bar(wrapper)
      .findAll("button")
      .find((b) => b.text().includes(t("cli.updateAllButton")))

  /** 确认 sheet 里的按钮（scope 到 [role="dialog"]——待命条的「全部更新」同名，
   *  按 document 顺序找会命中条上的那颗） */
  const dialogButton = (text: string) =>
    Array.from(document.body.querySelectorAll('[role="dialog"] button')).find((b) =>
      b.textContent?.includes(text),
    )

  /** 挂载（默认「可更新」视图——2026-10-13 作用域裁定后条只在此类视图出场） */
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

  it("待命态：视图内 ≥2 可更新才出现（N 个工具有更新 + 名单 + accent 主按钮）；1 个不打扰", async () => {
    const snap = updatableSnap()
    const wrapper = await mountCard()
    expect(bar(wrapper).exists()).toBe(true)
    expect(wrapper.text()).toContain(t("cli.updateAllCount", { n: 3 }))
    expect(wrapper.text()).toContain("demo, aa, bb")
    expect(runButton(wrapper)?.classes()).toContain("bg-accent")

    // 只剩一只可更新：整条不出现（单工具就地 ↓ 即可）
    snap.tools = [snap.tools[0]]
    snap.seq = 2
    await useCliToolsStore().refresh()
    await new Promise((r) => setTimeout(r, 0))
    expect(bar(wrapper).exists()).toBe(false)
    wrapper.unmount()
  })

  it("作用域（2026-10-13 二次裁定）：all / src:<tag> 视图不出条，updatable / agents 出条且批量集随视图", async () => {
    const snap = updatableSnap()
    // demo / aa 识别为名录 Agent、bb 保持普通工具：agents 视图批量=2（阈值按视图内计数），
    // updatable 视图批量=3
    snap.tools[0].tool.agent_confidence = "known"
    snap.tools[1].tool.agent_confidence = "known"
    const store = useCliToolsStore()
    await store.init()
    const wrapper = await mount(CliToolsPane, {
      props: { search: "", filter: "all", viewForm: "card" },
      attachTo: document.body,
    })
    await new Promise((r) => setTimeout(r, 0))
    // all 视图：哪怕全量可更新集 3 只也不出条
    expect(bar(wrapper).exists()).toBe(false)
    // src:npm 来源视图：不出条
    await wrapper.setProps({ filter: "src:npm" })
    await new Promise((r) => setTimeout(r, 0))
    expect(bar(wrapper).exists()).toBe(false)
    // updatable 视图：出条，批量=视图内全部可更新（3）
    await wrapper.setProps({ filter: "updatable" })
    await new Promise((r) => setTimeout(r, 0))
    expect(bar(wrapper).exists()).toBe(true)
    expect(wrapper.text()).toContain(t("cli.updateAllCount", { n: 3 }))
    // agents 视图：出条，批量=视图内（识别为 Agent）的可更新条目（demo/aa 共 2）
    await wrapper.setProps({ filter: "agents" })
    await new Promise((r) => setTimeout(r, 0))
    expect(bar(wrapper).exists()).toBe(true)
    expect(wrapper.text()).toContain(t("cli.updateAllCount", { n: 2 }))
    expect(wrapper.text()).toContain("demo, aa")
    // 确认弹窗标题随视图内集合（N=2，不含视图外的 bb）
    await runButton(wrapper)?.trigger("click")
    await new Promise((r) => setTimeout(r, 0))
    expect(document.body.textContent).toContain(t("cli.updateAllConfirmTitle", { n: 2 }))
    dialogButton("取消")?.dispatchEvent(new Event("click"))
    await new Promise((r) => setTimeout(r, 0))
    wrapper.unmount()
  })

  it("搜索态收起条（瞬态语境），清空搜索恢复", async () => {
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

  it("风险确认：三句人话；取消不执行；确认后串行推进（前一个落地才发下一个），批内行内按钮同步 busy", async () => {
    const snap = updatableSnap()
    const toasts = useToastsStore()
    const order: string[] = []
    let releaseDemo!: () => void
    vi.mocked(api.cliRunAction).mockImplementation(async (key: string) => {
      order.push(key)
      if (key === "npm:demo:demo") await new Promise<void>((r) => (releaseDemo = r))
    })
    const wrapper = await mountCard()

    // 待命 → 「全部更新」→ 确认 sheet（三句风险人话 + 取消/全部更新双钮）
    await runButton(wrapper)?.trigger("click")
    await new Promise((r) => setTimeout(r, 0))
    expect(document.body.textContent).toContain(t("cli.updateAllConfirmTitle", { n: 3 }))
    expect(document.body.textContent).toContain(t("cli.updateAllConfirmBody1"))
    expect(document.body.textContent).toContain(t("cli.updateAllConfirmBody2"))
    expect(document.body.textContent).toContain(t("cli.updateAllConfirmBody3"))
    // 取消：不发起任何动作
    dialogButton("取消")?.dispatchEvent(new Event("click"))
    await new Promise((r) => setTimeout(r, 0))
    expect(api.cliRunAction).not.toHaveBeenCalled()
    expect(document.body.textContent).not.toContain(t("cli.updateAllConfirmTitle", { n: 3 }))

    // 再开、确认 → 运行态；demo 在途时只发过第一个（串行），aa/bb 行内按钮 busy
    await runButton(wrapper)?.trigger("click")
    await new Promise((r) => setTimeout(r, 0))
    dialogButton(t("cli.updateAllButton"))?.dispatchEvent(new Event("click"))
    await flushPromises()
    expect(order).toEqual(["npm:demo:demo"])
    expect(wrapper.text()).toContain(t("cli.updateAllRunning", { name: "demo", i: 1, n: 3 }))
    const aaCard = wrapper.findAll("article").find((a) => a.text().includes("aa"))
    const aaUpdateBtn = aaCard?.findAll(".control-btn")[0]
    expect((aaUpdateBtn?.element as HTMLButtonElement | undefined)?.disabled).toBe(true)

    // demo 落地（引擎回填版本 + 前端刷新）→ 才发 aa → bb；全部走完进结果态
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
    // 结果行常驻：成功聚合 from → to（动作前后 store 版本）；成功零 toast
    expect(wrapper.text()).toContain(t("cli.updateAllDoneLead", { n: 3 }))
    expect(wrapper.text()).toContain("demo 1.0.0 → 2.0.0")
    expect(wrapper.text()).toContain("aa 1.0.0 → 1.1.0")
    expect(wrapper.text()).toContain("bb 2.0.0 → 2.1.0")
    expect(toasts.items).toHaveLength(0)
    wrapper.unmount()
  })

  it("部分失败：结果行聚合失败者与原因、不 toast；失败者保持原版本、行内 ↓ 可重试", async () => {
    const snap = updatableSnap()
    const toasts = useToastsStore()
    vi.mocked(api.cliRunAction).mockImplementation(async (key: string) => {
      if (key === "npm:a:a") throw new Error("网络超时")
      if (key === "npm:b:b") throw new Error("安装脚本退出 1")
      if (key === "npm:demo:demo") {
        snap.tools[0].tool.version = "2.0.0"
        snap.tools[0].tool.latest = "2.0.0"
        snap.tools[0].status = "up_to_date"
        snap.seq = 2
      }
    })
    const wrapper = await mountCard()
    await runButton(wrapper)?.trigger("click")
    await new Promise((r) => setTimeout(r, 0))
    dialogButton(t("cli.updateAllButton"))?.dispatchEvent(new Event("click"))
    await flushPromises()
    expect(wrapper.text()).toContain(t("cli.updateAllPartialLead", { k: 1 }))
    expect(wrapper.text()).toContain(
      t("cli.updateAllFailCount", {
        m: 2,
        names: [
          t("cli.updateAllFailItem", { name: "aa", reason: "网络超时" }),
          t("cli.updateAllFailItem", { name: "bb", reason: "安装脚本退出 1" }),
        ].join("、"),
      }),
    )
    expect(toasts.items).toHaveLength(0)
    // 失败者（aa）保持原版本：行内更新钮仍在且可用（失败就地可挽回）
    const aaCard = wrapper.findAll("article").find((a) => a.text().includes("aa"))
    const aaBtn = aaCard?.findAll(".control-btn")[0]
    expect((aaBtn?.element as HTMLButtonElement | undefined)?.disabled).toBe(false)
    wrapper.unmount()
  })

  it("结果行让位：下一轮新可更新集（≥2）出现时重置回待命", async () => {
    const snap = updatableSnap()
    vi.mocked(api.cliRunAction).mockImplementation(async () => {
      for (const tool of snap.tools) {
        tool.tool.version = tool.tool.latest
        tool.status = "up_to_date"
      }
      snap.seq += 1
    })
    const wrapper = await mountCard()
    await runButton(wrapper)?.trigger("click")
    await new Promise((r) => setTimeout(r, 0))
    dialogButton(t("cli.updateAllButton"))?.dispatchEvent(new Event("click"))
    await flushPromises()
    expect(wrapper.text()).toContain(t("cli.updateAllDoneLead", { n: 3 }))
    // 下一轮：aa 又有新版本 + 清单来了新工具 cc（上一批没处理过的集 ≥2）
    // → 结果行让位，待命条回来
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

  it("失败遗留不让位（结果行刚说过的事不原地再说一遍）", async () => {
    const snap = updatableSnap()
    vi.mocked(api.cliRunAction).mockImplementation(async (key: string) => {
      if (key !== "npm:demo:demo") throw new Error("安装脚本退出 1")
      snap.tools[0].tool.version = "2.0.0"
      snap.tools[0].tool.latest = "2.0.0"
      snap.tools[0].status = "up_to_date"
      snap.seq += 1
    })
    const wrapper = await mountCard()
    await runButton(wrapper)?.trigger("click")
    await new Promise((r) => setTimeout(r, 0))
    dialogButton(t("cli.updateAllButton"))?.dispatchEvent(new Event("click"))
    await flushPromises()
    // 批后剩余可更新集 = aa/bb 两只失败遗留（≥2 但全是失败者）→ 待命条不出
    expect(wrapper.text()).toContain(t("cli.updateAllPartialLead", { k: 1 }))
    expect(wrapper.text()).toContain("2 个未成功")
    expect(runButton(wrapper)).toBeUndefined()
    wrapper.unmount()
  })

  it("切走视图只隐藏不丢状态：结果态切回来还在（让位只随清单内容不随视图切换）", async () => {
    const snap = updatableSnap()
    vi.mocked(api.cliRunAction).mockImplementation(async () => {
      for (const tool of snap.tools) {
        tool.tool.version = tool.tool.latest
        tool.status = "up_to_date"
      }
      snap.seq += 1
    })
    const wrapper = await mountCard()
    await runButton(wrapper)?.trigger("click")
    await new Promise((r) => setTimeout(r, 0))
    dialogButton(t("cli.updateAllButton"))?.dispatchEvent(new Event("click"))
    await flushPromises()
    expect(wrapper.text()).toContain(t("cli.updateAllDoneLead", { n: 3 }))
    // 切到 all 视图：条隐藏（all 不出场）但状态保留
    await wrapper.setProps({ filter: "all" })
    await new Promise((r) => setTimeout(r, 0))
    expect(bar(wrapper).exists()).toBe(false)
    // 切回 updatable：结果态原样还在（未因视图切换被重置）
    await wrapper.setProps({ filter: "updatable" })
    await new Promise((r) => setTimeout(r, 0))
    expect(bar(wrapper).exists()).toBe(true)
    expect(wrapper.text()).toContain(t("cli.updateAllDoneLead", { n: 3 }))
    wrapper.unmount()
  })
})

// ---------- 0.9.1 ④ 缺失态（cli_missing：配置在、命令行程序不在） ----------

describe("缺失态（0.9.1 ④）", () => {
  /** 名录 Agent 的缺失条目：家目录配置还在（login/MCP 照探）、本体不在 */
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
      status: "update_available", // 证明缺失徽标顶替版本四态
      ...partial,
    })
  }

  it("卡片行：warn 徽标 + 人话副行（允许折行）+ 动作按钮整组隐藏 + 版本不带更新箭头", async () => {
    const wrapper = await mountWithTools([missingEntry()])
    const card = wrapper.find("article")
    expect(card.text()).toContain(t("cli.missingBadge"))
    expect(card.text()).toContain(t("cli.missingNote"))
    expect(card.findAll(".control-btn")).toHaveLength(0)
    expect(card.text()).not.toContain("→")
    // warn 语言走 warning token（色点 + warning-deep 文字）
    const badge = card.findAll("span").find((s) => s.text() === t("cli.missingBadge"))
    expect(badge?.classes().join(" ")).toContain("text-status-warning-deep")
    wrapper.unmount()
  })

  it("列表行：徽标顶替状态、副行说明、版本列纯版本（无更新箭头）", async () => {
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

  it("缺失条目不进批量：一只正常 + 一只缺失不凑数（条不出）；两正常 + 缺失 = 待命计数 2", async () => {
    // 条只在「可更新」视图出场（2026-10-13 作用域裁定）——缺失条目 status 为
    // update_available 会进视图，但 cli_missing 挡在批量资格外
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

  it("详情：照常可开，login/MCP 照展，动作行隐藏，缺带来说明；语境无卸载/删除", async () => {
    const wrapper = await mountWithTools([missingEntry()])
    await wrapper.find("article").trigger("click")
    await new Promise((r) => setTimeout(r, 0))
    expect(wrapper.text()).toContain(t("cli.infoLoginState"))
    expect(wrapper.text()).toContain(t("cli.mcpMounts"))
    expect(wrapper.text()).toContain(t("cli.missingBadge"))
    expect(wrapper.text()).toContain(t("cli.missingNote"))
    // 状态胶囊被缺失徽标顶替；动作行（更新/检查更新）整组不出
    expect(wrapper.text()).not.toContain(t("cli.statusUpdate"))
    const actions = wrapper.find('[data-parity="detail-actions"]')
    expect(actions.findAll("button")).toHaveLength(0)
    const ctx = wrapper.emitted("detail-change")?.at(-1)?.[0]
    expect(ctx).toMatchObject({ canUninstall: false, canRemove: false, canRegistry: true })
    wrapper.unmount()
  })

  it("右键菜单：无检查/更新/卸载项（置顶/忽略等记录级动作照常）", async () => {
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
