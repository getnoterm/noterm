import { flushPromises, mount } from "@vue/test-utils"
import { createPinia, setActivePinia } from "pinia"
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest"
import ServiceDetail from "@/components/ServiceDetail.vue"
import { api } from "@/lib/commands"
import { t } from "@/lib/i18n"
import type { ServiceSnapshot, ServiceStatus } from "@/lib/types"
import { useCliToolsStore } from "@/stores/clitools"

// Tauri IPC / 事件层 mock：ServiceDetail 树内的剪贴板（日志整段复制）、
// live_detail 轮询与 openExternal 都不触真实壳
vi.mock("@tauri-apps/plugin-clipboard-manager", () => ({
  writeText: vi.fn(async () => {}),
}))
vi.mock("@/lib/opener", () => ({
  revealInFinder: vi.fn(async () => {}),
  openExternal: vi.fn(async () => {}),
}))
vi.mock("@/lib/commands", () => ({
  api: {
    liveDetail: vi.fn(async () => null),
    terminalOpen: vi.fn(async () => {}),
    updateProject: vi.fn(async () => {}),
  },
}))

type ConfigFixture = Partial<ServiceSnapshot["config"]>
type StateFixture = Partial<ServiceSnapshot["state"]>

/** 构造快照：state 片段并入底版（status 必填，按用例覆写） */
function snapshot(config: ConfigFixture = {}, state: StateFixture = {}): ServiceSnapshot {
  return {
    config: {
      id: "demo-api",
      name: "演示 API 服务",
      path: "/Users/demo/projects/demo-api",
      command: "python -m http.server 8000",
      env: {},
      ...config,
    },
    state: {
      status: "stopped" as ServiceStatus,
      seq: 1,
      ...state,
    },
  }
}

const mounted: ReturnType<typeof mount>[] = []

function mountDetail(snap: ServiceSnapshot, tab: "info" | "logs" = "info") {
  const wrapper = mount(ServiceDetail, { props: { snapshot: snap, tab }, attachTo: document.body })
  mounted.push(wrapper)
  return wrapper
}

afterEach(() => {
  // 组件挂载即起 3s live_detail 轮询，逐例卸载防计时器跨用例泄漏
  while (mounted.length) mounted.pop()?.unmount()
})

beforeEach(() => {
  setActivePinia(createPinia())
  vi.clearAllMocks()
  vi.mocked(api.liveDetail).mockResolvedValue({
    metrics: [],
    processes: [],
    probes: [],
    events: [],
  })
})

/** 动作行按钮文案（页签段按钮带 role=tab，按 data-parity 容器收窄到动作行后排除） */
function actionButtons(wrapper: ReturnType<typeof mount>) {
  return wrapper
    .find('[data-parity="detail-actions"]')
    .findAll("button")
    .filter((b) => !b.attributes("role")) // 页签段按钮 role=tab，排除
    .map((b) => ({ text: b.text().trim(), disabled: (b.element as HTMLButtonElement).disabled }))
}

