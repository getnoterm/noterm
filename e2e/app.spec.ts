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

  test("打开详情再返回（页头动作行随状态渲染）", async ({ app }) => {
    const { page } = app
    await page.getByText("文档站").first().click()
    await expect(page.getByText("启动命令")).toBeVisible()
    // 动作行只留对象级动作（2026-10-11 裁定）：停止态主按钮「启动」，
    // 无「重启」/「打开」（未配访问入口）；Finder/编辑收 TitleBar ⋯ 菜单，
    // Info/Logs 页签同迁 TitleBar（detailTab prop 同源）
    const actions = page.locator('[data-parity="detail-actions"]')
    await expect(actions.getByRole("button", { name: "启动", exact: true })).toBeVisible()
    await expect(actions.getByRole("button", { name: "重启", exact: true })).toHaveCount(0)
    await expect(actions.getByRole("button", { name: "打开", exact: true })).toHaveCount(0)
    await expect(actions.getByRole("button", { name: "在 Finder 中显示" })).toHaveCount(0)
    const tabs = page.getByRole("tablist", { name: "页面" })
    await expect(tabs.getByRole("tab", { name: "信息" })).toBeVisible()
    await expect(tabs.getByRole("tab", { name: "日志" })).toBeVisible()
    await expect(page).toHaveScreenshot("project-detail.png")
    await page.getByRole("button", { name: "返回画廊" }).click()
    await expect(page.getByText("演示 API 服务")).toBeVisible()
  })

  test("详情动作行不再有 Finder（收 TitleBar ⋯ 菜单——原生菜单 mock 环境不可驱动，行为归组件测试）", async ({
    app,
  }) => {
    const { page } = app
    await page.getByText("文档站").first().click()
    await expect(
      page
        .locator('[data-parity="detail-actions"]')
        .getByRole("button", { name: "在 Finder 中显示" }),
    ).toHaveCount(0)
    await expect(page.getByTitle("更多")).toBeVisible()
  })

  test("运行态项目：停止/重启/打开齐全，打开可点", async ({ app }) => {
    const { page } = app
    await page.getByText("演示 API 服务").first().click()
    const actions = page.locator('[data-parity="detail-actions"]')
    const stop = actions.getByRole("button", { name: "停止", exact: true })
    const restart = actions.getByRole("button", { name: "重启", exact: true })
    const open = actions.getByRole("button", { name: "打开", exact: true })
    await expect(stop).toBeVisible()
    await expect(restart).toBeVisible()
    await expect(open).toBeVisible()
    await expect(open).toBeEnabled()
    // 点击停止走 stop_service
    await stop.click()
    const calls = await app.invoked()
    expect(calls.some((c) => c.cmd === "stop_service")).toBe(true)
  })

  test("menu-action 切列表视图", async ({ app }) => {
    const { page } = app
    await app.emit("menu-action", "view-list")
    await expect(page.getByText("文档站").first()).toBeVisible()
    await expect(page).toHaveScreenshot("gallery-list.png")
  })

  test("卡片右键弹原生菜单，点击条目回调打通（tauri#16229 回归钉）", async ({ app }) => {
    const { page } = app
    // 右键卡片：@contextmenu → popupNativeMenu。真实 @tauri-apps/api menu 代码
    // 跑在 mock 之上：mock 按 2.12 wire 合同建资源（条目实例通道常驻、内联配置
    // 通道被移除——后者是 2.12.1 的回归语义，把本用例钉在正确实现上）
    await page.getByText("演示 API 服务").first().click({ button: "right" })
    await expect
      .poll(async () => (await app.menu())?.items.map((i) => i.id))
      .toEqual(["stop", "restart", "open", "logs", "terminal", "edit", "copy", "delete"])
    // 点击「编辑」：动作通道投递条目 id → handleCtxSelect → 编辑对话框
    await app.clickMenuItem("edit")
    await expect(page.getByText("编辑项目")).toBeVisible()
  })

  test("TitleBar「更多」菜单点击「设置」回调打通", async ({ app }) => {
    const { page } = app
    await page.getByTitle("更多", { exact: true }).click()
    await expect
      .poll(async () => (await app.menu())?.items.map((i) => i.id))
      .toEqual(["view", "settings", "startAll"])
    await app.clickMenuItem("settings")
    const calls = await app.invoked()
    expect(calls.some((c) => c.cmd === "open_settings")).toBe(true)
  })
})

