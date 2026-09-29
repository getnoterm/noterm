import { expect } from "@playwright/test"
import { test } from "./fixtures"

/**
 * 黄金路径 E2E（headless）：项目画廊/详情 + 工具清单/详情/归因/备注/检查/复制。
 * 同时承担视觉回归基准——"样式不一致"在这层红掉，而不是等人眼验收。
 * 视觉断言（截图）用 --update-snapshots 重建基准；行为断言与截图无关。
 */

test.describe("项目域", () => {
  test("画廊卡片渲染（备注/状态/栈）", async ({ app }) => {
    const { page } = app
    await expect(page.getByText("演示 API 服务")).toBeVisible()
    await expect(page.getByText("验收用演示项目")).toBeVisible()
    await expect(page.getByText("端口 9100 被占用")).toBeVisible()
    await expect(page).toHaveScreenshot("gallery-card.png")
  })

  test("打开详情再返回", async ({ app }) => {
    const { page } = app
    await page.getByText("文档站").first().click()
    await expect(page.getByText("启动命令")).toBeVisible()
    await expect(page).toHaveScreenshot("project-detail.png")
    await page.getByRole("button", { name: "返回画廊" }).click()
    await expect(page.getByText("演示 API 服务")).toBeVisible()
  })

  test("menu-action 切列表视图", async ({ app }) => {
    const { page } = app
    await app.emit("menu-action", "view-list")
    await expect(page.getByText("文档站").first()).toBeVisible()
    await expect(page).toHaveScreenshot("gallery-list.png")
  })
})

