import { expect, type Locator } from "@playwright/test"
import { test } from "./fixtures"

/**
 * 一致性契约（parity）：CLI 工具域必须与项目域同规格——2026-09-21 用户
 * 真机验收"设计和交互都和之前的项目有差异"后立的规矩。两域对应元素用
 * data-parity 锚点显式配对（card / card-title / detail-title / detail-scroll /
 * detail-actions / detail-fgrid，2026-09-29 v6 迁移后动作行与信息块同受保护），
 * computed style 逐属性断言：字号/字重/间距/底色/圆角的漂移在这层红掉，
 * 而不是等真机人眼发现。锚点新增 = 在两域组件同时加同名属性。
 */

async function styles(el: Locator, props: string[]) {
  await expect(el.first()).toBeVisible()
  return el.first().evaluate((node, ps) => {
    const cs = getComputedStyle(node)
    return Object.fromEntries(ps.map((p) => [p, cs.getPropertyValue(p)]))
  }, props)
}

async function openProjectDetail(app: MockedApp) {
  await app.page.getByText("文档站").first().click()
  await expect(app.page.locator('[data-parity="detail-title"]')).toBeVisible()
}

async function openCliDetail(app: MockedApp) {
  await app.page.getByRole("button", { name: "工具", exact: true }).click()
  await app.page.getByText("全部工具").click()
  await app.page
    .locator("article")
    .filter({ has: app.page.getByText("gh", { exact: true }) })
    .click()
  await expect(app.page.locator('[data-parity="detail-title"]')).toBeVisible()
}

async function backToGallery(app: MockedApp) {
  await app.page.getByRole("button", { name: "返回画廊" }).click()
  await expect(app.page.locator('[data-parity="card"]').first()).toBeVisible()
}

test("卡片容器与标题：两域同规格", async ({ app }) => {
  const { page } = app
  const cardProps = ["border-radius", "border-width", "border-color", "padding", "background-color"]
  const titleProps = ["font-size", "font-weight", "line-height", "color"]
  const projectCard = await styles(page.locator('[data-parity="card"]'), cardProps)
  const projectTitle = await styles(page.locator('[data-parity="card-title"]'), titleProps)
  await page.getByRole("button", { name: "工具", exact: true }).click()
  await page.getByText("全部工具").click()
  const cliCard = await styles(page.locator('[data-parity="card"]'), cardProps)
  const cliTitle = await styles(page.locator('[data-parity="card-title"]'), titleProps)
  expect(cliCard).toEqual(projectCard)
  expect(cliTitle).toEqual(projectTitle)
})

test("详情：标题/滚动区/卡片岛底色两域同规格", async ({ app }) => {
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

test("详情 v6 迁移结构：动作行与 fgrid 信息块两域同规格", async ({ app }) => {
  const { page } = app
  const fgridProps = [
    "grid-template-columns",
    "column-gap",
    "row-gap",
    "padding-top",
    "padding-bottom",
    "border-top-width",
    "border-bottom-width",
  ]
  const actionProps = ["display", "justify-content", "gap", "align-items"]
  await openProjectDetail(app)
  const pGrid = await styles(page.locator('[data-parity="detail-fgrid"]'), fgridProps)
  const pActions = await styles(page.locator('[data-parity="detail-actions"]'), actionProps)
  await backToGallery(app)
  await openCliDetail(app)
  const cGrid = await styles(page.locator('[data-parity="detail-fgrid"]'), fgridProps)
  const cActions = await styles(page.locator('[data-parity="detail-actions"]'), actionProps)
  expect(cGrid).toEqual(pGrid)
  expect(cActions).toEqual(pActions)
})

test("详情态交互契约（v6 动作归位）：TitleBar 收敛为记录级管理，对象级高频在页头动作行", async ({
  app,
}) => {
  const { page } = app
  await openCliDetail(app)
  // TitleBar 详情态收敛：返回 + 置顶 + ⋯；画廊语境的搜索框退出
  await expect(page.getByRole("button", { name: "返回画廊" })).toBeVisible()
  await expect(page.getByTitle("置顶")).toBeVisible()
  await expect(page.getByPlaceholder("搜索")).toBeHidden()
  // 侧栏全屏让位（对齐项目详情态）
  await expect(page.getByText("全部工具")).toBeHidden()
  // 对象级高频动作在页头动作行（图标+文字双编码；gh 有新版本 → 「更新」在场）。
  // Finder 频率归位对调（2026-09-29）：工具域收 ⋯ 菜单 → 动作行不在场
  const actions = page.locator('[data-parity="detail-actions"]')
  await expect(actions.getByRole("button", { name: "更新", exact: true })).toBeVisible()
  await expect(actions.getByRole("button", { name: "检查更新", exact: true })).toBeVisible()
  await expect(actions.getByRole("button", { name: "在 Finder 中显示" })).toHaveCount(0)
  // 操作组不再驻标题栏（检查/更新/帮助手册图标钮已迁出）
  await expect(page.locator("header").getByTitle("检查更新")).toHaveCount(0)
  await expect(page.locator("header").getByTitle("更新", { exact: true })).toHaveCount(0)
  await expect(page.locator("header").getByTitle("帮助手册")).toHaveCount(0)
  // 动作行可用：置顶走 cli_set_user
  await page.getByTitle("置顶").click()
  const calls = await app.invoked()
  const pinCall = calls.find((c) => c.cmd === "cli_set_user")
  expect(pinCall?.args).toMatchObject({ key: "brew:gh:gh", patch: { pinned: true } })
  // 返回清单
  await backToGallery(app)
})