test.describe("域切换快捷键（⌘P / ⌘T）", () => {
  test("Meta+p/Meta+t 切换分段控制的 aria-pressed；带 ⌥/⇧ 修饰不触发", async ({ app }) => {
    const { page } = app
    const projects = page.getByRole("button", { name: "项目", exact: true })
    const tools = page.getByRole("button", { name: "工具", exact: true })
    await expect(projects).toHaveAttribute("aria-pressed", "true")

    // ⌘T → 工具域；⌘P → 回项目域（与点击分段控制同一 onSwitchDomain 语义）
    await page.keyboard.press("Meta+t")
    await expect(tools).toHaveAttribute("aria-pressed", "true")
    await expect(page.getByText("全部工具")).toBeVisible()
    await page.keyboard.press("Meta+p")
    await expect(projects).toHaveAttribute("aria-pressed", "true")
    await expect(page.getByText("演示 API 服务")).toBeVisible()

    // 修饰键变体不触发（限定 !alt && !shift；分段控制不被动）
    await page.keyboard.press("Meta+Shift+t")
    await expect(projects).toHaveAttribute("aria-pressed", "true")
    await page.keyboard.press("Meta+Alt+p")
    await expect(projects).toHaveAttribute("aria-pressed", "true")
  })

  test("详情态按 ⌘T 切域即收详情（onSwitchDomain 既有收详情语义）", async ({ app }) => {
    const { page } = app
    await page.getByText("文档站").first().click()
    await expect(page.getByText("启动命令")).toBeVisible()
    await page.keyboard.press("Meta+t")
    // 项目详情收起 + 工具域激活
    await expect(page.getByRole("button", { name: "工具", exact: true })).toHaveAttribute(
      "aria-pressed",
      "true",
    )
    await expect(page.locator('[data-parity="detail-title"]')).toHaveCount(0)
    await expect(page.getByText("全部工具")).toBeVisible()
    // ⌘P 回项目域落画廊（详情已收，不复活）
    await page.keyboard.press("Meta+p")
    await expect(page.getByText("演示 API 服务")).toBeVisible()
    await expect(page.locator('[data-parity="detail-title"]')).toHaveCount(0)
  })
})