test.describe("CLI 工具域", () => {
  test.beforeEach(async ({ app }) => {
    // 侧栏"工具"分组标题不可点；域切换走导航项"全部工具"
    await app.page.getByRole("button", { name: "工具", exact: true }).click()
    await app.page.getByText("全部工具").click()
    await expect(app.page.getByText("gh")).toBeVisible()
  })

  test("清单卡片渲染（备注上卡片/置顶/来源）", async ({ app }) => {
    const { page } = app
    // 备注是用户写的，卡片副行必须直接可见（2026-09-21 验收要求）
    await expect(page.getByText("主力 Agent CLI")).toBeVisible()
    await expect(page.getByText("同事写的发布工具")).toBeVisible()
    await expect(page).toHaveScreenshot("cli-gallery-card.png")
  })

  test("工具详情与形变锚点", async ({ app }) => {
    const { page } = app
    await page.locator("article", { hasText: "gh" }).click()
    await expect(page.getByText("可执行文件")).toBeVisible()
    // 详情根携带形变锚点类（View Transitions 与项目域同配方）
    await expect(page.locator(".vt-cli-card")).toHaveCount(1)
    await expect(page).toHaveScreenshot("cli-detail.png")
  })

  test("归因行只承载信息：修正入口收进 ⋯ 菜单（sheet 行为由组件测试覆盖）", async ({ app }) => {
    const { page } = app
    await page.locator("article", { hasText: "gh" }).click()
    await expect(page.getByText("安装归因")).toBeVisible()
    // 信息表行内不放操作按钮（2026-09-24 裁定；原生 ⋯ 菜单 mock 环境不可驱动）
    await expect(page.getByRole("button", { name: "修正" })).toHaveCount(0)
  })

  test("备注即点即编：失焦自动保存并回流显示", async ({ app }) => {
    const { page } = app
    await page.locator("article", { hasText: "gh" }).click()
    await page.getByRole("button", { name: "添加备注" }).click()
    const input = page.getByPlaceholder("如：公司内部发布工具")
    await expect(input).toBeFocused()
    await input.fill("内部发布工具")
    await input.blur()
    // 保存走 cli_set_user（写人工层），事件回流后详情原位显示新备注
    const calls = await app.invoked()
    const setUserCall = calls.find((c) => c.cmd === "cli_set_user")
    expect(setUserCall?.args).toMatchObject({ key: "brew:gh:gh", patch: { note: "内部发布工具" } })
    await expect(page.getByText("内部发布工具")).toBeVisible()
  })

  test("卡片 ⟳ 只检查该工具", async ({ app }) => {
    const { page } = app
    await page.locator("article", { hasText: "gh" }).locator(".control-btn").click()
    const calls = await app.invoked()
    const checkCall = calls.find((c) => c.cmd === "cli_check_updates")
    expect(checkCall?.args).toEqual({ key: "brew:gh:gh" })
  })

  test("单工具检查 spinner 随事件回流清除（不靠 15s 兜底）", async ({ app }) => {
    const { page } = app
    await page
      .locator("article")
      .filter({ has: page.getByText("gh", { exact: true }) })
      .click()
    await page.getByTitle("检查更新").click()
    // 点击即局部转圈
    const spin = page.locator("header button .animate-spin")
    await expect(spin).toHaveCount(1)
    // mock 的 cli_check_updates 会广播 cli-event → 前端重拉快照 → spinner 清
    await expect(spin).toHaveCount(0, { timeout: 3000 })
  })

  test("自定义命令（独立工具）：配置后出检查/更新按钮，执行携带 kind", async ({ app }) => {
    const { page } = app
    // dws：standalone + check_cmd/update_cmd
    await page
      .locator("article")
      .filter({ has: page.getByText("dws", { exact: true }) })
      .click()
    // 无更新源 → 无状态徽章；有自定义命令 → ⟳ 与 ⬇ 都在
    await expect(page.getByText("未检查", { exact: true })).toHaveCount(0)
    await expect(page.getByTitle("检查更新")).toBeVisible()
    await expect(page.getByTitle("更新", { exact: true })).toBeVisible()
    await page.getByTitle("检查更新").click()
    const calls = await app.invoked()
    const call = calls.find((c) => c.cmd === "cli_run_user_command")
    expect(call?.args).toEqual({ key: "bin:dws:/Users/demo/.local/bin", kind: "check" })
    // 右栏指令卡显示自定义命令
    await expect(page.locator("aside").getByText("dws self update")).toBeVisible()
  })

  test("更新动作（二期）：有新版本时 TitleBar 出更新按钮，点击只作用于该工具", async ({ app }) => {
    const { page } = app
    // gh：brew + update_available → canUpdate
    await page
      .locator("article")
      .filter({ has: page.getByText("gh", { exact: true }) })
      .click()
    const updateBtn = page.getByTitle("更新", { exact: true })
    await expect(updateBtn).toBeVisible()
    // 图标必须真实渲染——未导入的组件会静默渲染为空（AGENTS.md 已知坑，
    // ArrowDownToLine 曾漏导入且两道检查全绿）
    await expect(updateBtn.locator("svg")).toBeVisible()
    await updateBtn.click()
    const calls = await app.invoked()
    const action = calls.find((c) => c.cmd === "cli_run_action")
    expect(action?.args).toEqual({ key: "brew:gh:gh", action: "update" })
    // claude：已是最新 → 更新按钮不显示
    await page.getByRole("button", { name: "返回画廊" }).click()
    await page
      .locator("article")
      .filter({ has: page.getByText("claude", { exact: true }) })
      .click()
    await expect(page.getByTitle("更新", { exact: true })).toBeHidden()
  })

  test("复制路径：就近反馈而非 toast（操作驻 TitleBar，反馈在路径行）", async ({ app }) => {
    const { page } = app
    // 精确匹配工具名：子串会撞上 gh 卡的"Claude Code 装的"归因
    await page
      .locator("article")
      .filter({ has: page.getByText("claude", { exact: true }) })
      .click()
    // 复制走详情路径行点击（CopyValue，与项目域同组件同 hover 语言）
    await page
      .locator(".vt-cli-card .copy-item")
      .filter({ hasText: "/opt/homebrew/bin/claude" })
      .click()
    await expect.poll(() => app.clipboard()).toContainEqual("/opt/homebrew/bin/claude")
    // 绿勾就地出现在详情路径行，不是 toast
    await expect(page.locator(".vt-cli-card svg.text-status-running")).toBeVisible()
    // 信息表：包名值区（registry 链接随值走）+ 包含命令行（bins 并回左表）；
    // 右栏只剩动作与制品（指令/子命令/输出）——2026-09-27 高度平衡重构
    await expect(page.getByText("@scope/claude-code", { exact: true })).toBeVisible()
    await expect(page.getByText("包含命令")).toBeVisible()
    await expect(page.getByText("claude-agent", { exact: true })).toBeVisible()
  })
})