describe("ServiceDetail 页头动作行（主按钮随状态切换）", () => {
  it("停止态：动作行只有主按钮「启动」（Finder/页签已迁 TitleBar）；点击 emit start", async () => {
    const wrapper = mountDetail(snapshot())
    const buttons = actionButtons(wrapper)
    expect(buttons.map((b) => b.text)).toEqual([t("common.start")])
    await wrapper
      .find('[data-parity="detail-actions"]')
      .findAll("button")
      .find((b) => b.text().trim() === t("common.start"))
      ?.trigger("click")
    expect(wrapper.emitted("start")).toHaveLength(1)
  })

  it("运行态 + 可访问：主按钮「打开」，次按钮 停止在前/重启在后；点击分别 emit stop/restart", async () => {
    const wrapper = mountDetail(
      snapshot({ url: "http://127.0.0.1:8000" }, { status: "running", pid: 48213 }),
    )
    const buttons = actionButtons(wrapper)
    expect(buttons.map((b) => b.text)).toEqual([
      t("ctx.openUrl"),
      t("common.stop"),
      t("common.restart"),
    ])
    expect(buttons.every((b) => !b.disabled)).toBe(true)
    const zone = wrapper.find('[data-parity="detail-actions"]').findAll("button")
    await zone.find((b) => b.text().trim() === t("common.stop"))?.trigger("click")
    await zone.find((b) => b.text().trim() === t("common.restart"))?.trigger("click")
    expect(wrapper.emitted("stop")).toHaveLength(1)
    expect(wrapper.emitted("restart")).toHaveLength(1)
  })

  it("启动中：主按钮禁用转 spinner；「打开」禁用（未运行）", async () => {
    const starting = mountDetail(snapshot({ url: "http://127.0.0.1:8000" }, { status: "starting" }))
    const buttons = actionButtons(starting)
    expect(buttons.map((b) => b.text)).toEqual([t("common.start"), t("ctx.openUrl")])
    const disabledByText = Object.fromEntries(buttons.map((b) => [b.text, b.disabled]))
    expect(disabledByText[t("common.start")]).toBe(true)
    expect(disabledByText[t("ctx.openUrl")]).toBe(true)
    expect(starting.find('[data-parity="detail-actions"] .animate-spin')).toBeTruthy()

    // 停止态配了访问入口 → 「打开」在场但禁用（同「未运行点不开」口径）
    const stopped = mountDetail(snapshot({ url: "http://127.0.0.1:8000" }))
    const open = actionButtons(stopped).find((b) => b.text === t("ctx.openUrl"))
    expect(open?.disabled).toBe(true)
  })

  it("No UI（无界面服务）：无「打开」主按钮、无 URL 行；运行态次按钮 停止/重启", async () => {
    const wrapper = mountDetail(
      snapshot({ url: "http://127.0.0.1:8000", no_ui: true }, { status: "running", pid: 1 }),
    )
    expect(wrapper.text()).not.toContain("http://127.0.0.1:8000")
    expect(actionButtons(wrapper).map((b) => b.text)).toEqual([
      t("common.stop"),
      t("common.restart"),
    ])
    // 访问体检卡显示「未配置访问」
    expect(wrapper.text()).toContain(t("detail.noUi"))
  })

  it("运行中最近探活失败 → 胶囊转「运行中 · 无响应」，主按钮切「重启」", async () => {
    vi.mocked(api.liveDetail).mockResolvedValue({
      metrics: [],
      processes: [],
      probes: [{ ts_ms: 1, ok: false, latency_ms: 0, error: "connection refused" }],
      events: [],
    })
    const wrapper = mountDetail(
      snapshot({ url: "http://127.0.0.1:8000" }, { status: "running", pid: 1 }),
    )
    await flushPromises()
    expect(wrapper.text()).toContain(t("detail.pillUnreachable"))
    const buttons = actionButtons(wrapper)
    expect(buttons[0].text).toBe(t("common.restart"))
    // 次按钮带「打开」；无响应态没有第二颗重启
    expect(buttons.filter((b) => b.text === t("common.restart"))).toHaveLength(1)
  })
})