test.describe("CLI 工具域", () => {
  test.beforeEach(async ({ app }) => {
    // 侧栏"工具"分组标题不可点；域切换走导航项"全部工具"
    await app.page.getByRole("button", { name: "工具", exact: true }).click()
    await app.page.getByText("全部工具").click()
    await expect(app.page.getByText("gh", { exact: true })).toBeVisible()
  })

  test("清单卡片渲染（备注上卡片/置顶/来源）", async ({ app }) => {
    const { page } = app
    // 备注是用户写的，卡片副行必须直接可见（2026-09-21 验收要求）
    await expect(page.getByText("主力 Agent CLI")).toBeVisible()
    await expect(page.getByText("同事写的发布工具")).toBeVisible()
    await expect(page).toHaveScreenshot("cli-gallery-card.png")
  })

  test("工具详情与形变锚点（fgrid 长值跨列收尾）", async ({ app }) => {
    const { page } = app
    await page.locator("article", { hasText: "gh" }).click()
    await expect(page.getByText("可执行文件")).toBeVisible()
    // 详情根携带形变锚点类（View Transitions 与项目域同配方）
    await expect(page.locator(".vt-cli-card")).toHaveCount(1)
    // 信息块 fgrid（v6）：可执行文件长路径 .wide 跨两列收尾
    const grid = page.locator('[data-parity="detail-fgrid"]')
    await expect(grid).toBeVisible()
    await expect(grid.locator(".fcell.wide", { hasText: "可执行文件" })).toBeVisible()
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
    await page
      .locator("article", { hasText: "gh" })
      .getByRole("button", { name: "检查更新", exact: true })
      .click()
    const calls = await app.invoked()
    const checkCall = calls.find((c) => c.cmd === "cli_check_updates")
    expect(checkCall?.args).toEqual({ key: "brew:gh:gh" })
  })

  test("卡片更新钮：有新版本的工具先出更新钮，点击携带身份键", async ({ app }) => {
    const { page } = app
    // fixtures 里 gh 是 update_available（2.97.0 → 2.98.0）：更新钮在前
    // （最高频动作）。精确匹配名称文本——hasText 会把归因行「由 Claude Code
    // 安装」等其它卡片也命中
    const ghCard = page.locator("article").filter({ has: page.getByText("gh", { exact: true }) })
    await expect(ghCard.getByRole("button", { name: "更新", exact: true })).toBeVisible()
    await ghCard.getByRole("button", { name: "更新", exact: true }).click()
    const calls = await app.invoked()
    const updateCall = calls.find((c) => c.cmd === "cli_run_action")
    expect(updateCall?.args).toMatchObject({ key: "brew:gh:gh", action: "update" })
  })

  test("单工具检查 spinner 随事件回流清除（不靠 15s 兜底）", async ({ app }) => {
    const { page } = app
    await page
      .locator("article")
      .filter({ has: page.getByText("gh", { exact: true }) })
      .click()
    // v6 动作归位：检查按钮在页头动作行（图标+文字双编码）
    await page
      .locator('[data-parity="detail-actions"]')
      .getByRole("button", { name: "检查更新", exact: true })
      .click()
    // 点击即动作行按钮内转圈
    const spin = page.locator('.vt-cli-card [data-parity="detail-actions"] .animate-spin')
    await expect(spin).toHaveCount(1)
    // mock 的 cli_check_updates 会广播 cli-event → 前端重拉快照 → spinner 清
    await expect(spin).toHaveCount(0, { timeout: 3000 })
  })

  test("自定义命令（独立工具）：配置后动作行出检查/更新按钮，执行携带 kind", async ({ app }) => {
    const { page } = app
    // dws：standalone + check_cmd/update_cmd
    await page
      .locator("article")
      .filter({ has: page.getByText("dws", { exact: true }) })
      .click()
    // 无更新源 → 无状态徽章；有自定义命令 → ⟳ 与 ⬇ 都在（动作行）
    await expect(page.getByText("未检查", { exact: true })).toHaveCount(0)
    const actions = page.locator('[data-parity="detail-actions"]')
    await expect(actions.getByRole("button", { name: "检查更新", exact: true })).toBeVisible()
    await expect(actions.getByRole("button", { name: "更新", exact: true })).toBeVisible()
    await actions.getByRole("button", { name: "检查更新", exact: true }).click()
    const calls = await app.invoked()
    const call = calls.find((c) => c.cmd === "cli_run_user_command")
    expect(call?.args).toEqual({ key: "bin:dws:/Users/demo/.local/bin", kind: "check" })
    // 右栏指令卡显示自定义命令
    await expect(page.locator("aside").getByText("dws self update")).toBeVisible()
  })

  test("更新来源校验闭环：绑定仓库即触发单工具检查，未查到版本给诚实副文案", async ({ app }) => {
    const { page } = app
    const dwsKey = "bin:dws:/Users/demo/.local/bin"
    await page
      .locator("article")
      .filter({ has: page.getByText("dws", { exact: true }) })
      .click()
    // 绑定前：无状态可陈述（无更新源），副文案不在场
    await expect(page.getByText("版本来源仓库")).toBeVisible()
    await expect(page.getByText("未检查更新", { exact: true })).toHaveCount(0)
    await expect(page.getByText(/绑定后未查到版本/)).toHaveCount(0)
    // 绑定（仓库格即点即编）
    await page.getByRole("button", { name: /添加仓库地址/ }).click()
    const input = page.getByPlaceholder("添加仓库地址（如 github.com/owner/repo）")
    await input.fill("github.com/any/tman")
    await input.blur()
    // 落地写人工层 + 绑定即验证：自动一次单工具检查（GUI 命令层 force=true
    // 不受 TTL——语义在壳层，mock 只见 key）
    const calls = await app.invoked()
    const setUser = calls.find((c) => c.cmd === "cli_set_user")
    expect(setUser?.args).toMatchObject({ key: dwsKey, patch: { repo_url: "github.com/any/tman" } })
    expect(calls.find((c) => c.cmd === "cli_check_updates")?.args).toEqual({ key: dwsKey })
    // 事件回流后：状态亮「未检查」+ 仓库格副文案诚实解释（mock 检查不写
    // latest = git 源查不到的形态——失败缺席保旧，不假装验证过）
    await expect(page.getByText("未检查更新", { exact: true })).toBeVisible()
    await expect(page.getByText(/绑定后未查到版本/)).toBeVisible()
  })

  test("更新动作（二期）：有新版本时动作行出更新按钮，点击只作用于该工具", async ({ app }) => {
    const { page } = app
    // gh：brew + update_available → 动作行首键「更新」
    await page
      .locator("article")
      .filter({ has: page.getByText("gh", { exact: true }) })
      .click()
    const updateBtn = page
      .locator('[data-parity="detail-actions"]')
      .getByRole("button", { name: "更新", exact: true })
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
    await expect(
      page
        .locator('[data-parity="detail-actions"]')
        .getByRole("button", { name: "更新", exact: true }),
    ).toBeHidden()
    // npx 缓存形态（chrome-devtools-mcp）：有新版 → 更新按钮在场且可点
    //（npx 来源此前无更新命令，检测出新版也没按钮——2026-10-11 补齐）
    await page.getByRole("button", { name: "返回画廊" }).click()
    await page
      .locator("article")
      .filter({ has: page.getByText("chrome-devtools-mcp", { exact: true }) })
      .click()
    const npxBtn = page
      .locator('[data-parity="detail-actions"]')
      .getByRole("button", { name: "更新", exact: true })
    await expect(npxBtn).toBeVisible()
    await npxBtn.click()
    const npxAction = (await app.invoked())
      .filter((c) => c.cmd === "cli_run_action")
      .find(
        (c) => (c.args as { key?: string }).key === "npx:chrome-devtools-mcp:chrome-devtools-mcp",
      )
    expect(npxAction?.args).toEqual({
      key: "npx:chrome-devtools-mcp:chrome-devtools-mcp",
      action: "update",
    })
  })

  test("路径行开放框选，一键复制退役（2026-10-12 裁定：复制=框选 + ⌘C）", async ({ app }) => {
    const { page } = app
    // 精确匹配工具名：子串会撞上 gh 卡的"Claude Code 装的"归因
    await page
      .locator("article")
      .filter({ has: page.getByText("claude", { exact: true }) })
      .click()
    // 详情根开放框选：可执行文件路径可被鼠标选中
    const selectable = await page.locator(".vt-cli-card").evaluate((el) => {
      const path = Array.from(el.querySelectorAll(".fval")).find((n) =>
        n.textContent?.includes("/opt/homebrew/bin/claude"),
      )
      return path ? getComputedStyle(path).userSelect : null
    })
    expect(selectable).toBe("text")
    // 一键复制痕迹清零：无 copy-item、无尾部复制图标
    await expect(page.locator(".copy-item")).toHaveCount(0)
    // 信息表：包名值区（registry 链接随值走）+ 包含命令行（bins 并回左表）；
    // 右栏只剩动作与制品（指令/子命令/输出）——2026-09-27 高度平衡重构
    await expect(page.getByText("@scope/claude-code", { exact: true })).toBeVisible()
    await expect(page.getByText("包含命令")).toBeVisible()
    await expect(page.getByText("claude-agent", { exact: true })).toBeVisible()
  })

  test("Update all 条（0.9.1 ②）：只在可更新视图出场 → 风险确认 → 串行更新 → 结果行聚合（成功零 toast）", async ({
    app,
  }) => {
    const { page } = app
    // 作用域（2026-10-13 二次裁定）：all 视图不出条——fixtures 里 gh 与
    // chrome-devtools-mcp 两只 update_available 也不出
    await expect(page.locator('[data-parity="update-bar"]')).toHaveCount(0)
    // 切「可更新」视图：待命条出现（批量 = 视图内全部可更新）
    await page.locator('[data-nav-key="tool:updatable"]').click()
    await expect(page.getByText("2 个工具有更新：gh, chrome-devtools-mcp")).toBeVisible()
    // 原生风险确认（2026-10-13 裁定：ask() 通道，mock 恒确认；文案断言在
    // vitest 层）——e2e 断言 ask 参数与精简正文，确认后直接进串行更新
    await page.getByRole("button", { name: "全部更新", exact: true }).click()
    const askCall = (await app.invoked()).find((c) => c.cmd === "plugin:dialog|message")
    expect(askCall).toBeDefined()
    const askArgs = askCall?.args as { title: string; message: string }
    expect(askArgs?.title).toBe("全部更新 2 个工具？")
    expect(askArgs?.message).toContain("更新会替换工具本体")
    // 结果行出现 = 批内两个动作都已落地（串行推进完结），此刻 invoke 记录已齐。
    // 可更新集被批清空后视图虽空，结果行仍常驻（成功零 toast，条是唯一反馈通道）
    await expect(page.getByText(/已更新 2 个/)).toBeVisible()
    const calls = await app.invoked()
    expect(
      calls.filter((c) => c.cmd === "cli_run_action").map((c) => (c.args as { key: string }).key),
    ).toEqual(["brew:gh:gh", "npx:chrome-devtools-mcp:chrome-devtools-mcp"])
    await expect(page.getByText("gh 2.97.0 → 2.98.0")).toBeVisible()
    await expect(page.getByText("chrome-devtools-mcp 0.4.0 → 0.6.1")).toBeVisible()
    // 清空后的可更新视图不出空态顶掉结果行：卡片清零但结果行仍常驻
    await expect(page.locator("article")).toHaveCount(0)
  })

  test("缺失态（0.9.1 ④）：warn 徽标 + 动作隐藏 + 详情照展 + 计数照常计入", async ({ app }) => {
    const { page } = app
    const geminiCard = page
      .locator("article")
      .filter({ has: page.getByText("gemini", { exact: true }) })
    await expect(geminiCard.getByText("CLI 未找到")).toBeVisible()
    await expect(
      geminiCard.getByText("设置与登录态还在，命令行程序不在了；重装后自动恢复"),
    ).toBeVisible()
    // 无本体可动：更新/检查按钮整组隐藏（卡片上不剩任何按钮）
    await expect(geminiCard.getByRole("button")).toHaveCount(0)
    // 详情照常可开：配置事实（login/MCP）照探、动作行隐藏、缺失说明在场
    await geminiCard.click()
    await expect(page.getByText("登录态", { exact: true })).toBeVisible()
    await expect(page.getByText("已登录")).toBeVisible()
    await expect(page.getByText("MCP 挂载")).toBeVisible()
    await expect(page.getByText("CLI 未找到")).toBeVisible()
    await expect(page.getByText("设置与登录态还在，命令行程序不在了；重装后自动恢复")).toBeVisible()
    const actions = page.locator('[data-parity="detail-actions"]')
    await expect(actions.getByRole("button", { name: "更新", exact: true })).toHaveCount(0)
    await expect(actions.getByRole("button", { name: "检查更新" })).toHaveCount(0)
    // 计数照常计入：侧栏全部工具 8 / Agents 4（gemini 是名录 Agent）、状态栏 8 个工具
    await page.getByRole("button", { name: "返回画廊" }).click()
    await expect(page.locator('[data-nav-key="tool:all"] .nav-count')).toHaveText("8")
    await expect(page.locator('[data-nav-key="tool:agents"] .nav-count')).toHaveText("4")
    await expect(page.getByText("8 个工具 · 2 个可更新")).toBeVisible()
  })
})

