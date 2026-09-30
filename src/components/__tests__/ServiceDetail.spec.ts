import { mount } from "@vue/test-utils"
import { createPinia, setActivePinia } from "pinia"
import { beforeEach, describe, expect, it, vi } from "vitest"
import ServiceDetail from "@/components/ServiceDetail.vue"
import { t } from "@/lib/i18n"
import type { ServiceSnapshot, ServiceStatus } from "@/lib/types"
import { useCliToolsStore } from "@/stores/clitools"

// Tauri IPC / 事件层 mock：ServiceDetail 树内的 CopyValue（剪贴板）、
// DetailLiveRail（liveDetail 轮询）与 openExternal 都不触真实壳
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

function mountDetail(snap: ServiceSnapshot, tab: "info" | "logs" = "info") {
  return mount(ServiceDetail, { props: { snapshot: snap, tab }, attachTo: document.body })
}

/** 动作行按钮文案（页签段按钮带 role=tab，按 data-parity 容器收窄到动作行后排除） */
function actionButtons(wrapper: ReturnType<typeof mount>) {
  return wrapper
    .find('[data-parity="detail-actions"]')
    .findAll("button")
    .filter((b) => !b.attributes("role")) // 页签段按钮 role=tab，排除
    .map((b) => ({ text: b.text().trim(), disabled: (b.element as HTMLButtonElement).disabled }))
}

beforeEach(() => {
  setActivePinia(createPinia())
  vi.clearAllMocks()
})

describe("ServiceDetail 页头动作行（v6 动作归位）", () => {
  it("停止态：只有「启动」+ 常驻「在 Finder 中显示」（无重启/打开），点击 emit start/reveal", async () => {
    const wrapper = mountDetail(snapshot())
    const buttons = actionButtons(wrapper)
    expect(buttons.map((b) => b.text)).toEqual([t("common.start"), t("detail.tipReveal")])
    await wrapper
      .find('[data-parity="detail-actions"]')
      .findAll("button")
      .find((b) => b.text().trim() === t("common.start"))
      ?.trigger("click")
    expect(wrapper.emitted("start")).toHaveLength(1)
    wrapper.unmount()
  })

  it("「在 Finder 中显示」（2026-09-29 频率归位对调进动作行）：常驻在场、点击 emit reveal", async () => {
    const wrapper = mountDetail(snapshot({}, { status: "running", pid: 1 }))
    const finder = wrapper
      .find('[data-parity="detail-actions"]')
      .findAll("button")
      .find((b) => b.text().trim() === t("detail.tipReveal"))
    expect(finder).toBeTruthy()
    const finderEl = finder?.element as HTMLButtonElement
    expect(finderEl.disabled).toBe(false)
    await finder?.trigger("click")
    expect(wrapper.emitted("reveal")).toHaveLength(1)
    wrapper.unmount()
  })

  it("运行态 + 访问入口：停止/重启/打开/Finder 都在场，点击分别 emit stop/restart", async () => {
    const wrapper = mountDetail(
      snapshot({ url: "http://127.0.0.1:8000" }, { status: "running", pid: 48213 }),
    )
    const buttons = actionButtons(wrapper)
    expect(buttons.map((b) => b.text)).toEqual([
      t("common.stop"),
      t("common.restart"),
      t("ctx.openUrl"),
      t("detail.tipReveal"),
    ])
    expect(buttons.every((b) => !b.disabled)).toBe(true)
    const zone = wrapper.find('[data-parity="detail-actions"]').findAll("button")
    await zone.find((b) => b.text().trim() === t("common.stop"))?.trigger("click")
    await zone.find((b) => b.text().trim() === t("common.restart"))?.trigger("click")
    expect(wrapper.emitted("stop")).toHaveLength(1)
    expect(wrapper.emitted("restart")).toHaveLength(1)
    wrapper.unmount()
  })

  it("启动中：按钮禁用转 spinner（Finder 常驻不禁用）；停止态配了访问入口 → 「打开」禁用", async () => {
    const starting = mountDetail(snapshot({ url: "http://127.0.0.1:8000" }, { status: "starting" }))
    const buttons = actionButtons(starting)
    expect(buttons.map((b) => b.text)).toEqual([
      t("common.stop"),
      t("ctx.openUrl"),
      t("detail.tipReveal"),
    ])
    const disabledByText = Object.fromEntries(buttons.map((b) => [b.text, b.disabled]))
    expect(disabledByText[t("common.stop")]).toBe(true)
    expect(disabledByText[t("ctx.openUrl")]).toBe(true)
    expect(disabledByText[t("detail.tipReveal")]).toBe(false)
    expect(starting.find('[data-parity="detail-actions"] .animate-spin')).toBeTruthy()
    starting.unmount()

    const stopped = mountDetail(snapshot({ url: "http://127.0.0.1:8000" }))
    const open = actionButtons(stopped).find((b) => b.text === t("ctx.openUrl"))
    expect(open?.disabled).toBe(true)
    stopped.unmount()
  })
})

