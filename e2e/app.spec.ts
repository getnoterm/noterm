import { expect } from "@playwright/test"
import { test } from "./fixtures"

/**
 * Golden-path E2E (headless): project gallery/detail + tool
 * inventory/detail/attribution/note/check/copy. Doubles as the visual
 * regression baseline — "styling drift" goes red here instead of waiting
 * for a human eye. Visual assertions (screenshots) rebuild baselines
 * with --update-snapshots; behavioral assertions are screenshot-free.
 */

test.describe("Projects domain", () => {
  test("Gallery cards render (note/status/stack)", async ({ app }) => {
    const { page } = app
    await expect(page.getByText("演示 API 服务")).toBeVisible()
    await expect(page.getByText("验收用演示项目")).toBeVisible()
    await expect(page.getByText("端口 9100 被占用")).toBeVisible()
    await expect(page).toHaveScreenshot("gallery-card.png")
  })

  test("Open detail then go back (header action row renders per status)", async ({ app }) => {
    const { page } = app
    await page.getByText("文档站").first().click()
    await expect(page.getByText("启动命令")).toBeVisible()
    // The action row keeps only object-level actions (v6 relocation): a
    // stopped project's primary button is "Start"; no "Restart"/"Open"
    // (no access URL configured); "Edit config" is a permanent resident
    // of the row; Finder lives in the TitleBar ⋯ menu, and the Info/Logs
    // tabs moved to the TitleBar too (same detailTab prop source)
    const actions = page.locator('[data-parity="detail-actions"]')
    await expect(actions.getByRole("button", { name: "启动", exact: true })).toBeVisible()
    await expect(actions.getByRole("button", { name: "编辑配置", exact: true })).toBeVisible()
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

  test("Detail action row has no Finder anymore (moved to the TitleBar ⋯ menu — not drivable in the native-menu mock, behavior covered by component tests)", async ({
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

  test("Running project: stop/restart/open all present, open clickable", async ({ app }) => {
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
    // Clicking stop goes through stop_service
    await stop.click()
    const calls = await app.invoked()
    expect(calls.some((c) => c.cmd === "stop_service")).toBe(true)
  })

  test("menu-action switches to the list view", async ({ app }) => {
    const { page } = app
    await app.emit("menu-action", "view-list")
    await expect(page.getByText("文档站").first()).toBeVisible()
    await expect(page).toHaveScreenshot("gallery-list.png")
  })

  test("Right-clicking a card pops the native menu and item-click callbacks work (tauri#16229 regression pin)", async ({
    app,
  }) => {
    const { page } = app
    // Right-click the card: @contextmenu → popupNativeMenu. The real
    // @tauri-apps/api menu code runs on top of the mock: the mock builds
    // resources per the 2.12 wire contract (instance-item channels
    // persist, inline-config channels are removed — the latter is
    // 2.12.1's regression semantics, pinning this case to the correct
    // implementation)
    await page.getByText("演示 API 服务").first().click({ button: "right" })
    await expect
      .poll(async () => (await app.menu())?.items.map((i) => i.id))
      .toEqual(["stop", "restart", "open", "logs", "terminal", "reveal", "edit", "copy", "delete"])
    // Click "Edit": the action channel delivers the item id →
    // handleCtxSelect → edit dialog
    await app.clickMenuItem("edit")
    await expect(page.getByText("编辑项目")).toBeVisible()
  })

  test('TitleBar "More" menu "Settings" click callback works', async ({ app }) => {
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

test.describe("Domain-switch shortcuts (⌘P / ⌘T)", () => {
  test("Meta+p/Meta+t toggle the segmented control's aria-pressed; ⌥/⇧ modifiers do not trigger", async ({
    app,
  }) => {
    const { page } = app
    const projects = page.getByRole("button", { name: "项目", exact: true })
    const tools = page.getByRole("button", { name: "工具", exact: true })
    await expect(projects).toHaveAttribute("aria-pressed", "true")

    // ⌘T → tools domain; ⌘P → back to projects (same onSwitchDomain
    // semantics as clicking the segmented control)
    await page.keyboard.press("Meta+t")
    await expect(tools).toHaveAttribute("aria-pressed", "true")
    await expect(page.getByText("全部工具")).toBeVisible()
    await page.keyboard.press("Meta+p")
    await expect(projects).toHaveAttribute("aria-pressed", "true")
    await expect(page.getByText("演示 API 服务")).toBeVisible()

    // Modifier variants do not trigger (requires !alt && !shift; the
    // segmented control stays passive)
    await page.keyboard.press("Meta+Shift+t")
    await expect(projects).toHaveAttribute("aria-pressed", "true")
    await page.keyboard.press("Meta+Alt+p")
    await expect(projects).toHaveAttribute("aria-pressed", "true")
  })

  test("Pressing ⌘T while in detail collapses the detail (existing onSwitchDomain collapse semantics)", async ({
    app,
  }) => {
    const { page } = app
    await page.getByText("文档站").first().click()
    await expect(page.getByText("启动命令")).toBeVisible()
    await page.keyboard.press("Meta+t")
    // Project detail collapses + tools domain activates
    await expect(page.getByRole("button", { name: "工具", exact: true })).toHaveAttribute(
      "aria-pressed",
      "true",
    )
    await expect(page.locator('[data-parity="detail-title"]')).toHaveCount(0)
    await expect(page.getByText("全部工具")).toBeVisible()
    // ⌘P returns to the projects domain gallery (detail already
    // collapsed, stays collapsed)
    await page.keyboard.press("Meta+p")
    await expect(page.getByText("演示 API 服务")).toBeVisible()
    await expect(page.locator('[data-parity="detail-title"]')).toHaveCount(0)
  })
})

test.describe("CLI tools domain", () => {
  test.beforeEach(async ({ app }) => {
    // The sidebar "Tools" group heading is not clickable; domain
    // switching goes through the "All tools" nav item
    await app.page.getByRole("button", { name: "工具", exact: true }).click()
    await app.page.getByText("全部工具").click()
    await expect(app.page.getByText("gh", { exact: true })).toBeVisible()
  })

  test("Inventory cards render (note on card/pinned/source)", async ({ app }) => {
    const { page } = app
    // Notes are user-written and must be directly visible on the card's
    // secondary line
    await expect(page.getByText("主力 Agent CLI")).toBeVisible()
    await expect(page.getByText("同事写的发布工具")).toBeVisible()
    await expect(page).toHaveScreenshot("cli-gallery-card.png")
  })

  test("Tool detail and morph anchor (fgrid long value spans columns at the end)", async ({
    app,
  }) => {
    const { page } = app
    await page.locator("article", { hasText: "gh" }).click()
    await expect(page.getByText("可执行文件")).toBeVisible()
    // The detail root carries the morph anchor class (same View
    // Transitions recipe as the projects domain)
    await expect(page.locator(".vt-cli-card")).toHaveCount(1)
    // Info block fgrid (v6): the executable's long path spans both
    // columns with .wide at the end
    const grid = page.locator('[data-parity="detail-fgrid"]')
    await expect(grid).toBeVisible()
    await expect(grid.locator(".fcell.wide", { hasText: "可执行文件" })).toBeVisible()
    await expect(page).toHaveScreenshot("cli-detail.png")
  })

  test("Attribution row carries information only: the fix entry lives in the ⋯ menu (sheet behavior covered by component tests)", async ({
    app,
  }) => {
    const { page } = app
    await page.locator("article", { hasText: "gh" }).click()
    await expect(page.getByText("安装归因")).toBeVisible()
    // No action buttons inline in the info table (the native ⋯ menu is
    // not drivable in the mock environment)
    await expect(page.getByRole("button", { name: "修正" })).toHaveCount(0)
  })

  test("Note edits in place: blur auto-saves and the display refreshes", async ({ app }) => {
    const { page } = app
    await page.locator("article", { hasText: "gh" }).click()
    await page.getByRole("button", { name: "添加备注" }).click()
    const input = page.getByPlaceholder("如：公司内部发布工具")
    await expect(input).toBeFocused()
    await input.fill("内部发布工具")
    await input.blur()
    // Saving goes through cli_set_user (writes the manual layer); after
    // the event flows back, the detail shows the new note in place
    const calls = await app.invoked()
    const setUserCall = calls.find((c) => c.cmd === "cli_set_user")
    expect(setUserCall?.args).toMatchObject({ key: "brew:gh:gh", patch: { note: "内部发布工具" } })
    await expect(page.getByText("内部发布工具")).toBeVisible()
  })

  test("Card ⟳ checks only that tool", async ({ app }) => {
    const { page } = app
    await page
      .locator("article", { hasText: "gh" })
      .getByRole("button", { name: "检查更新", exact: true })
      .click()
    const calls = await app.invoked()
    const checkCall = calls.find((c) => c.cmd === "cli_check_updates")
    expect(checkCall?.args).toEqual({ key: "brew:gh:gh" })
  })

  test("Card update button: tools with a new version show the update button first; clicking carries the identity key", async ({
    app,
  }) => {
    const { page } = app
    // In the fixtures gh is update_available (2.97.0 → 2.98.0): the
    // update button comes first (the most frequent action). Match the
    // name text exactly — hasText would also hit other cards via
    // attribution lines like "installed by Claude Code"
    const ghCard = page.locator("article").filter({ has: page.getByText("gh", { exact: true }) })
    await expect(ghCard.getByRole("button", { name: "更新", exact: true })).toBeVisible()
    await ghCard.getByRole("button", { name: "更新", exact: true }).click()
    const calls = await app.invoked()
    const updateCall = calls.find((c) => c.cmd === "cli_run_action")
    expect(updateCall?.args).toMatchObject({ key: "brew:gh:gh", action: "update" })
  })

  test("Single-tool check spinner clears on the event flowing back (no 15s fallback)", async ({
    app,
  }) => {
    const { page } = app
    await page
      .locator("article")
      .filter({ has: page.getByText("gh", { exact: true }) })
      .click()
    // v6 action relocation: the check button lives in the header action
    // row (icon + text, double-encoded)
    await page
      .locator('[data-parity="detail-actions"]')
      .getByRole("button", { name: "检查更新", exact: true })
      .click()
    // Clicking immediately spins inside the action-row button
    const spin = page.locator('.vt-cli-card [data-parity="detail-actions"] .animate-spin')
    await expect(spin).toHaveCount(1)
    // The mock's cli_check_updates broadcasts cli-event → frontend
    // refetches the snapshot → spinner clears
    await expect(spin).toHaveCount(0, { timeout: 3000 })
  })

  test("Custom commands (standalone tools): configured check/update buttons appear in the action row; execution carries kind", async ({
    app,
  }) => {
    const { page } = app
    // dws: standalone + check_cmd/update_cmd
    await page
      .locator("article")
      .filter({ has: page.getByText("dws", { exact: true }) })
      .click()
    // No update source → no status badge; custom commands present → both
    // ⟳ and ⬇ live in the action row
    await expect(page.getByText("未检查", { exact: true })).toHaveCount(0)
    const actions = page.locator('[data-parity="detail-actions"]')
    await expect(actions.getByRole("button", { name: "检查更新", exact: true })).toBeVisible()
    await expect(actions.getByRole("button", { name: "更新", exact: true })).toBeVisible()
    await actions.getByRole("button", { name: "检查更新", exact: true }).click()
    const calls = await app.invoked()
    const call = calls.find((c) => c.cmd === "cli_run_user_command")
    expect(call?.args).toEqual({ key: "bin:dws:/Users/demo/.local/bin", kind: "check" })
    // The right-pane command card shows the custom commands
    await expect(page.locator("aside").getByText("dws self update")).toBeVisible()
  })

  test("Update-source validation loop: binding a repo triggers a single-tool check; no version found yields an honest secondary line", async ({
    app,
  }) => {
    const { page } = app
    const dwsKey = "bin:dws:/Users/demo/.local/bin"
    await page
      .locator("article")
      .filter({ has: page.getByText("dws", { exact: true }) })
      .click()
    // Before binding: no status to state (no update source), the
    // secondary line is absent
    await expect(page.getByText("版本来源仓库")).toBeVisible()
    await expect(page.getByText("未检查更新", { exact: true })).toHaveCount(0)
    await expect(page.getByText(/绑定后未查到版本/)).toHaveCount(0)
    // Bind (the repo cell edits in place)
    await page.getByRole("button", { name: /添加仓库地址/ }).click()
    const input = page.getByPlaceholder("添加仓库地址（如 github.com/owner/repo）")
    await input.fill("github.com/any/tman")
    await input.blur()
    // Landing writes the manual layer + validate-on-bind: one automatic
    // single-tool check (the GUI command layer's force=true bypasses the
    // TTL — the semantics live in the shell; the mock only sees key)
    const calls = await app.invoked()
    const setUser = calls.find((c) => c.cmd === "cli_set_user")
    expect(setUser?.args).toMatchObject({ key: dwsKey, patch: { repo_url: "github.com/any/tman" } })
    expect(calls.find((c) => c.cmd === "cli_check_updates")?.args).toEqual({ key: dwsKey })
    // After the event flows back: the status shows "not checked" + the
    // repo cell's secondary line explains honestly (the mock's check
    // writes no latest = the shape of a git source finding nothing —
    // failures are absent and keep the old value, never pretending the
    // check succeeded)
    await expect(page.getByText("未检查更新", { exact: true })).toBeVisible()
    await expect(page.getByText(/绑定后未查到版本/)).toBeVisible()
  })

  test("Update action: tools with a new version get an update button in the action row; clicking affects only that tool", async ({
    app,
  }) => {
    const { page } = app
    // gh: brew + update_available → the action row's primary key is
    // "Update"
    await page
      .locator("article")
      .filter({ has: page.getByText("gh", { exact: true }) })
      .click()
    const updateBtn = page
      .locator('[data-parity="detail-actions"]')
      .getByRole("button", { name: "更新", exact: true })
    await expect(updateBtn).toBeVisible()
    // The icon must really render — an unimported component silently
    // renders as nothing (an AGENTS.md known pitfall; ArrowDownToLine
    // was once missing its import while both checks stayed green)
    await expect(updateBtn.locator("svg")).toBeVisible()
    await updateBtn.click()
    const calls = await app.invoked()
    const action = calls.find((c) => c.cmd === "cli_run_action")
    expect(action?.args).toEqual({ key: "brew:gh:gh", action: "update" })
    // claude: up to date → the update button stays hidden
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
    // npx cache shape (chrome-devtools-mcp): newer version → the update
    // button is present and clickable (npx sources previously had no
    // update command — a detected new version had no button)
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

  test("Path row allows text selection; one-click copy retired (copy = select + ⌘C)", async ({
    app,
  }) => {
    const { page } = app
    // Match the tool name exactly: a substring would collide with gh's
    // "installed by Claude Code" attribution
    await page
      .locator("article")
      .filter({ has: page.getByText("claude", { exact: true }) })
      .click()
    // The detail root allows selection: the executable path can be
    // selected with the mouse
    const selectable = await page.locator(".vt-cli-card").evaluate((el) => {
      const path = Array.from(el.querySelectorAll(".fval")).find((n) =>
        n.textContent?.includes("/opt/homebrew/bin/claude"),
      )
      return path ? getComputedStyle(path).userSelect : null
    })
    expect(selectable).toBe("text")
    // One-click copy fully removed: no copy-item, no trailing copy icon
    await expect(page.locator(".copy-item")).toHaveCount(0)
    // Info table: the package-name value slot (the registry link follows
    // the value) + the bundled-commands row (bins folded back into the
    // left table); the right pane keeps only actions and artifacts
    // (commands/subcommands/output) — the height-balance rework
    await expect(page.getByText("@scope/claude-code", { exact: true })).toBeVisible()
    await expect(page.getByText("包含命令")).toBeVisible()
    await expect(page.getByText("claude-agent", { exact: true })).toBeVisible()
  })

  test("Update-all bar: appears only in the updatable view → risk confirmation → serial updates → result-row aggregation (zero toasts on success)", async ({
    app,
  }) => {
    const { page } = app
    // Scope: the bar never shows in the all view — gh and
    // chrome-devtools-mcp, both update_available in the fixtures, do not
    // trigger it either
    await expect(page.locator('[data-parity="update-bar"]')).toHaveCount(0)
    // Switch to the "updatable" view: the standby bar appears (the
    // batch = every updatable tool in the view)
    await page.locator('[data-nav-key="tool:updatable"]').click()
    await expect(page.getByText("2 个工具有更新：gh, chrome-devtools-mcp")).toBeVisible()
    // Native risk confirmation (the ask() channel; the mock always
    // confirms; copy assertions live in the vitest layer) — e2e asserts
    // the ask arguments and the condensed body, then proceeds straight
    // into serial updates after confirming
    await page.getByRole("button", { name: "全部更新", exact: true }).click()
    const askCall = (await app.invoked()).find((c) => c.cmd === "plugin:dialog|message")
    expect(askCall).toBeDefined()
    const askArgs = askCall?.args as { title: string; message: string }
    expect(askArgs?.title).toBe("全部更新 2 个工具？")
    expect(askArgs?.message).toContain("更新会替换工具本体")
    // The result row appearing = both actions in the batch have landed
    // (serial progression finished); the invoke log is complete by then.
    // Once the batch empties the updatable set, the view goes blank but
    // the result row persists (zero toasts on success — the bar is the
    // only feedback channel)
    await expect(page.getByText(/已更新 2 个/)).toBeVisible()
    const calls = await app.invoked()
    expect(
      calls.filter((c) => c.cmd === "cli_run_action").map((c) => (c.args as { key: string }).key),
    ).toEqual(["brew:gh:gh", "npx:chrome-devtools-mcp:chrome-devtools-mcp"])
    await expect(page.getByText("gh 2.97.0 → 2.98.0")).toBeVisible()
    await expect(page.getByText("chrome-devtools-mcp 0.4.0 → 0.6.1")).toBeVisible()
    // The emptied updatable view does not spawn an empty state that
    // displaces the result row: cards go to zero but the result row
    // persists
    await expect(page.locator("article")).toHaveCount(0)
  })

  test("Missing state: warn badge + hidden actions + detail still opens + still counted", async ({
    app,
  }) => {
    const { page } = app
    const geminiCard = page
      .locator("article")
      .filter({ has: page.getByText("gemini", { exact: true }) })
    await expect(geminiCard.getByText("CLI 未找到")).toBeVisible()
    await expect(
      geminiCard.getByText("设置与登录态还在，命令行程序不在了；重装后自动恢复"),
    ).toBeVisible()
    // No binary to act on: the update/check button group is fully hidden
    // (not a single button left on the card)
    await expect(geminiCard.getByRole("button")).toHaveCount(0)
    // The detail opens as usual: config facts (login/MCP) still probed,
    // the action row hidden, the missing explanation present
    await geminiCard.click()
    await expect(page.getByText("登录态", { exact: true })).toBeVisible()
    await expect(page.getByText("已登录")).toBeVisible()
    await expect(page.getByText("MCP 挂载")).toBeVisible()
    await expect(page.getByText("CLI 未找到")).toBeVisible()
    await expect(page.getByText("设置与登录态还在，命令行程序不在了；重装后自动恢复")).toBeVisible()
    const actions = page.locator('[data-parity="detail-actions"]')
    await expect(actions.getByRole("button", { name: "更新", exact: true })).toHaveCount(0)
    await expect(actions.getByRole("button", { name: "检查更新" })).toHaveCount(0)
    // Still counted: sidebar All tools 8 / Agents 4 (gemini is a
    // rostered Agent), status bar "8 tools"
    await page.getByRole("button", { name: "返回画廊" }).click()
    await expect(page.locator('[data-nav-key="tool:all"] .nav-count')).toHaveText("8")
    await expect(page.locator('[data-nav-key="tool:agents"] .nav-count')).toHaveText("4")
    await expect(page.getByText("8 个工具 · 2 个可更新")).toBeVisible()
  })
})

test.describe("Agents filter in the tools domain", () => {
  test.beforeEach(async ({ app }) => {
    await app.page.getByRole("button", { name: "工具", exact: true }).click()
    await app.page.getByText("全部工具").click()
    await expect(app.page.getByText("gh", { exact: true })).toBeVisible()
  })

  test('Sidebar Agents filter: count and filtering (same shape as "Updatable", replacing the AI-installed slot)', async ({
    app,
  }) => {
    const { page } = app
    // Count = the number of recognized Agents (fixtures: four known —
    // claude/codex/askdev/gemini; gemini is the missing-state example —
    // missing still counts)
    await expect(page.locator('[data-nav-key="tool:agents"] .nav-count')).toHaveText("4")
    await page.locator('[data-nav-key="tool:agents"]').click()
    await expect(page.locator('[data-nav-key="tool:agents"]')).toHaveAttribute(
      "aria-current",
      "true",
    )
    // After filtering, the list holds only recognized Agents;
    // non-Agents (gh/rg/dws) are absent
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
    // Clicking again deselects and returns to all tools (generic
    // filter-item interaction)
    await page.locator('[data-nav-key="tool:agents"]').click()
    await expect(
      page.locator("article").filter({ has: page.getByText("gh", { exact: true }) }),
    ).toBeVisible()
  })

  test("Opening an Agent detail from the Agents filter: reverse index present, same domain throughout", async ({
    app,
  }) => {
    const { page } = app
    await page.locator('[data-nav-key="tool:agents"]').click()
    await page
      .locator("article")
      .filter({ has: page.getByText("codex", { exact: true }) })
      .click()
    await expect(page.getByText("由此 Agent 安装的工具")).toBeVisible()
    // dws is attributed to Codex (report-name containment match) → the
    // reverse-index row is present
    await expect(page.locator('button[title="dws"]')).toBeVisible()
    await expect(page).toHaveScreenshot("tools-agent-detail.png")
    // Same domain: the tools segment stays active (cross-domain jumps no
    // longer exist)
    await expect(page.getByRole("button", { name: "工具", exact: true })).toHaveAttribute(
      "aria-pressed",
      "true",
    )
    // Clicking a reverse-index row → that tool's detail (morphs within
    // the same pane, no domain switch)
    await page.locator('button[title="dws"]').click()
    await expect(page.getByText("可执行文件")).toBeVisible()
    await expect(page.locator('[data-parity="detail-title"]')).toHaveText("dws")
    // dws is not a recognized Agent → the reverse-index block disappears
    // with it (conditionally rendered with the selected item)
    await expect(page.getByText("由此 Agent 安装的工具")).toHaveCount(0)
    await expect(page.getByRole("button", { name: "工具", exact: true })).toHaveAttribute(
      "aria-pressed",
      "true",
    )
    // Going back lands in the tools domain
    await page.getByRole("button", { name: "返回画廊" }).click()
    await expect(page.getByText("全部工具")).toBeVisible()
  })

  // Real-machine incident regression: sidebar highlight uniqueness. The
  // old "region focus raises a solid accent" cursor style + the cursor
  // lingering on the old item after toggle-off produced double highlights
  // on blur/refocus (the selected item's accent text + the old item's
  // solid blue background with white text)
  test("Sidebar has at most one highlight at any time: select/deselect/blur-refocus never double-highlight", async ({
    app,
  }) => {
    const { page, emit } = app
    const highlighted = page.locator(".nav-item.is-active, .nav-item.is-cursor")
    // Click to select Agents → blur → refocus: only the Agents item is
    // highlighted
    await page.locator('[data-nav-key="tool:agents"]').click()
    await emit("tauri://blur", null)
    await emit("tauri://focus", null)
    await expect(highlighted).toHaveCount(1)
    await expect(highlighted).toHaveAttribute("data-nav-key", "tool:agents")
    // Click again to deselect (toggle-off back to all tools) → blur →
    // refocus: the restorative focus lands back on the Agents button and
    // the cursor must fall back to the selected item — only the "All
    // tools" highlight remains
    await page.locator('[data-nav-key="tool:agents"]').click()
    await emit("tauri://blur", null)
    await emit("tauri://focus", null)
    await expect(highlighted).toHaveCount(1)
    await expect(highlighted).toHaveAttribute("data-nav-key", "tool:all")
  })

  test('Attribution link same-domain jump: card\'s "installed by Claude Code" → claude detail', async ({
    app,
  }) => {
    const { page } = app
    // gh's attribution row (attribution hits the roster → clickable
    // link; .stop keeps it from opening gh's detail)
    const ghCard = page.locator("article").filter({ has: page.getByText("gh", { exact: true }) })
    await ghCard.getByText("Claude Code 装的").click()
    await expect(page.getByText("可执行文件")).toBeVisible()
    // What opens is claude's detail, not gh's
    await expect(page.locator('[data-parity="detail-title"]')).toHaveText("claude")
    // Same domain: the tools segment stays active
    await expect(page.getByRole("button", { name: "工具", exact: true })).toHaveAttribute(
      "aria-pressed",
      "true",
    )
  })
})

test.describe("Tools×Projects dependency index (cross-domain bidirectional jumps)", () => {
  test.beforeEach(async ({ app }) => {
    await app.page.getByRole("button", { name: "工具", exact: true }).click()
    await app.page.getByText("全部工具").click()
    await expect(app.page.getByText("gh", { exact: true })).toBeVisible()
  })

  test('Tool detail "used by projects" → project detail → "local tools" → tool detail, orchestrated by App with instant placement throughout', async ({
    app,
  }) => {
    const { page } = app
    // gh detail: the "used by projects" block (fixtures: demo-api's
    // dependencies hit gh)
    await page
      .locator("article")
      .filter({ has: page.getByText("gh", { exact: true }) })
      .click()
    await expect(page.getByText("被项目使用")).toBeVisible()
    // Click the project row → cross-domain switch into the projects
    // domain straight to the project detail (no new morph name, instant)
    await page.locator("button").filter({ hasText: "演示 API 服务" }).click()
    await expect(page.locator('[data-parity="detail-title"]')).toHaveText("演示 API 服务")
    // The projects segment is active (domain switched)
    await expect(page.getByRole("button", { name: "项目", exact: true })).toHaveAttribute(
      "aria-pressed",
      "true",
    )
    // The project side of the same index: the local-tools block (name in
    // mono + source text); clicking returns to the tools domain straight
    // to the detail
    await expect(page.getByText("本地工具")).toBeVisible()
    await page.locator('button[title="打开工具 gh 的详情"]').click()
    await expect(page.locator('[data-parity="detail-title"]')).toHaveText("gh")
    await expect(page.getByRole("button", { name: "工具", exact: true })).toHaveAttribute(
      "aria-pressed",
      "true",
    )
    // Going back lands in the tools domain list
    await page.getByRole("button", { name: "返回画廊" }).click()
    await expect(page.getByText("全部工具")).toBeVisible()
  })

  test("Version-history timeline (v6 .tl shape): marker rules — latest (first ≠ current) / current install", async ({
    app,
  }) => {
    const { page } = app
    await page
      .locator("article")
      .filter({ has: page.getByText("gh", { exact: true }) })
      .click()
    await expect(page.getByText("版本历史")).toBeVisible()
    // Version numbers and relative times (2.98.0 also appears in the
    // header version slot; assert on a timeline-only version)
    await expect(page.locator(".vt-cli-card").getByText("2.96.0")).toBeVisible()
    await expect(page.locator(".vt-cli-card").getByText("16 天前")).toBeVisible()
    // Exactly one of each marker: latest (first 2.98.0 ≠ current
    // 2.97.0) + current install (the 2.97.0 row)
    await expect(page.getByText("最新", { exact: true })).toBeVisible()
    await expect(page.getByText("当前安装", { exact: true })).toBeVisible()
    // The new detail shape enters the baseline (UI-RULES §7.4): scroll
    // to the "used by projects" block as the origin so both blocks + the
    // .tl timeline shape (dots/connector lines/markers) are in frame —
    // the existing cli-detail viewport does not cover this
    await page.getByText("被项目使用").scrollIntoViewIfNeeded()
    await expect(page).toHaveScreenshot("cli-detail-dep-index.png")
    // Tools without version history (rg: the cargo source carries no
    // history) render no block — honest degradation
    await page.getByRole("button", { name: "返回画廊" }).click()
    await page
      .locator("article")
      .filter({ has: page.getByText("rg", { exact: true }) })
      .click()
    await expect(page.getByText("版本历史")).toHaveCount(0)
  })
})

test.describe("Tool detail enhancements (registry metadata and file facts)", () => {
  test.beforeEach(async ({ app }) => {
    await app.page.getByRole("button", { name: "工具", exact: true }).click()
    await app.page.getByText("全部工具").click()
  })

  test("Description and License rows: rendered when present (registry-fetched data)", async ({
    app,
  }) => {
    const { page } = app
    await page
      .locator("article")
      .filter({ has: page.getByText("gh", { exact: true }) })
      .click()
    // The description line under the header name
    await expect(page.getByText("GitHub 官方命令行工具")).toBeVisible()
    // The info table's License row (rendered only when present)
    await expect(page.getByText("许可证")).toBeVisible()
    await expect(page.getByText("MIT")).toBeVisible()
    // Tools without registry metadata render neither row
    await page.getByRole("button", { name: "返回画廊" }).click()
    await page
      .locator("article")
      .filter({ has: page.getByText("rg", { exact: true }) })
      .click()
    await expect(page.getByText("许可证")).toHaveCount(0)
  })

  test("Standalone tools: file size + code signature (unsigned = warning dot + text)", async ({
    app,
  }) => {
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

  test("Agent metadata: login-state row and MCP mounts block (noterm badge); not rendered for non-Agents", async ({
    app,
  }) => {
    const { page } = app
    // codex (known agent; fixtures: logged in + mounts
    // noterm/exa/playwright)
    await page
      .locator("article")
      .filter({ has: page.getByText("codex", { exact: true }) })
      .click()
    await expect(page.getByText("登录态", { exact: true })).toBeVisible()
    await expect(page.getByText("已登录", { exact: true })).toBeVisible()
    // MCP mounts block: server names in mono present, the noterm row
    // carries the "connected to NoTerm" badge on its right edge
    await expect(page.getByText("MCP 挂载")).toBeVisible()
    await expect(page.getByText("noterm", { exact: true })).toBeVisible()
    await expect(page.getByText("已接入 NoTerm")).toBeVisible()
    // claude (fixtures: logged out + config read but nothing mounted) →
    // gray logged-out dot + honest empty state
    await page.getByRole("button", { name: "返回画廊" }).click()
    await page
      .locator("article")
      .filter({ has: page.getByText("claude", { exact: true }) })
      .click()
    await expect(page.getByText("未登录", { exact: true })).toBeVisible()
    await expect(page.getByText("未挂载任何 MCP server")).toBeVisible()
    // gh (a non-Agent tool): neither the login-state row nor the MCP
    // block renders (list/sidebar untouched)
    await page.getByRole("button", { name: "返回画廊" }).click()
    await page
      .locator("article")
      .filter({ has: page.getByText("gh", { exact: true }) })
      .click()
    await expect(page.getByText("登录态")).toHaveCount(0)
    await expect(page.getByText("MCP 挂载")).toHaveCount(0)
  })
})

test.describe("Settings: standalone window", () => {
  // Settings live in a standalone OS window: the main window's ⌘, /
  // toolbar entry only calls open_settings (singleton, brought to
  // front). e2e has no OS window to pop — the settings page is the
  // standalone entry settings.html, reached directly by opening a new
  // page in the same context (the addInitScript mock applies to every
  // page in the context), with behavior and visuals identical to the
  // real window
  test("Pane navigation + terminal dropdown switches the default terminal + window screenshot baseline", async ({
    app,
  }) => {
    const settings = await app.page.context().newPage()
    settings.on("pageerror", (err) => console.error(`[settings pageerror] ${err.message}`))
    // Viewport = the settings window's default size in tauri.conf
    // (matches the real window; update together when the conf size
    // changes)
    await settings.setViewportSize({ width: 720, height: 560 })
    await settings.goto("/settings.html")

    // Four panes (General/Terminal/Network/AI access); lands on General
    // by default (grouped-form language)
    const nav = settings.locator('[data-parity="settings-sidebar"]')
    await expect(nav.getByRole("button", { name: "终端", exact: true })).toBeVisible()
    await expect(settings.getByText("语言", { exact: true })).toBeVisible()

    // Terminal pane: the pop-up backfills the default + switching
    // persists immediately (the invoked log lives in this page's mock)
    await nav.getByRole("button", { name: "终端", exact: true }).click()
    const select = settings.locator("select")
    await expect(select).toBeVisible()
    // The group's helper text is present (prototype convention: helpers
    // go in the group footer, not ⓘ tips)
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

    // Window-level screenshot baseline (new pages follow the §7
    // checklist: screenshots anchor the visuals)
    await expect(settings).toHaveScreenshot("settings-window.png")
    await settings.close()
  })

  test("The main window's ⌘, path goes through open_settings (standalone-window singleton command)", async ({
    app,
  }) => {
    await app.emit("menu-action", "open-settings")
    await expect
      .poll(() => app.invoked().then((xs) => xs.filter((x) => x.cmd === "open_settings")))
      .toHaveLength(1)
  })

  // Network pane (native grouped-form rebuild): lazy-loading contract +
  // source-transparency rows + status row + in-place test-connection
  // feedback + bypass-list editing; the mock's invoked log lives in this
  // page's context
  test("Network pane: source transparency + status row + test connection + bypass editor", async ({
    app,
  }) => {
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

    // Lazy loading: the default General pane does not fetch network
    // settings
    await settings.getByText("语言", { exact: true }).waitFor()
    expect((await invoked()).filter((x) => x.cmd === "get_network_settings")).toHaveLength(0)

    const nav = settings.locator('[data-parity="settings-sidebar"]')
    await nav.getByRole("button", { name: "网络", exact: true }).click()
    // Activating fetches settings; the two source-transparency rows
    // render (mock: shell detected / system proxy unset)
    await expect
      .poll(() => invoked().then((xs) => xs.filter((x) => x.cmd === "get_network_settings").length))
      .toBe(1)
    await expect(settings.getByText("终端环境变量", { exact: true })).toBeVisible()
    await expect(settings.getByText("127.0.0.1:20501", { exact: true })).toBeVisible()
    await expect(settings.getByText("未设置", { exact: true })).toBeVisible()
    // Status row: "in use" + source small print; the three-state
    // segmented control present (Auto by default)
    await expect(settings.getByText("正在使用 127.0.0.1:20501")).toBeVisible()
    await expect(settings.getByRole("button", { name: "自动", exact: true })).toBeVisible()

    // Test connection: the result row expands in place (mock 42ms)
    await settings.getByRole("button", { name: "测试连接" }).click()
    await expect(settings.getByText("已通过 127.0.0.1:20501 连接")).toBeVisible()

    // Bypass list: the three locked entries present; Enter adds and
    // saves
    await expect(settings.getByText("localhost")).toBeVisible()
    const bypassInput = settings.getByLabel("添加主机或域名")
    await bypassInput.fill("*.corp.com")
    await bypassInput.press("Enter")
    await expect
      .poll(() => invoked().then((xs) => xs.filter((x) => x.cmd === "set_network_settings").length))
      .toBe(1)

    // The service toggle is present (off by default); switching saves
    // immediately
    await settings.getByRole("switch").click()
    await expect
      .poll(() => invoked().then((xs) => xs.filter((x) => x.cmd === "set_network_settings").length))
      .toBe(2)

    // Network-state screenshot baseline (§7 checklist: new sections
    // anchor visuals with screenshots) — shot after switching back to
    // Auto
    await settings.getByRole("button", { name: "自动", exact: true }).click()
    await expect(settings).toHaveScreenshot("settings-network.png")
    await settings.close()
  })
})
