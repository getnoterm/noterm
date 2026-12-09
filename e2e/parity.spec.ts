import { expect, type Locator } from "@playwright/test"
import { test } from "./fixtures"

/**
 * Parity contract: the CLI tools domain must match the projects domain —
 * a rule established after real-machine user acceptance found "the
 * design and interaction differ from the projects side". Corresponding
 * elements of the two domains are explicitly paired with data-parity
 * anchors (card / card-title / detail-title / detail-scroll /
 * detail-actions / detail-fgrid; after the v6 migration the action row
 * and info block are both covered), asserted computed-style property by
 * property: drifts in font size/weight/spacing/background/radius go red
 * here instead of waiting for a human eye on a real machine. Adding an
 * anchor = adding the same attribute to both domains' components.
 */

async function styles(el: Locator, props: string[]) {
  await expect(el.first()).toBeVisible()
  return el.first().evaluate((node, ps) => {
    const cs = getComputedStyle(node)
    return Object.fromEntries(ps.map((p) => [p, cs.getPropertyValue(p)]))
  }, props)
}

async function openProjectDetail(app: MockedApp) {
  await app.page.getByText("Docs Site").first().click()
  await expect(app.page.locator('[data-parity="detail-title"]')).toBeVisible()
}

async function openCliDetail(app: MockedApp) {
  await app.page.getByRole("button", { name: "Tools", exact: true }).click()
  await app.page.getByText("All tools").click()
  await app.page
    .locator("article")
    .filter({ has: app.page.getByText("gh", { exact: true }) })
    .click()
  await expect(app.page.locator('[data-parity="detail-title"]')).toBeVisible()
}

async function backToGallery(app: MockedApp) {
  await app.page.getByRole("button", { name: "Back to gallery" }).click()
  await expect(app.page.locator('[data-parity="card"]').first()).toBeVisible()
}

test("Card container and title: same spec in both domains", async ({ app }) => {
  const { page } = app
  const cardProps = ["border-radius", "border-width", "border-color", "padding", "background-color"]
  const titleProps = ["font-size", "font-weight", "line-height", "color"]
  const projectCard = await styles(page.locator('[data-parity="card"]'), cardProps)
  const projectTitle = await styles(page.locator('[data-parity="card-title"]'), titleProps)
  await page.getByRole("button", { name: "Tools", exact: true }).click()
  await page.getByText("All tools").click()
  const cliCard = await styles(page.locator('[data-parity="card"]'), cardProps)
  const cliTitle = await styles(page.locator('[data-parity="card-title"]'), titleProps)
  expect(cliCard).toEqual(projectCard)
  expect(cliTitle).toEqual(projectTitle)
})

test("Detail: title/scroll area/card-island background same spec in both domains", async ({
  app,
}) => {
  const { page } = app
  const titleProps = ["font-size", "font-weight", "letter-spacing", "line-height", "color"]
  const scrollProps = ["padding-left", "padding-right", "padding-bottom"]
  await openProjectDetail(app)
  const pTitle = await styles(page.locator('[data-parity="detail-title"]'), titleProps)
  const pScroll = await styles(page.locator('[data-parity="detail-scroll"]'), scrollProps)
  const pBg = await styles(page.locator(".vt-project-card"), ["background-color"])
  const pBar = await styles(page.locator("header"), ["background-color", "border-bottom-color"])
  await backToGallery(app)
  await openCliDetail(app)
  const cTitle = await styles(page.locator('[data-parity="detail-title"]'), titleProps)
  const cScroll = await styles(page.locator('[data-parity="detail-scroll"]'), scrollProps)
  const cBg = await styles(page.locator(".vt-cli-card"), ["background-color"])
  const cBar = await styles(page.locator("header"), ["background-color", "border-bottom-color"])
  expect(cTitle).toEqual(pTitle)
  expect(cScroll).toEqual(pScroll)
  expect(cBg).toEqual(pBg)
  expect(cBar).toEqual(pBar)
})

test("Detail action row same spec in both domains (after the projects-domain detail-optimization card-ization: fgrid is tools-domain-only and no longer compared cross-domain)", async ({
  app,
}) => {
  const { page } = app
  const actionProps = ["display", "justify-content", "gap", "align-items"]
  await openProjectDetail(app)
  const pActions = await styles(page.locator('[data-parity="detail-actions"]'), actionProps)
  await backToGallery(app)
  await openCliDetail(app)
  const cActions = await styles(page.locator('[data-parity="detail-actions"]'), actionProps)
  expect(cActions).toEqual(pActions)
})

test("Detail-state interaction contract (v6 action relocation): TitleBar reduced to record-level management; object-level frequent actions in the header action row", async ({
  app,
}) => {
  const { page } = app
  await openCliDetail(app)
  // TitleBar in detail state is minimal: back + pin + ⋯; the
  // gallery-context search box steps aside
  await expect(page.getByRole("button", { name: "Back to gallery" })).toBeVisible()
  await expect(page.getByTitle("Pin")).toBeVisible()
  await expect(page.getByPlaceholder("Search")).toBeHidden()
  // The sidebar yields to full-width content (aligned with the project
  // detail state)
  await expect(page.getByText("All tools")).toBeHidden()
  // Object-level frequent actions live in the header action row (icon +
  // text double-encoded; gh has a new version → "Update" is present).
  // The Finder frequency swapped homes (v6 relocation): the tools domain
  // keeps it in the ⋯ menu → not in the action row
  const actions = page.locator('[data-parity="detail-actions"]')
  await expect(actions.getByRole("button", { name: "Update", exact: true })).toBeVisible()
  await expect(
    actions.getByRole("button", { name: "Check for updates", exact: true }),
  ).toBeVisible()
  await expect(actions.getByRole("button", { name: "Reveal in Finder" })).toHaveCount(0)
  // The operation group no longer lives in the title bar (the
  // check/update/help icon buttons have moved out)
  await expect(page.locator("header").getByTitle("Check for updates")).toHaveCount(0)
  await expect(page.locator("header").getByTitle("Update", { exact: true })).toHaveCount(0)
  await expect(page.locator("header").getByTitle("Help manual")).toHaveCount(0)
  // The action row works: pinning goes through cli_set_user
  await page.getByTitle("Pin").click()
  const calls = await app.invoked()
  const pinCall = calls.find((c) => c.cmd === "cli_set_user")
  expect(pinCall?.args).toMatchObject({ key: "brew:gh:gh", patch: { pinned: true } })
  // Back to the list
  await backToGallery(app)
})