describe("ServiceDetail 信息块 fgrid（v6 迁移）", () => {
  it("短事实两列成对、长值跨列收尾；状态行不重复（页头徽章已说）", async () => {
    const wrapper = mountDetail(
      snapshot({}, { status: "running", pid: 48213, started_at_ms: Date.now() - 3_600_000 }),
    )
    const grid = wrapper.find('[data-parity="detail-fgrid"]')
    expect(grid.exists()).toBe(true)
    expect(grid.classes()).toContain("fgrid")
    const cells = grid.findAll(".fcell")
    const labels = cells.map((c) => c.find("small").text())
    // 首行成对：端口 | PID
    expect(labels[0]).toBe(t("detail.port"))
    expect(labels[1]).toBe(t("detail.pid"))
    // 长值三连（wide）：访问入口 → 启动命令 → 项目路径
    expect(labels).toContain(t("detail.url"))
    expect(labels).toContain(t("detail.command"))
    expect(labels.at(-1)).toBe(t("detail.path"))
    expect(cells[cells.length - 1].classes()).toContain("wide")
    // 机器值 mono（端口/PID/时间），人话值不 mono（重启策略）
    const restartCell = cells.find((c) => c.find("small").text() === t("dialog.restartLabel"))
    expect(restartCell?.find(".fval").classes()).not.toContain("mono")
    // 状态不在信息块（页头徽章已说）
    expect(labels).not.toContain(t("detail.status"))
    wrapper.unmount()
  })

  it("错误态：错误块 wide 收头（人话归因 + exit code 点击复制）", async () => {
    const wrapper = mountDetail(
      snapshot({}, { status: "error", exit_code: 1, message: "端口 9100 被占用" }),
    )
    const cells = wrapper.find('[data-parity="detail-fgrid"]').findAll(".fcell")
    expect(cells[0].classes()).toContain("wide")
    expect(cells[0].find("small").text()).toBe(t("detail.errorLabel"))
    expect(cells[0].text()).toContain("端口 9100 被占用")
    expect(cells[0].text()).toContain("exit 1")
    wrapper.unmount()
  })

  it("复合区块不硬塞：环境变量保持独立 section（多行 KV + 打码）", async () => {
    const wrapper = mountDetail(snapshot({ env: { API_KEY: "secret", NODE_ENV: "dev" } }))
    const text = wrapper.text()
    expect(text).toContain(t("detail.tabEnv"))
    expect(text).toContain("API_KEY")
    expect(text).toContain("••••••") // 默认打码
    // 环境变量不在 fgrid 格子里（独立 section 承载）
    expect(wrapper.find('[data-parity="detail-fgrid"]').text()).not.toContain("API_KEY")
    wrapper.unmount()
  })
})

describe("本地工具（Tools×Projects 依赖索引，fgrid 后独立区块）", () => {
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
    wrapper.unmount()
  })

  it("无命中不渲染区块（空清单是没查到，不是查过没有）", async () => {
    const wrapper = mountDetail(snapshot())
    expect(wrapper.text()).not.toContain(t("detail.localTools"))
    wrapper.unmount()
  })
})
