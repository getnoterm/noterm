import { expect } from "@playwright/test"
import { test } from "./fixtures"

/**
 * 约定契约：tooltip 类型与动效参数的一致性（2026-09-21 用户两连问后立的规矩
 * ——"分段控制用了 .nt-tip 而工具栏其它按钮都是 :title"、"滑块动效要和全局
 * 一致"，这类漂移不该等真机人眼发现）。
 *
 * 能测的：属性约定（:title vs .nt-tip/data-tip）、过渡参数（缓动曲线/时长/
 * 位移）。不能测的：动效观感是否顺、WKWebView 是否真的渲染原生 title
 * （本套件跑 Chromium）、原生 NSMenu——那些仍是真人验收的领地。
 */

/** 设计系统唯一缓动（style.css --ease-smooth） */
const SMOOTH = "cubic-bezier(0.2, 0.8, 0.2, 1)"
/** Tailwind transition 工具类的默认曲线（允许存在，但签名元素必须用 SMOOTH） */
const TW_DEFAULT = "cubic-bezier(0.4, 0, 0.2, 1)"

/** 过渡属性列表切分：cubic-bezier(...) 内部的逗号不是分隔符 */
function splitList(value: string): string[] {
  return value.split(/,(?=\s*(?:cubic-bezier\(|ease|linear|steps\(|jump-))/).map((s) => s.trim())
}

test.describe("tooltip 约定", () => {
  test("工具栏图标按钮一律 :title，禁止混入 .nt-tip/data-tip", async ({ app }) => {
    const { page } = app
    const buttons = page.locator("header button")
    await expect(buttons.first()).toBeVisible()
    const report = await buttons.evaluateAll((bs) => ({
      total: bs.length,
      noTitle: bs
        .filter((b) => !b.hasAttribute("title"))
        .map((b) => b.getAttribute("aria-label") ?? b.innerHTML.slice(0, 40)),
      ntTip: bs.filter((b) => b.classList.contains("nt-tip") || b.hasAttribute("data-tip")).length,
    }))
    expect(report.total).toBeGreaterThanOrEqual(4)
    expect(report.noTitle, "工具栏按钮缺 title").toEqual([])
    expect(report.ntTip, "工具栏按钮混入 .nt-tip（应走 :title 约定）").toBe(0)
  })

  test("可见提示组件走 .nt-tip，文案在 data-tip", async ({ app }) => {
    const { page } = app
    await page.getByRole("button", { name: "工具", exact: true }).click()
    await page
      .locator("article")
      .filter({ has: page.getByText("gh", { exact: true }) })
      .click()
    await page.getByRole("button", { name: "修正" }).click()
    const tip = page.getByRole("dialog", { name: "修正安装归因" }).locator(".nt-tip")
    await expect(tip).toHaveCount(1)
    expect(await tip.getAttribute("data-tip")).toBeTruthy()
  })
})

test.describe("动效一致性", () => {
  test("分段滑块：正方形段、全局缓动 0.2s、位移 30px", async ({ appRaw }) => {
    const { page } = appRaw
    const thumb = page.locator('header [role="group"] > span')
    await expect(thumb).toBeVisible()

    const cs = await thumb.evaluate((el) => {
      const s = getComputedStyle(el)
      return {
        prop: s.transitionProperty,
        dur: s.transitionDuration,
        tf: s.transitionTimingFunction,
      }
    })
    expect(cs.prop).toContain("transform")
    expect(cs.dur).toBe("0.2s")
    expect(cs.tf).toBe(SMOOTH)

    // 行为：项目 → 工具 滑块平移 30px（段宽 28 + 间距 2），切回归零；
    // 段必须是正方形（用户验收：长方形段与工具栏其它按钮不一致）
    const dims = await thumb.evaluate((el) => ({
      w: el.getBoundingClientRect().width,
      h: el.getBoundingClientRect().height,
    }))
    expect(dims.w).toBe(dims.h)
    await page.getByRole("button", { name: "工具", exact: true }).click()
    await expect(thumb).toHaveCSS("transform", "matrix(1, 0, 0, 1, 30, 0)")
    await page.getByRole("button", { name: "项目", exact: true }).click()
    await expect(thumb).toHaveCSS("transform", "matrix(1, 0, 0, 1, 0, 0)")
  })

  test("签名过渡元素走全局缓动（侧栏宽度 / tooltip 气泡）", async ({ appRaw }) => {
    const { page } = appRaw
    // 侧栏拖宽过渡（App.vue aside：width 200ms smooth）
    const asideTf = await page
      .locator("aside")
      .first()
      .evaluate((el) => getComputedStyle(el).transitionTimingFunction)
    expect(asideTf).toBe(SMOOTH)

    // tooltip 气泡（伪元素）：0.15s smooth——开工具详情进 sheet 取一个 .nt-tip
    await page.getByRole("button", { name: "工具", exact: true }).click()
    await page
      .locator("article")
      .filter({ has: page.getByText("gh", { exact: true }) })
      .click()
    await page.getByRole("button", { name: "修正" }).click()
    const tip = page.getByRole("dialog", { name: "修正安装归因" }).locator(".nt-tip")
    await expect(tip).toBeVisible()
    const tipCs = await tip.evaluate((el) => {
      const s = getComputedStyle(el, "::after")
      return { dur: s.transitionDuration, tf: s.transitionTimingFunction }
    })
    // 双属性过渡（opacity/transform 各一条），逐项校验
    for (const d of tipCs.dur.split(",")) expect(d.trim()).toBe("0.15s")
    for (const tf of splitList(tipCs.tf)) expect(tf).toBe(SMOOTH)
  })

  test("全页过渡曲线白名单：只允许全局平滑与 Tailwind 默认", async ({ appRaw }) => {
    const { page } = appRaw
    await expect(page.locator('[data-parity="card"]').first()).toBeVisible()
    const curves = await page.evaluate(() => {
      const counts = new Map<string, number>()
      for (const el of document.querySelectorAll<HTMLElement>("body *")) {
        const s = getComputedStyle(el)
        const durations = s.transitionDuration.split(",")
        if (!durations.some((d) => d.trim() !== "0s")) continue
        for (const tf of s.transitionTimingFunction.split(
          /,(?=\s*(?:cubic-bezier\(|ease|linear|steps\(|jump-))/,
        )) {
          const key = tf.trim()
          counts.set(key, (counts.get(key) ?? 0) + 1)
        }
      }
      return Object.fromEntries(counts)
    })
    const allowed = new Set([SMOOTH, TW_DEFAULT])
    const offenders = Object.entries(curves).filter(([k]) => !allowed.has(k))
    expect(offenders, `出现白名单外的过渡曲线：${JSON.stringify(curves)}`).toEqual([])
  })
})