describe("ServiceDetail 两栏卡片（detail-optimization 改造）", () => {
  it("Runtime 卡逐行在场；配置在独立 Configuration 卡；右栏两卡在场", async () => {
    const wrapper = mountDetail(
      snapshot({}, { status: "running", pid: 48213, started_at_ms: Date.now() - 3_600_000 }),
    )
    const text = wrapper.text()
    expect(text).toContain(t("detail.runtime"))
    expect(text).toContain(t("detail.port"))
    expect(text).toContain(t("detail.pid"))
    expect(text).toContain("48213")
    expect(text).toContain(t("detail.uptime"))
    expect(text).toContain(t("detail.configuration"))
    expect(text).toContain(t("detail.command"))
    expect(text).toContain(t("detail.path"))
    expect(text).toContain(t("dialog.restartLabel"))
    expect(text).toContain(t("detail.accessCheck"))
    expect(text).toContain(t("detail.resources"))
    expect(text).toContain(t("detail.activity"))
  })

  it("错误态：Runtime 卡错误块（人话归因 + exit code），纯文本可框选（一键复制已退役）", async () => {
    const wrapper = mountDetail(
      snapshot({}, { status: "error", exit_code: 1, message: "端口 9100 被占用" }),
    )
    const text = wrapper.text()
    expect(text).toContain("端口 9100 被占用")
    expect(text).toContain("exit 1")
    // 一键复制退役（2026-10-12）：无 CopyValue/复制图标，值随信息页签根容器框选
    expect(wrapper.findComponent({ name: "CopyValue" }).exists()).toBe(false)
    expect(wrapper.find('[data-parity="detail-scroll"]').classes()).toContain("select-text")
  })

  it("环境变量收进配置卡：默认只出计数打码，点眼睛揭示明细", async () => {
    const wrapper = mountDetail(snapshot({ env: { API_KEY: "secret", NODE_ENV: "dev" } }))
    expect(wrapper.text()).toContain(t("detail.envCount", { n: 2 }))
    expect(wrapper.text()).not.toContain("API_KEY")
    await wrapper.find(`[aria-label="${t("detail.envShow")}"]`).trigger("click")
    expect(wrapper.text()).toContain("API_KEY")
    expect(wrapper.text()).toContain("secret")
  })

  it("命令行不可行内编辑（与 Path 同口径：重定义字段走弹窗），保持可框选纯文本", async () => {
    const wrapper = mountDetail(snapshot({ note: "验收用演示项目" }))
    // 备注是唯一的行内编辑入口：clickToEdit 提示只出现在备注行
    const editable = wrapper.findAll(`span[title="${t("detail.clickToEdit")}"]`)
    expect(editable).toHaveLength(1)
    expect(editable[0].text()).toContain("验收用演示项目")
    // 命令行：点击不进编辑态，无输入框出现
    await wrapper.find("div.select-text.font-mono").trigger("click")
    expect(wrapper.find("input").exists()).toBe(false)
  })

  it("备注行内编辑：点击进编辑态，失焦保存走 updateProject（全量配置回传）", async () => {
    const wrapper = mountDetail(snapshot({ note: "验收用演示项目" }))
    await wrapper.find(`span[title="${t("detail.clickToEdit")}"]`).trigger("click")
    const input = wrapper.find("input")
    expect(input.element.value).toBe("验收用演示项目")
    input.element.value = "本地文档演示"
    await input.trigger("input")
    await input.trigger("blur")
    await flushPromises()
    expect(api.updateProject).toHaveBeenCalledTimes(1)
    const arg = vi.mocked(api.updateProject).mock.calls[0][0] as {
      note: string
      id: string
    }
    expect(arg.note).toBe("本地文档演示")
    expect(arg.id).toBe("demo-api")
  })

  it("行内编辑：点击编辑框外也提交退出（WKWebView 点击非聚焦区不挪 DOM 焦点、blur 不触发的兜底）", async () => {
    const wrapper = mountDetail(snapshot({ note: "验收用演示项目" }))
    await wrapper.find(`span[title="${t("detail.clickToEdit")}"]`).trigger("click")
    expect(wrapper.find("input").exists()).toBe(true)
    // 模拟点页面其它位置：捕获段监听 document pointerdown（值未变 → 只退出不落库）
    document.body.dispatchEvent(new Event("pointerdown", { bubbles: true }))
    await flushPromises()
    expect(wrapper.find("input").exists()).toBe(false)
    expect(api.updateProject).not.toHaveBeenCalled()
  })

  it("行内编辑：点输入框内部（定位光标/选字）不触发提交", async () => {
    const wrapper = mountDetail(snapshot({ note: "验收用演示项目" }))
    await wrapper.find(`span[title="${t("detail.clickToEdit")}"]`).trigger("click")
    const input = wrapper.find("input")
    input.element.dispatchEvent(new Event("pointerdown", { bubbles: true }))
    await flushPromises()
    expect(wrapper.find("input").exists()).toBe(true)
  })
})

describe("本地工具（Tools×Projects 依赖索引，Activity 卡后独立区块）", () => {
  it("有命中渲染（名 mono + 来源文字），点击 emit open-tool 携带身份键", async () => {
    const clitools = useCliToolsStore()
    clitools.projectTools = [
      { project_id: "demo-api", project_name: "演示 API 服务", tools: [["brew:gh:gh", "gh"]] },
    ]
    clitools.tools = [
      {
        tool: {
          key: "brew:gh:gh",
          name: "gh",
          path: "/opt/homebrew/bin/gh",
          source: "homebrew",
          attribution: { kind: "unknown" },
        },
        status: null,
        pinned: false,
      },
    ]
    const wrapper = mountDetail(snapshot())
    expect(wrapper.text()).toContain(t("detail.localTools"))
    const row = wrapper.find(`button[title="${t("detail.localToolsJump", { name: "gh" })}"]`)
    expect(row.exists()).toBe(true)
    expect(row.text()).toContain("gh")
    expect(row.text()).toContain(t("cli.srcHomebrew"))
    await row.trigger("click")
    expect(wrapper.emitted("open-tool")?.at(-1)).toEqual(["brew:gh:gh"])
  })

  it("无命中不渲染区块（空清单是没查到，不是查过没有）", async () => {
    const wrapper = mountDetail(snapshot())
    expect(wrapper.text()).not.toContain(t("detail.localTools"))
  })
})