test.describe("工具域的 Agents 筛选项", () => {
  test.beforeEach(async ({ app }) => {
    await app.page.getByRole("button", { name: "工具", exact: true }).click()
    await app.page.getByText("全部工具").click()
    await expect(app.page.getByText("gh", { exact: true })).toBeVisible()
  })

  test("侧栏 Agents 筛选项：计数与筛选（形式同「可更新」，取代 AI 安装位）", async ({ app }) => {
    const { page } = app
    // 计数 = 识别出的 Agent 数（fixtures：claude/codex/askdev/gemini 四个 known，
    // gemini 为 0.9.1 ④ 缺失态示例——缺失照常计入计数）
    await expect(page.locator('[data-nav-key="tool:agents"] .nav-count')).toHaveText("4")
    await page.locator('[data-nav-key="tool:agents"]').click()
    await expect(page.locator('[data-nav-key="tool:agents"]')).toHaveAttribute(
      "aria-current",
      "true",
    )
    // 筛选后列表只剩识别出的 Agent；非 Agent（gh/rg/dws）不在场
    for (const name of ["claude", "codex", "askdev"]) {
      await expect(
        page.locator("article").filter({ has: page.getByText(name, { exact: true }) }),
      ).toBeVisible()
    }
    for (const name of ["gh", "rg", "dws"]) {
      await expect(
        page.locator("article").filter({ has: page.getByText(name, { exact: true }) }),
      ).toHaveCount(0)
    }
    // 再点取消回全部工具（筛选项通用交互）
    await page.locator('[data-nav-key="tool:agents"]').click()
    await expect(
      page.locator("article").filter({ has: page.getByText("gh", { exact: true }) }),
    ).toBeVisible()
  })

  test("Agents 筛选后点卡片打开 Agent 详情：反向索引在场，全程同域", async ({ app }) => {
    const { page } = app
    await page.locator('[data-nav-key="tool:agents"]').click()
    await page
      .locator("article")
      .filter({ has: page.getByText("codex", { exact: true }) })
      .click()
    await expect(page.getByText("由此 Agent 安装的工具")).toBeVisible()
    // dws 归因 Codex（上报名互含匹配）→ 反向索引行在场
    await expect(page.locator('button[title="dws"]')).toBeVisible()
    await expect(page).toHaveScreenshot("tools-agent-detail.png")
    // 同域：工具段始终激活（跨域跳转已不存在）
    await expect(page.getByRole("button", { name: "工具", exact: true })).toHaveAttribute(
      "aria-pressed",
      "true",
    )
    // 反向索引行点击 → 该工具详情（同 pane 形变落位，无域切换）
    await page.locator('button[title="dws"]').click()
    await expect(page.getByText("可执行文件")).toBeVisible()
    await expect(page.locator('[data-parity="detail-title"]')).toHaveText("dws")
    // dws 不是识别出的 Agent → 反向索引块随之消失（随选中条目条件渲染）
    await expect(page.getByText("由此 Agent 安装的工具")).toHaveCount(0)
    await expect(page.getByRole("button", { name: "工具", exact: true })).toHaveAttribute(
      "aria-pressed",
      "true",
    )
    // 返回清单落在工具域
    await page.getByRole("button", { name: "返回画廊" }).click()
    await expect(page.getByText("全部工具")).toBeVisible()
  })

  // 2026-09-30 真机事故回归：侧栏高亮唯一性。此前"区域聚焦升实心 accent"
  // 的游标样式 + toggle-off 后游标滞留旧条目，失焦/重聚焦后出现双高亮
  // （选中项 accent 字 + 旧条目实心蓝底白字）
  test("侧栏任意时刻最多一条高亮：选中/再点取消/失焦重聚焦均不双高亮", async ({ app }) => {
    const { page, emit } = app
    const highlighted = page.locator(".nav-item.is-active, .nav-item.is-cursor")
    // 单击选中 Agents → 失焦 → 重聚焦：高亮只有 Agents 一条
    await page.locator('[data-nav-key="tool:agents"]').click()
    await emit("tauri://blur", null)
    await emit("tauri://focus", null)
    await expect(highlighted).toHaveCount(1)
    await expect(highlighted).toHaveAttribute("data-nav-key", "tool:agents")
    // 再点取消（toggle-off 回全部工具）→ 失焦 → 重聚焦：恢复性聚焦打回
    // Agents 按钮，游标必须回落选中项——高亮仍只有「全部工具」一条
    await page.locator('[data-nav-key="tool:agents"]').click()
    await emit("tauri://blur", null)
    await emit("tauri://focus", null)
    await expect(highlighted).toHaveCount(1)
    await expect(highlighted).toHaveAttribute("data-nav-key", "tool:all")
  })

  test("归因链接同域跳转：卡片「Claude Code 装的」→ claude 详情", async ({ app }) => {
    const { page } = app
    // gh 卡的归因行（attribution 命中识别名录 → 可点链接；.stop 不进 gh 详情）
    const ghCard = page.locator("article").filter({ has: page.getByText("gh", { exact: true }) })
    await ghCard.getByText("Claude Code 装的").click()
    await expect(page.getByText("可执行文件")).toBeVisible()
    // 打开的是 claude 的详情，不是 gh 的
    await expect(page.locator('[data-parity="detail-title"]')).toHaveText("claude")
    // 同域：工具段仍激活
    await expect(page.getByRole("button", { name: "工具", exact: true })).toHaveAttribute(
      "aria-pressed",
      "true",
    )
  })
})