test.describe("Agents 域", () => {
  test.beforeEach(async ({ app }) => {
    await app.page.getByRole("button", { name: "Agent", exact: true }).click()
    await expect(app.page.getByText("全部 Agent")).toBeVisible()
  })

  test("清单只渲染识别出的 Agent；侧栏单域可见", async ({ app }) => {
    const { page } = app
    await expect(page.getByText("codex", { exact: true }).first()).toBeVisible()
    await expect(page.getByText("askdev", { exact: true })).toBeVisible()
    await expect(page.getByText("claude", { exact: true }).first()).toBeVisible()
    // 普通工具不进 Agent 清单（gh 是 Claude Code 装的，但不是 Agent）
    await expect(page.locator("article", { hasText: "gh" })).toHaveCount(0)
    // 侧栏只渲染激活域的分组（单域可见 = 无双激活）
    await expect(page.getByText("全部工具")).toHaveCount(0)
    await expect(page).toHaveScreenshot("agents-gallery-card.png")
  })

  test("Agent 详情：反向索引行，点击跨域跳到工具详情", async ({ app }) => {
    const { page } = app
    await page
      .locator("article")
      .filter({ has: page.getByText("codex", { exact: true }) })
      .click()
    await expect(page.getByText("由此 Agent 安装的工具")).toBeVisible()
    // dws 归因 Codex（上报名互含匹配）→ 反向索引行在场
    await expect(page.locator('button[title="dws"]')).toBeVisible()
    await expect(page).toHaveScreenshot("agents-detail.png")
    // 行点击 → 跳到工具域的 dws 详情（详情→详情，域随跳转切换）
    await page.locator('button[title="dws"]').click()
    await expect(page.getByText("可执行文件")).toBeVisible()
    await expect(page.getByText("由此 Agent 安装的工具")).toHaveCount(0)
    await expect(page.getByRole("button", { name: "工具", exact: true })).toHaveAttribute(
      "aria-pressed",
      "true",
    )
    // 返回清单落在工具域（侧栏分组随域）
    await page.getByRole("button", { name: "返回画廊" }).click()
    await expect(page.getByText("全部工具")).toBeVisible()
  })

  test("空 Agent 详情的反向索引诚实陈述空态", async ({ app }) => {
    const { page } = app
    // askdev（名录识别，无归因）没有归因到它的工具
    await page
      .locator("article")
      .filter({ has: page.getByText("askdev", { exact: true }) })
      .click()
    await expect(page.getByText("还没有工具归因到这个 Agent")).toBeVisible()
  })
})

test.describe("工具详情增强（registry 元数据与文件事实）", () => {
  test.beforeEach(async ({ app }) => {
    await app.page.getByRole("button", { name: "工具", exact: true }).click()
    await app.page.getByText("全部工具").click()
  })

  test("简介行与 License 行：有值渲染（registry 查回的数据）", async ({ app }) => {
    const { page } = app
    await page
      .locator("article")
      .filter({ has: page.getByText("gh", { exact: true }) })
      .click()
    // 页头名称下的简介行
    await expect(page.getByText("GitHub 官方命令行工具")).toBeVisible()
    // 信息表的 License 行（有值才渲染）
    await expect(page.getByText("许可证")).toBeVisible()
    await expect(page.getByText("MIT")).toBeVisible()
    // 无 registry 元数据的工具不渲染这两行
    await page.getByRole("button", { name: "返回画廊" }).click()
    await page
      .locator("article")
      .filter({ has: page.getByText("rg", { exact: true }) })
      .click()
    await expect(page.getByText("许可证")).toHaveCount(0)
  })

  test("独立安装工具：文件大小 + 代码签名（未签名=警告点+文字）", async ({ app }) => {
    const { page } = app
    await page
      .locator("article")
      .filter({ has: page.getByText("dws", { exact: true }) })
      .click()
    await expect(page.getByText("文件大小")).toBeVisible()
    await expect(page.getByText("18 MB")).toBeVisible()
    await expect(page.getByText("代码签名")).toBeVisible()
    await expect(page.getByText("未签名", { exact: true })).toBeVisible()
    await expect(page).toHaveScreenshot("cli-detail-standalone-facts.png")
  })
})

test.describe("设置：默认终端", () => {
  test("终端 section：下拉切换默认终端（检测清单来自壳层）", async ({ app }) => {
    const { page } = app
    // 设置经原生菜单打开（⌘,），e2e 走同款 menu-action 事件
    await app.emit("menu-action", "open-settings")
    const section = page.locator("section", { hasText: "终端 / Terminal" })
    await expect(section).toBeVisible()
    // ⓘ 说明在场（设计语言：说明走 tip 不走标题下长文案）
    await expect(section.locator(".nt-tip")).toHaveCount(1)

    const select = section.locator("select")
    await expect(select).toHaveValue("Terminal")
    await select.selectOption("iTerm")
    await expect
      .poll(() => app.invoked().then((xs) => xs.filter((x) => x.cmd === "terminal_set_default")))
      .toHaveLength(1)
    await page.keyboard.press("Escape")
    await expect(section).toBeHidden()
  })
})
