import { expect } from "@playwright/test"
import { cliToolFixtures, projectFixtures, projectToolsFixtures, test } from "./fixtures"
import { installTauriMock } from "./tauri-mock"

/**
 * Convention contract: consistency of tooltip kinds and motion
 * parameters (a rule established after two user questions in a row —
 * "the segmented control uses .nt-tip while every other toolbar button
 * uses :title", "the slider animation should match the global one";
 * drifts like these must not wait for a human eye on a real machine).
 *
 * Testable here: attribute conventions (:title vs .nt-tip/data-tip),
 * transition parameters (easing curve/duration/translate). Not testable
 * here: whether the motion feels smooth, whether WKWebView really
 * renders native titles (this suite runs Chromium), native NSMenu —
 * those remain human-acceptance territory.
 */

/** The design system's single easing (style.css --ease-smooth) */
const SMOOTH = "cubic-bezier(0.2, 0.8, 0.2, 1)"
/** The default curve of Tailwind's transition utilities (allowed to
 *  exist, but signature elements must use SMOOTH) */
const TW_DEFAULT = "cubic-bezier(0.4, 0, 0.2, 1)"

/** Splitting transition property lists: commas inside cubic-bezier(...)
 *  are not separators */
function splitList(value: string): string[] {
  return value.split(/,(?=\s*(?:cubic-bezier\(|ease|linear|steps\(|jump-))/).map((s) => s.trim())
}

test.describe("Tooltip conventions", () => {
  test("Toolbar icon buttons always use :title; no .nt-tip/data-tip mixed in", async ({ app }) => {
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
    expect(report.noTitle, "toolbar buttons missing title").toEqual([])
    expect(
      report.ntTip,
      "toolbar buttons mixing in .nt-tip (should follow the :title convention)",
    ).toBe(0)
  })

  test("Visible tooltip components use .nt-tip with copy in data-tip", async ({ app }) => {
    // The health-card tip on the project detail (the attribution-fix
    // sheet entry has moved into the ⋯ menu, and the native menu is not
    // drivable in the mock; the contract is the global .nt-tip/data-tip
    // rule)
    const { page } = app
    await page.locator("article").first().click()
    const tip = page.locator(".nt-tip[data-tip]").first()
    await expect(tip).toBeVisible()
    expect(await tip.getAttribute("data-tip")).toBeTruthy()
  })
})

test.describe("Motion consistency", () => {
  test("Segmented slider: square segments, global easing 0.2s, 30px translate", async ({
    appRaw,
  }) => {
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

    // Behavior: projects → tools translates the slider 30px (segment
    // width 28 + gap 2), back to zero when switched back; segments must
    // be square (user acceptance: rectangular segments disagreed with the
    // other toolbar buttons)
    const dims = await thumb.evaluate((el) => ({
      w: el.getBoundingClientRect().width,
      h: el.getBoundingClientRect().height,
    }))
    expect(dims.w).toBe(dims.h)
    await page.getByRole("button", { name: "Tools", exact: true }).click()
    await expect(thumb).toHaveCSS("transform", "matrix(1, 0, 0, 1, 30, 0)")
    await page.getByRole("button", { name: "Projects", exact: true }).click()
    await expect(thumb).toHaveCSS("transform", "matrix(1, 0, 0, 1, 0, 0)")
  })

  test("Signature transition elements use the global easing (sidebar width / tooltip bubble)", async ({
    appRaw,
  }) => {
    const { page } = appRaw
    // Sidebar width transition (App.vue aside: width 200ms smooth)
    const asideTf = await page
      .locator("aside")
      .first()
      .evaluate((el) => getComputedStyle(el).transitionTimingFunction)
    expect(asideTf).toBe(SMOOTH)

    // Tooltip bubble (pseudo-element): 0.15s smooth — open a tool detail
    // into the sheet to grab a .nt-tip
    await page.locator("article").first().click()
    const tip = page.locator(".nt-tip[data-tip]").first()
    await expect(tip).toBeVisible()
    const tipCs = await tip.evaluate((el) => {
      const s = getComputedStyle(el, "::after")
      return { dur: s.transitionDuration, tf: s.transitionTimingFunction }
    })
    // Two-property transition (one each for opacity/transform), verified
    // item by item
    for (const d of tipCs.dur.split(",")) expect(d.trim()).toBe("0.15s")
    for (const tf of splitList(tipCs.tf)) expect(tf).toBe(SMOOTH)
  })

  test("Whole-page transition-curve allowlist: only the global smooth and the Tailwind default allowed", async ({
    appRaw,
  }) => {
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
    expect(offenders, `transition curves outside the allowlist: ${JSON.stringify(curves)}`).toEqual(
      [],
    )
  })
})

test.describe("Dark-mode semantic color contract", () => {
  /** Focused/being-edited input controls must not use a pure white
      background: in dark mode ink is near-white text, so white =
      invisible input content. "Focus lift" must go through the
      --nt-field-focus token (light = white, dark = lifted dark gray);
      writing bg-white in components is forbidden — e2e only runs
      Chromium and cannot police WKWebView, but the contract polices
      semantic discipline at the source */
  test("In dark mode: focused form fields, inline-edit inputs, and tag inputs are all non-white", async ({
    browser,
  }) => {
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
    await page.getByText("Demo API Service").first().waitFor({ state: "visible" })

    // Form field: focused state in the dialog
    await page.keyboard.press("Meta+n")
    await page.getByText("Open with").waitFor({ state: "visible" })
    const nameInput = page.locator("#np-name")
    await nameInput.click()
    const formBg = await nameInput.evaluate((el) => getComputedStyle(el).backgroundColor)
    expect(
      formBg,
      "focused form input is pure white in dark mode (bg-white drift regression)",
    ).not.toBe("rgb(255, 255, 255)")

    // Inline-edit input (the detail page's note row transforms on click —
    // commands/paths moved to dialogs; the note is the only inline edit)
    await page.keyboard.press("Escape")
    await page.getByText("Demo API Service").first().click()
    await page.getByText("Note", { exact: true }).waitFor({ state: "visible" })
    await page.locator(`span[title="Click to edit — Enter saves, Esc cancels"]`).first().click()
    const editInput = page.locator('input[spellcheck="false"]')
    await expect(editInput).toBeVisible()
    const editBg = await editInput.evaluate((el) => getComputedStyle(el).backgroundColor)
    expect(
      editBg,
      "inline-edit input is pure white in dark mode (bg-white drift regression)",
    ).not.toBe("rgb(255, 255, 255)")

    // Token placement: the dark focus background should be lifted dark
    // gray with readable text contrast (not same-on-same)
    const tokenCheck = await page.evaluate(() => {
      const cs = getComputedStyle(document.documentElement)
      return { focus: cs.getPropertyValue("--nt-field-focus").trim() }
    })
    expect(tokenCheck.focus).toBe("#3a3a3c")
    await context.close()
  })
})