test.describe("Tools×Projects 依赖索引（跨域双向跳转）", () => {
  test.beforeEach(async ({ app }) => {
    await app.page.getByRole("button", { name: "工具", exact: true }).click()
    await app.page.getByText("全部工具").click()
    await expect(app.page.getByText("gh", { exact: true })).toBeVisible()
  })

  test("工具详情「被项目使用」→ 项目详情 →「本地工具」→ 工具详情，全程 App 编排瞬时落位", async ({
    app,
  }) => {
    const { page } = app
    // gh 详情：被项目使用区块（fixtures：demo-api 的依赖命中 gh）
    await page
      .locator("article")
      .filter({ has: page.getByText("gh", { exact: true }) })
      .click()
    await expect(page.getByText("被项目使用")).toBeVisible()
    // 点击项目行 → 跨域切项目域并直达项目详情（无新形变命名，瞬时）
    await page.locator("button").filter({ hasText: "演示 API 服务" }).click()
    await expect(page.locator('[data-parity="detail-title"]')).toHaveText("演示 API 服务")
    // 项目段激活（域已切换）
    await expect(page.getByRole("button", { name: "项目", exact: true })).toHaveAttribute(
      "aria-pressed",
      "true",
    )
    // 同一索引的项目侧：本地工具区块（名 mono + 来源文字），点击回工具域直达详情
    await expect(page.getByText("本地工具")).toBeVisible()
    await page.locator('button[title="打开工具 gh 的详情"]').click()
    await expect(page.locator('[data-parity="detail-title"]')).toHaveText("gh")
    await expect(page.getByRole("button", { name: "工具", exact: true })).toHaveAttribute(
      "aria-pressed",
      "true",
    )
    // 返回落在工具域清单
    await page.getByRole("button", { name: "返回画廊" }).click()
    await expect(page.getByText("全部工具")).toBeVisible()
  })

  test("版本历史时间线（v6 .tl 形态）：标记判定——最新（首位≠当前）/当前安装", async ({ app }) => {
    const { page } = app
    await page
      .locator("article")
      .filter({ has: page.getByText("gh", { exact: true }) })
      .click()
    await expect(page.getByText("版本历史")).toBeVisible()
    // 版本号与相对时间（2.98.0 在页头版本区也出现，用时间线独有的版本断言）
    await expect(page.locator(".vt-cli-card").getByText("2.96.0")).toBeVisible()
    await expect(page.locator(".vt-cli-card").getByText("16 天前")).toBeVisible()
    // 标记各一枚：最新（首位 2.98.0 ≠ 当前 2.97.0）+ 当前安装（2.97.0 行）
    await expect(page.getByText("最新", { exact: true })).toBeVisible()
    await expect(page.getByText("当前安装", { exact: true })).toBeVisible()
    // 新增详情形态进基准（UI-RULES §7.4）：滚到「被项目使用」起位，两区块 +
    // 时间线 .tl 形态（色点/连线/标记）进帧——既有 cli-detail 视口盖不到这里
    await page.getByText("被项目使用").scrollIntoViewIfNeeded()
    await expect(page).toHaveScreenshot("cli-detail-dep-index.png")
    // 无版本历史的工具（rg：cargo 源未配 history）不渲染区块——诚实降级
    await page.getByRole("button", { name: "返回画廊" }).click()
    await page
      .locator("article")
      .filter({ has: page.getByText("rg", { exact: true }) })
      .click()
    await expect(page.getByText("版本历史")).toHaveCount(0)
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

  test("Agent 元数据：登录态行与 MCP 挂载区块（noterm 徽标），非 Agent 不渲染", async ({ app }) => {
    const { page } = app
    // codex（known agent；fixtures：已登录 + 挂载 noterm/exa/playwright）
    await page
      .locator("article")
      .filter({ has: page.getByText("codex", { exact: true }) })
      .click()
    await expect(page.getByText("登录态", { exact: true })).toBeVisible()
    await expect(page.getByText("已登录", { exact: true })).toBeVisible()
    // MCP 挂载区块：server 名 mono 在场，noterm 行右缘「已接入 NoTerm」徽标
    await expect(page.getByText("MCP 挂载")).toBeVisible()
    await expect(page.getByText("noterm", { exact: true })).toBeVisible()
    await expect(page.getByText("已接入 NoTerm")).toBeVisible()
    // claude（fixtures：已登出 + 读了配置但没有挂载）→ 灰点未登录 + 诚实空态
    await page.getByRole("button", { name: "返回画廊" }).click()
    await page
      .locator("article")
      .filter({ has: page.getByText("claude", { exact: true }) })
      .click()
    await expect(page.getByText("未登录", { exact: true })).toBeVisible()
    await expect(page.getByText("未挂载任何 MCP server")).toBeVisible()
    // gh（非 Agent 工具）：登录态行与 MCP 区块都不渲染（列表/侧栏零改动）
    await page.getByRole("button", { name: "返回画廊" }).click()
    await page
      .locator("article")
      .filter({ has: page.getByText("gh", { exact: true }) })
      .click()
    await expect(page.getByText("登录态")).toHaveCount(0)
    await expect(page.getByText("MCP 挂载")).toHaveCount(0)
  })
})

test.describe("设置：独立窗口", () => {
  // 设置已迁独立 OS 窗口（2026-10-05）：主窗口 ⌘,/工具栏入口只调
  // open_settings（单例置前）。e2e 无 OS 窗口可弹——设置页是独立入口
  // settings.html，同 context 新开 page 直达（addInitScript 的 mock 对
  // context 内所有 page 生效），行为与视觉与真窗口一致
  test("pane 导航 + 终端下拉切换默认终端 + 窗口截图基准", async ({ app }) => {
    const settings = await app.page.context().newPage()
    settings.on("pageerror", (err) => console.error(`[settings pageerror] ${err.message}`))
    // 视口 = tauri.conf 的设置窗口默认尺寸（真窗口观感对齐；改 conf 尺寸须同步）
    await settings.setViewportSize({ width: 720, height: 560 })
    await settings.goto("/settings.html")

    // 四 pane（通用/终端/网络/AI 接入）；默认落通用（分组表单语言）
    const nav = settings.locator('[data-parity="settings-sidebar"]')
    await expect(nav.getByRole("button", { name: "终端", exact: true })).toBeVisible()
    await expect(settings.getByText("语言", { exact: true })).toBeVisible()

    // 终端 pane：pop-up 默认值回填 + 切换即持久化（invoked 记录在本页 mock）
    await nav.getByRole("button", { name: "终端", exact: true }).click()
    const select = settings.locator("select")
    await expect(select).toBeVisible()
    // 组下说明文字在场（原型：说明走组下 footer，不走 ⓘ tip）
    await expect(settings.locator(".set-ft").first()).toBeVisible()
    await expect(select).toHaveValue("Terminal")
    await select.selectOption("iTerm")
    await expect
      .poll(() =>
        settings.evaluate(
          () =>
            (
              window as unknown as {
                __notermMock: { invoked: Array<{ cmd: string }> }
              }
            ).__notermMock.invoked.filter((x) => x.cmd === "terminal_set_default").length,
        ),
      )
      .toBe(1)

    // 窗口级截图基准（新页面走 §7 清单：截图锚定视觉）
    await expect(settings).toHaveScreenshot("settings-window.png")
    await settings.close()
  })

  test("主窗口 ⌘, 入径走 open_settings（独立窗口单例命令）", async ({ app }) => {
    await app.emit("menu-action", "open-settings")
    await expect
      .poll(() => app.invoked().then((xs) => xs.filter((x) => x.cmd === "open_settings")))
      .toHaveLength(1)
  })

  // 网络 pane（0.9.2 原生 grouped form 重构）：懒加载契约 + 来源透明化行 +
  // 状态行 + 测试连接就地反馈 + 绕过列表编辑；mock 的 invoked 记录在本页 context
  test("网络 pane：来源透明化 + 状态行 + 测试连接 + 绕过编辑器", async ({ app }) => {
    const settings = await app.page.context().newPage()
    settings.on("pageerror", (err) => console.error(`[settings pageerror] ${err.message}`))
    await settings.setViewportSize({ width: 720, height: 560 })
    await settings.goto("/settings.html")

    const invoked = () =>
      settings.evaluate(
        () =>
          (
            window as unknown as {
              __notermMock: { invoked: Array<{ cmd: string }> }
            }
          ).__notermMock.invoked,
      )

    // 懒加载：默认通用 pane 不拉网络设置
    await settings.getByText("语言", { exact: true }).waitFor()
    expect((await invoked()).filter((x) => x.cmd === "get_network_settings")).toHaveLength(0)

    const nav = settings.locator('[data-parity="settings-sidebar"]')
    await nav.getByRole("button", { name: "网络", exact: true }).click()
    // 激活即拉设置；来源透明化两行渲染（mock：shell 检出 / 系统代理未设置）
    await expect
      .poll(() => invoked().then((xs) => xs.filter((x) => x.cmd === "get_network_settings").length))
      .toBe(1)
    await expect(settings.getByText("终端环境变量", { exact: true })).toBeVisible()
    await expect(settings.getByText("127.0.0.1:20501", { exact: true })).toBeVisible()
    await expect(settings.getByText("未设置", { exact: true })).toBeVisible()
    // 状态行：正在使用 + 来源小字；三态分段在场（默认自动）
    await expect(settings.getByText("正在使用 127.0.0.1:20501")).toBeVisible()
    await expect(settings.getByRole("button", { name: "自动", exact: true })).toBeVisible()

    // 测试连接：结果行就地展开（mock 42ms）
    await settings.getByRole("button", { name: "测试连接" }).click()
    await expect(settings.getByText("已通过 127.0.0.1:20501 连接")).toBeVisible()

    // 绕过列表：锁定三项在场；Enter 添加即保存
    await expect(settings.getByText("localhost")).toBeVisible()
    const bypassInput = settings.getByLabel("添加主机或域名")
    await bypassInput.fill("*.corp.com")
    await bypassInput.press("Enter")
    await expect
      .poll(() => invoked().then((xs) => xs.filter((x) => x.cmd === "set_network_settings").length))
      .toBe(1)

    // 服务开关在场（默认关）；切换即保存
    await settings.getByRole("switch").click()
    await expect
      .poll(() => invoked().then((xs) => xs.filter((x) => x.cmd === "set_network_settings").length))
      .toBe(2)

    // 网络态截图基准（§7 清单：新分区截图锚定视觉）——切回自动态拍摄
    await settings.getByRole("button", { name: "自动", exact: true }).click()
    await expect(settings).toHaveScreenshot("settings-network.png")
    await settings.close()
  })
})
