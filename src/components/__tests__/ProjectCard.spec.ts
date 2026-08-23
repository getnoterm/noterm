import { mount } from "@vue/test-utils"
import { createPinia } from "pinia"
import { beforeEach, describe, expect, it, vi } from "vitest"
import ProjectCard from "@/components/ProjectCard.vue"
import type { ServiceSnapshot } from "@/lib/types"

// Tauri IPC mock：invoke 记录调用（启停走 start_service/stop_service）
const invokeMock = vi.hoisted(() =>
  vi.fn(async (cmd: string, _args?: Record<string, unknown>) => {
    switch (cmd) {
      case "list_projects":
        return []
      case "start_service":
      case "stop_service":
        return { status: "running", seq: 2 }
      default:
        return null
    }
  }),
)

vi.mock("@tauri-apps/api/core", () => ({ invoke: invokeMock }))
vi.mock("@tauri-apps/api/event", () => ({ listen: vi.fn(async () => () => {}) }))
vi.mock("@tauri-apps/plugin-opener", () => ({
  openUrl: vi.fn(async () => {}),
  revealItemInDir: vi.fn(async () => {}),
}))

function snapshot(overrides: Partial<ServiceSnapshot> = {}): ServiceSnapshot {
  return {
    config: {
      id: "abc123",
      name: "官网前端",
      path: "/tmp/site",
      command: "npm run dev",
      env: {},
      url: "http://localhost:5173",
      stacks: [{ name: "Node.js", version: "20.11.0" }],
      tags: ["web"],
    },
    state: { status: "stopped", seq: 1 },
    ...overrides,
  }
}

function mountCard(snapshotValue: ServiceSnapshot) {
  return mount(ProjectCard, {
    props: { snapshot: snapshotValue },
    global: { plugins: [createPinia()] },
  })
}

beforeEach(() => {
  invokeMock.mockClear()
})

describe("ProjectCard 冒烟", () => {
  it("渲染名称与人话状态；chips 不在卡片上（v5：密集网格不放徽标）", () => {
    const wrapper = mountCard(snapshot())
    expect(wrapper.text()).toContain("官网前端")
    expect(wrapper.text()).toContain("已停止")
    // 技术栈/标签徽标按 v5 反模式移出卡片，由侧栏分组与详情页承载
    expect(wrapper.text()).not.toContain("Node.js")
    expect(wrapper.text()).not.toContain("20.11.0")
    expect(wrapper.text()).not.toContain("web")
    wrapper.unmount()
  })

  it("停止态显示启动按钮，点击走 start_service", async () => {
    const wrapper = mountCard(snapshot())
    const start = wrapper.find("button")
    await start.trigger("click")
    expect(invokeMock).toHaveBeenCalledWith("start_service", { id: "abc123" })
    wrapper.unmount()
  })

  it("运行态显示停止与预览，预览调用系统浏览器", async () => {
    const { openUrl } = await import("@tauri-apps/plugin-opener")
    // started_at_ms 设为 10s 前：跳过 3s"启动中"展示窗口，预览按钮才出现
    const wrapper = mountCard(
      snapshot({ state: { status: "running", seq: 3, started_at_ms: Date.now() - 10_000 } }),
    )
    const buttons = wrapper.findAll("button")
    // 停止按钮是纯图标控件（实心红），按 title 定位；打开（原"访问"）带文字
    const stop = buttons.find((b) => b.attributes("title") === "停止")
    const visit = buttons.find((b) => b.text().includes("打开"))
    expect(stop).toBeTruthy()
    expect(visit).toBeTruthy()
    if (!stop || !visit) throw new Error("停止/打开按钮未渲染")
    await stop.trigger("click")
    expect(invokeMock).toHaveBeenCalledWith("stop_service", { id: "abc123" })
    await visit.trigger("click")
    expect(openUrl).toHaveBeenCalledWith("http://localhost:5173")
    wrapper.unmount()
  })

  it("右键触发 menu 事件并带屏幕坐标", async () => {
    const wrapper = mountCard(snapshot())
    await wrapper.trigger("contextmenu", { clientX: 120, clientY: 80 })
    const emitted = wrapper.emitted("menu")
    expect(emitted).toBeTruthy()
    expect(emitted?.[0]?.[0]).toEqual({ x: 120, y: 80 })
    wrapper.unmount()
  })

  it("卡片不持有键盘职责：Enter/方向键由画廊容器统一处理，卡片不劫持", async () => {
    const wrapper = mountCard(snapshot())
    // 区域键盘模型（v5）：卡片自身不可聚焦、无按键处理器——
    // 键盘路径 = 画廊容器方向键选中 + Enter 开详情（App.vue onGalleryKeydown）
    await wrapper.trigger("keydown", { key: "Enter" })
    await wrapper.trigger("keydown", { key: " " })
    expect(wrapper.emitted("open")).toBeUndefined()
    // 内部按钮 tabindex=-1：Tab 不停靠在卡片元素上（点击照常可用）
    const btn = wrapper.find("button")
    expect(btn.attributes("tabindex")).toBe("-1")
    wrapper.unmount()
  })
})
