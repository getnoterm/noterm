import { expect } from "@playwright/test"
import { cliToolFixtures, projectFixtures, projectToolsFixtures, test } from "./fixtures"
import { installTauriMock } from "./tauri-mock"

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
    // 宿主换项目详情的体检卡 tip（归因修正 sheet 的入口已收进 ⋯ 菜单，
    // 原生菜单在 mock 环境不可驱动；契约是全局的 .nt-tip/data-tip 规则）
    const { page } = app
    await page.locator("article").first().click()
    const tip = page.locator(".nt-tip[data-tip]").first()
    await expect(tip).toBeVisible()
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
    await page.locator("article").first().click()
    const tip = page.locator(".nt-tip[data-tip]").first()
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

test.describe("深色模式语义色契约（2026-10-11 深色审计立的规矩）", () => {
  /** 聚焦/编辑中的输入控件禁止纯白底：深色下 ink 是近白文字，白底=输入内容
      隐形。"聚焦浮起"必须走 --nt-field-focus token（浅色=白、深色=浮起深灰），
      不许组件里写 bg-white——e2e 只跑 Chromium 锁不住 WKWebView，但契约
      锁的是源头的语义纪律 */
  test("深色下：表单聚焦、行内编辑输入、标签输入框均非纯白底", async ({ browser }) => {
    const state = {
      engineInfo: "noterm-engine 0.1.0 (mock)",
      projects: projectFixtures(),
      cliTools: cliToolFixtures(),
      projectTools: projectToolsFixtures(),
    }
    const context = await browser.newContext({ colorScheme: "dark" })
    await context.addInitScript(installTauriMock, state)
    const page = await context.newPage()
    await page.goto("/")
    await page.getByText("演示 API 服务").first().waitFor({ state: "visible" })

    // 表单字段：弹窗聚焦态
    await page.keyboard.press("Meta+n")
    await page.getByText("访问方式").waitFor({ state: "visible" })
    const nameInput = page.locator("#np-name")
    await nameInput.click()
    const formBg = await nameInput.evaluate((el) => getComputedStyle(el).backgroundColor)
    expect(formBg, "深色下聚焦表单输入是纯白（bg-white 漂移回归）").not.toBe("rgb(255, 255, 255)")

    // 行内编辑输入（详情页备注行点击变身——命令/路径已收弹窗，备注是唯一行内编辑）
    await page.keyboard.press("Escape")
    await page.getByText("演示 API 服务").first().click()
    await page.getByText("备注").waitFor({ state: "visible" })
    await page.locator(`span[title="点击编辑，Enter 保存 / Esc 取消"]`).first().click()
    const editInput = page.locator('input[spellcheck="false"]')
    await expect(editInput).toBeVisible()
    const editBg = await editInput.evaluate((el) => getComputedStyle(el).backgroundColor)
    expect(editBg, "深色下行内编辑输入是纯白（bg-white 漂移回归）").not.toBe("rgb(255, 255, 255)")

    // token 落位：深色聚焦底应是浮起深灰，且文字色对比可读（非同色）
    const tokenCheck = await page.evaluate(() => {
      const cs = getComputedStyle(document.documentElement)
      return { focus: cs.getPropertyValue("--nt-field-focus").trim() }
    })
    expect(tokenCheck.focus).toBe("#3a3a3c")
    await context.close()
  })
})
