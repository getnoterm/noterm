import { flushPromises, mount } from "@vue/test-utils"
import { beforeEach, describe, expect, it } from "vitest"
import DetailActivityCard from "@/components/DetailActivityCard.vue"
import { locale } from "@/lib/i18n"
import type { AuditEvent } from "@/lib/types"

function ev(
  ts_ms: number,
  actor: AuditEvent["actor"],
  action: AuditEvent["action"],
  detail?: string,
): AuditEvent {
  return { ts_ms, project_id: "p", actor, action, detail }
}

beforeEach(() => {
  locale.value = "zh"
})

describe("DetailActivityCard（动态卡）", () => {
  const now = Date.now()
  const events = [
    ev(now - 60_000, "gui", "start", "npm run dev · pid 1"),
    ev(now - 120_000, "mcp", "crash", "exit 1"),
    ev(now - 3 * 86_400_000, "system", "adopt", "pgid 8796"),
  ]

  it("新→旧排序，日期分组（今天 / 具体日期），时间 HH:mm", () => {
    const w = mount(DetailActivityCard, { props: { events } })
    const text = w.text()
    expect(text.indexOf("启动")).toBeLessThan(text.indexOf("崩溃"))
    expect(text).toContain("今天")
    expect(text).toContain("系统")
    expect(text).toContain("pgid 8796")
  })

  it("Agent 通道徽章（mcp/api）与 GUI/System 区分（蓝底类 vs 中性类）", () => {
    const w = mount(DetailActivityCard, { props: { events } })
    const html = w.html()
    expect(html).toContain("bg-accent-wash") // agent 通道
    expect(html).toContain("bg-fill-hover") // 中性来源
  })

  it("时间一律 24 小时制：en 语言的 12 小时制 PM 后缀会溢出 38px 时间列（2026-10-12 回归钉）", () => {
    locale.value = "en"
    // 15:30 任选：12 小时制会渲染成 "3:30 PM"
    const afternoon = new Date()
    afternoon.setHours(15, 30, 0, 0)
    const w = mount(DetailActivityCard, {
      props: { events: [ev(afternoon.getTime(), "gui", "start")] },
    })
    const text = w.text()
    expect(text).toContain("15:30")
    expect(text).not.toContain("PM")
    expect(text).not.toContain("AM")
  })

  it("默认收起 8 条，尾部「显示更早的 N 条」展开全量", async () => {
    const many = Array.from({ length: 12 }, (_, i) => ev(now - i * 60_000, "gui", "restart"))
    const w = mount(DetailActivityCard, { props: { events: many } })
    expect(w.text()).toContain("显示更早的 4 条")
    await w.find("button").trigger("click")
    await flushPromises()
    expect(w.find("button").exists()).toBe(false)
    expect(w.text()).not.toContain("显示更早的")
  })

  it("空事件 = 诚实空态（暂无动态）", () => {
    const w = mount(DetailActivityCard, { props: { events: [] } })
    expect(w.text()).toContain("暂无动态")
  })
})
