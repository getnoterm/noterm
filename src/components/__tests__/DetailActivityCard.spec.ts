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
  locale.value = "en"
})

describe("DetailActivityCard (activity card)", () => {
  const now = Date.now()
  const events = [
    ev(now - 60_000, "gui", "start", "npm run dev · pid 1"),
    ev(now - 120_000, "mcp", "crash", "exit 1"),
    ev(now - 3 * 86_400_000, "system", "adopt", "pgid 8796"),
  ]

  it("sorted new → old, grouped by date (today / concrete date), times as HH:mm", () => {
    const w = mount(DetailActivityCard, { props: { events } })
    const text = w.text()
    expect(text.indexOf("Start")).toBeLessThan(text.indexOf("Crashed"))
    expect(text).toContain("Today")
    expect(text).toContain("System")
    expect(text).toContain("pgid 8796")
  })

  it("Agent channel badges (mcp/api) distinguished from GUI/System (blue class vs neutral class)", () => {
    const w = mount(DetailActivityCard, { props: { events } })
    const html = w.html()
    expect(html).toContain("bg-accent-wash") // agent channel
    expect(html).toContain("bg-fill-hover") // neutral source
  })

  it("times are always 24-hour: en's 12-hour PM suffix would overflow the 38px time column (regression pin)", () => {
    locale.value = "en"
    // 15:30 chosen arbitrarily: 12-hour would render "3:30 PM"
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

  it('collapsed to 8 by default; the trailing "show N earlier" expands everything', async () => {
    const many = Array.from({ length: 12 }, (_, i) => ev(now - i * 60_000, "gui", "restart"))
    const w = mount(DetailActivityCard, { props: { events: many } })
    expect(w.text()).toContain("Show 4 earlier")
    await w.find("button").trigger("click")
    await flushPromises()
    expect(w.find("button").exists()).toBe(false)
    expect(w.text()).not.toContain("Show")
  })

  it("empty events = honest empty state (no activity yet)", () => {
    const w = mount(DetailActivityCard, { props: { events: [] } })
    expect(w.text()).toContain("No activity yet")
  })
})
