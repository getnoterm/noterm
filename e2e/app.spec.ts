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
    await expect(page.getByText("Demo API Service")).toBeVisible()
    await expect(page.getByText("Demo project for QA")).toBeVisible()
    await expect(page.getByText("Port 9100 is already in use")).toBeVisible()
    await expect(page).toHaveScreenshot("gallery-card.png")
  })

  test("Open detail then go back (header action row renders per status)", async ({ app }) => {
    const { page } = app
    await page.getByText("Docs Site").first().click()
    await expect(page.getByText("Command", { exact: true })).toBeVisible()
    // The action row keeps only object-level actions (v6 relocation): a
    // stopped project's primary button is "Start"; no "Restart"/"Open"
    // (no access URL configured); "Edit config" is a permanent resident
    // of the row; Finder lives in the TitleBar ⋯ menu, and the Info/Logs
    // tabs moved to the TitleBar too (same detailTab prop source)
    const actions = page.locator('[data-parity="detail-actions"]')
    await expect(actions.getByRole("button", { name: "Start", exact: true })).toBeVisible()
    await expect(actions.getByRole("button", { name: "Edit config", exact: true })).toBeVisible()
    await expect(actions.getByRole("button", { name: "Restart", exact: true })).toHaveCount(0)
    await expect(actions.getByRole("button", { name: "Open", exact: true })).toHaveCount(0)
    await expect(actions.getByRole("button", { name: "Reveal in Finder" })).toHaveCount(0)
    const tabs = page.getByRole("tablist", { name: "Pages" })
    await expect(tabs.getByRole("tab", { name: "Info" })).toBeVisible()
    await expect(tabs.getByRole("tab", { name: "Logs" })).toBeVisible()
    await expect(page).toHaveScreenshot("project-detail.png")
    await page.getByRole("button", { name: "Back to gallery" }).click()
    await expect(page.getByText("Demo API Service")).toBeVisible()
  })

  test("Detail action row has no Finder anymore (moved to the TitleBar ⋯ menu — not drivable in the native-menu mock, behavior covered by component tests)", async ({
    app,
  }) => {
    const { page } = app
    await page.getByText("Docs Site").first().click()
    await expect(
      page
        .locator('[data-parity="detail-actions"]')
        .getByRole("button", { name: "Reveal in Finder" }),
    ).toHaveCount(0)
    await expect(page.getByTitle("More")).toBeVisible()
  })

  test("Running project: stop/restart/open all present, open clickable", async ({ app }) => {
    const { page } = app
    await page.getByText("Demo API Service").first().click()
    const actions = page.locator('[data-parity="detail-actions"]')
    const stop = actions.getByRole("button", { name: "Stop", exact: true })
    const restart = actions.getByRole("button", { name: "Restart", exact: true })
    const open = actions.getByRole("button", { name: "Open", exact: true })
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
    await expect(page.getByText("Docs Site").first()).toBeVisible()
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
    await page.getByText("Demo API Service").first().click({ button: "right" })
    await expect
      .poll(async () => (await app.menu())?.items.map((i) => i.id))
      .toEqual(["stop", "restart", "open", "logs", "terminal", "reveal", "edit", "copy", "delete"])
    // Click "Edit": the action channel delivers the item id →
    // handleCtxSelect → edit dialog
    await app.clickMenuItem("edit")
    await expect(page.getByText("Edit project")).toBeVisible()
  })

  test('TitleBar "More" menu "Settings" click callback works', async ({ app }) => {
    const { page } = app
    await page.getByTitle("More", { exact: true }).click()
    await expect
      .poll(async () => (await app.menu())?.items.map((i) => i.id))
      .toEqual(["view", "settings", "startAll"])
    await app.clickMenuItem("settings")
    const calls = await app.invoked()
    expect(calls.some((c) => c.cmd === "open_settings")).toBe(true)
  })
})

test.describe("Running view (sidebar entry)", () => {
  test("Sidebar Running entry: live count badge; selecting shows only running projects; selecting again returns to all", async ({
    app,
  }) => {
    const { page, emit } = app
    const running = page.locator('[data-nav-key="status:running"]')
    // Entry order: directly under All projects, ahead of the grouping filters
    await expect(page.locator(".nav-item").nth(1)).toHaveAttribute("data-nav-key", "status:running")
    await expect(running.locator(".nav-count")).toHaveText("1")
    // Live (something runs): the count is the solid status badge
    await expect(running.locator(".nav-count.nav-badge")).toHaveCount(1)
    // The status bar stays read-only (DESIGN-SPEC §5): the running count is
    // plain text there; the sidebar entry is the only way into the view
    await expect(page.locator("footer button", { hasText: "running" })).toHaveCount(0)
    await expect(page.locator("footer")).toContainText("3 projects · 1 running")

    await running.click()
    await expect(running).toHaveAttribute("aria-current", "true")
    // Fixtures: demo-api running; docs-site stopped; legacy-worker failed
    await expect(page.locator("article")).toHaveCount(1)
    await expect(page.locator("article")).toContainText("Demo API Service")
    await expect(page).toHaveScreenshot("gallery-running.png")

    // The badge follows live state on the store's running predicate (starting counts)
    await emit("service-event", {
      project_id: "docs-site",
      state: { status: "starting", seq: 3 },
    })
    await expect(running.locator(".nav-count")).toHaveText("2")
    await expect(page.locator("article")).toHaveCount(2)

    // Clicking the selected entry toggles back to All projects
    await running.click()
    await expect(running).not.toHaveAttribute("aria-current", "true")
    await expect(page.locator("article")).toHaveCount(3)
  })

  test("Running view emptied live: honest empty state with a one-click exit", async ({ app }) => {
    const { page, emit } = app
    await page.locator('[data-nav-key="status:running"]').click()
    await expect(page.locator("article")).toHaveCount(1)
    // The last running project stops (engine event): the view names itself
    // instead of falling back to the search dead end
    await emit("service-event", { project_id: "demo-api", state: { status: "stopped", seq: 5 } })
    await expect(page.getByText("No running projects")).toBeVisible()
    await expect(page.getByText('No projects matching ""')).toHaveCount(0)
    // The sidebar entry leaves the live state: a plain 0 count, no badge
    const running = page.locator('[data-nav-key="status:running"]')
    await expect(running.locator(".nav-count")).toHaveText("0")
    await expect(running.locator(".nav-badge")).toHaveCount(0)

    await page.getByRole("button", { name: "Show all projects" }).click()
    await expect(page.locator("article")).toHaveCount(3)
    await expect(page.locator('[data-nav-key="all:all"]')).toHaveAttribute("aria-current", "true")
  })

  test("Errors-only turned on from the Running view leaves it (a project is never both running and failed)", async ({
    app,
  }) => {
    const { page } = app
    await page.locator('[data-nav-key="status:running"]').click()
    await expect(page.locator("article")).toHaveCount(1)

    await page.locator("footer button", { hasText: "failed" }).click()
    await expect(page.locator('[data-nav-key="status:running"]')).not.toHaveAttribute(
      "aria-current",
      "true",
    )
    await expect(page.locator("article")).toContainText("Legacy Worker")
  })
})

test.describe("Domain-switch shortcuts (⌘P / ⌘T)", () => {
  test("Meta+p/Meta+t toggle the segmented control's aria-pressed; ⌥/⇧ modifiers do not trigger", async ({
    app,
  }) => {
    const { page } = app
    const projects = page.getByRole("button", { name: "Projects", exact: true })
    const tools = page.getByRole("button", { name: "Tools", exact: true })
    await expect(projects).toHaveAttribute("aria-pressed", "true")

    // ⌘T → tools domain; ⌘P → back to projects (same onSwitchDomain
    // semantics as clicking the segmented control)
    await page.keyboard.press("Meta+t")
    await expect(tools).toHaveAttribute("aria-pressed", "true")
    await expect(page.getByText("All tools")).toBeVisible()
    await page.keyboard.press("Meta+p")
    await expect(projects).toHaveAttribute("aria-pressed", "true")
    await expect(page.getByText("Demo API Service")).toBeVisible()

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
    await page.getByText("Docs Site").first().click()
    await expect(page.getByText("Command", { exact: true })).toBeVisible()
    await page.keyboard.press("Meta+t")
    // Project detail collapses + tools domain activates
    await expect(page.getByRole("button", { name: "Tools", exact: true })).toHaveAttribute(
      "aria-pressed",
      "true",
    )
    await expect(page.locator('[data-parity="detail-title"]')).toHaveCount(0)
    await expect(page.getByText("All tools")).toBeVisible()
    // ⌘P returns to the projects domain gallery (detail already
    // collapsed, stays collapsed)
    await page.keyboard.press("Meta+p")
    await expect(page.getByText("Demo API Service")).toBeVisible()
    await expect(page.locator('[data-parity="detail-title"]')).toHaveCount(0)
  })
})

test.describe("CLI tools domain", () => {
  test.beforeEach(async ({ app }) => {
    // The sidebar "Tools" group heading is not clickable; domain
    // switching goes through the "All tools" nav item
    await app.page.getByRole("button", { name: "Tools", exact: true }).click()
    await app.page.getByText("All tools").click()
    await expect(app.page.getByText("gh", { exact: true })).toBeVisible()
  })

  test("Inventory cards render (note on card/pinned/source)", async ({ app }) => {
    const { page } = app
    // Notes are user-written and must be directly visible on the card's
    // secondary line
    await expect(page.getByText("Primary Agent CLI")).toBeVisible()
    await expect(page.getByText("Release tool from teammate")).toBeVisible()
    await expect(page).toHaveScreenshot("cli-gallery-card.png")
  })

  test("Tool detail and morph anchor (fgrid long value spans columns at the end)", async ({
    app,
  }) => {
    const { page } = app
    await page.locator("article", { hasText: "gh" }).click()
    await expect(page.getByText("Executable")).toBeVisible()
    // The detail root carries the morph anchor class (same View
    // Transitions recipe as the projects domain)
    await expect(page.locator(".vt-cli-card")).toHaveCount(1)
    // Info block fgrid (v6): the executable's long path spans both
    // columns with .wide at the end
    const grid = page.locator('[data-parity="detail-fgrid"]')
    await expect(grid).toBeVisible()
    await expect(grid.locator(".fcell.wide", { hasText: "Executable" })).toBeVisible()
    await expect(page).toHaveScreenshot("cli-detail.png")
  })

  test("Attribution row carries information only: the fix entry lives in the ⋯ menu (sheet behavior covered by component tests)", async ({
    app,
  }) => {
    const { page } = app
    await page.locator("article", { hasText: "gh" }).click()
    await expect(page.getByText("Installed by", { exact: true })).toBeVisible()
    // No action buttons inline in the info table (the native ⋯ menu is
    // not drivable in the mock environment)
    await expect(page.getByRole("button", { name: "Edit" })).toHaveCount(0)
  })

  test("Note edits in place: blur auto-saves and the display refreshes", async ({ app }) => {
    const { page } = app
    await page.locator("article", { hasText: "gh" }).click()
    await page.getByRole("button", { name: "Add note" }).click()
    const input = page.getByPlaceholder("e.g. internal release tool")
    await expect(input).toBeFocused()
    await input.fill("Internal release tool")
    await input.blur()
    // Saving goes through cli_set_user (writes the manual layer); after
    // the event flows back, the detail shows the new note in place
    const calls = await app.invoked()
    const setUserCall = calls.find((c) => c.cmd === "cli_set_user")
    expect(setUserCall?.args).toMatchObject({
      key: "brew:gh:gh",
      patch: { note: "Internal release tool" },
    })
    await expect(page.getByText("Internal release tool")).toBeVisible()
  })

  test("Card ⟳ checks only that tool", async ({ app }) => {
    const { page } = app
    await page
      .locator("article", { hasText: "gh" })
      .getByRole("button", { name: "Check for updates", exact: true })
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
    // attribution lines like "Installed by Claude Code"
    const ghCard = page.locator("article").filter({ has: page.getByText("gh", { exact: true }) })
    await expect(ghCard.getByRole("button", { name: "Update", exact: true })).toBeVisible()
    await ghCard.getByRole("button", { name: "Update", exact: true }).click()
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
      .getByRole("button", { name: "Check for updates", exact: true })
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
    await expect(page.getByText("Not checked", { exact: true })).toHaveCount(0)
    const actions = page.locator('[data-parity="detail-actions"]')
    await expect(
      actions.getByRole("button", { name: "Check for updates", exact: true }),
    ).toBeVisible()
    await expect(actions.getByRole("button", { name: "Update", exact: true })).toBeVisible()
    await actions.getByRole("button", { name: "Check for updates", exact: true }).click()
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
    await expect(page.getByText("Version source repo")).toBeVisible()
    await expect(page.getByText("Not checked", { exact: true })).toHaveCount(0)
    await expect(page.getByText(/No version found after binding/)).toHaveCount(0)
    // Bind (the repo cell edits in place)
    await page.getByRole("button", { name: /Add repo/ }).click()
    const input = page.getByPlaceholder("Add repo (e.g. github.com/owner/repo)")
    await input.fill("github.com/any/tman")
    await input.blur()
    // Landing writes the manual layer + validate-on-bind: one automatic
    // single-tool check (the GUI command layer's force=true bypasses the
    // TTL — the semantics live in the shell; the mock only sees key)
    const calls = await app.invoked()
    const setUser = calls.find((c) => c.cmd === "cli_set_user")
    expect(setUser?.args).toMatchObject({ key: dwsKey, patch: { repo_url: "github.com/any/tman" } })
    expect(calls.find((c) => c.cmd === "cli_check_updates")?.args).toEqual({ key: dwsKey })
    // After the event flows back: the status shows "Not checked" + the
    // repo cell's secondary line explains honestly (the mock's check
    // writes no latest = the shape of a git source finding nothing —
    // failures are absent and keep the old value, never pretending the
    // check succeeded)
    await expect(page.getByText("Not checked", { exact: true })).toBeVisible()
    await expect(page.getByText(/No version found after binding/)).toBeVisible()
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
      .getByRole("button", { name: "Update", exact: true })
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
    await page.getByRole("button", { name: "Back to gallery" }).click()
    await page
      .locator("article")
      .filter({ has: page.getByText("claude", { exact: true }) })
      .click()
    await expect(
      page
        .locator('[data-parity="detail-actions"]')
        .getByRole("button", { name: "Update", exact: true }),
    ).toBeHidden()
    // npx cache shape (chrome-devtools-mcp): newer version → the update
    // button is present and clickable (npx sources previously had no
    // update command — a detected new version had no button)
    await page.getByRole("button", { name: "Back to gallery" }).click()
    await page
      .locator("article")
      .filter({ has: page.getByText("chrome-devtools-mcp", { exact: true }) })
      .click()
    const npxBtn = page
      .locator('[data-parity="detail-actions"]')
      .getByRole("button", { name: "Update", exact: true })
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
    // "Installed by Claude Code" attribution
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
    await expect(
      page.locator('[data-parity="detail-fgrid"]').getByText("Commands", { exact: true }),
    ).toBeVisible()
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
    await expect(page.getByText("2 tools have updates: gh, chrome-devtools-mcp")).toBeVisible()
    // Native risk confirmation (the ask() channel; the mock always
    // confirms; copy assertions live in the vitest layer) — e2e asserts
    // the ask arguments and the condensed body, then proceeds straight
    // into serial updates after confirming
    await page.getByRole("button", { name: "Update All", exact: true }).click()
    const askCall = (await app.invoked()).find((c) => c.cmd === "plugin:dialog|message")
    expect(askCall).toBeDefined()
    const askArgs = askCall?.args as { title: string; message: string }
    expect(askArgs?.title).toBe("Update all 2 tools?")
    expect(askArgs?.message).toContain("Updating replaces the tool binaries")
    // The result row appearing = both actions in the batch have landed
    // (serial progression finished); the invoke log is complete by then.
    // Once the batch empties the updatable set, the view goes blank but
    // the result row persists (zero toasts on success — the bar is the
    // only feedback channel)
    await expect(page.getByText(/Updated 2:/)).toBeVisible()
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
    await expect(geminiCard.getByText("CLI not found")).toBeVisible()
    await expect(
      geminiCard.getByText(
        "Settings and sign-in state are still in place, but the command-line program is gone; reinstalling will restore it.",
      ),
    ).toBeVisible()
    // No binary to act on: the update/check button group is fully hidden
    // (not a single button left on the card)
    await expect(geminiCard.getByRole("button")).toHaveCount(0)
    // The detail opens as usual: config facts (login/MCP) still probed,
    // the action row hidden, the missing explanation present
    await geminiCard.click()
    await expect(page.getByText("Sign-in", { exact: true })).toBeVisible()
    await expect(page.getByText("Signed in")).toBeVisible()
    await expect(page.getByText("MCP servers")).toBeVisible()
    await expect(page.getByText("CLI not found")).toBeVisible()
    await expect(
      page.getByText(
        "Settings and sign-in state are still in place, but the command-line program is gone; reinstalling will restore it.",
      ),
    ).toBeVisible()
    const actions = page.locator('[data-parity="detail-actions"]')
    await expect(actions.getByRole("button", { name: "Update", exact: true })).toHaveCount(0)
    await expect(actions.getByRole("button", { name: "Check for updates" })).toHaveCount(0)
    // Still counted: sidebar All tools 8 / Agents 4 (gemini is a
    // rostered Agent), status bar "8 tools · 2 updatable"
    await page.getByRole("button", { name: "Back to gallery" }).click()
    await expect(page.locator('[data-nav-key="tool:all"] .nav-count')).toHaveText("8")
    await expect(page.locator('[data-nav-key="tool:agents"] .nav-count')).toHaveText("4")
    await expect(page.getByText("8 tools · 2 updatable")).toBeVisible()
  })
})

test.describe("Agents filter in the tools domain", () => {
  test.beforeEach(async ({ app }) => {
    await app.page.getByRole("button", { name: "Tools", exact: true }).click()
    await app.page.getByText("All tools").click()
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
    await expect(page.getByText("Tools installed by this agent")).toBeVisible()
    // dws is attributed to Codex (report-name containment match) → the
    // reverse-index row is present
    await expect(page.locator('button[title="dws"]')).toBeVisible()
    await expect(page).toHaveScreenshot("tools-agent-detail.png")
    // Same domain: the tools segment stays active (cross-domain jumps no
    // longer exist)
    await expect(page.getByRole("button", { name: "Tools", exact: true })).toHaveAttribute(
      "aria-pressed",
      "true",
    )
    // Clicking a reverse-index row → that tool's detail (morphs within
    // the same pane, no domain switch)
    await page.locator('button[title="dws"]').click()
    await expect(page.getByText("Executable")).toBeVisible()
    await expect(page.locator('[data-parity="detail-title"]')).toHaveText("dws")
    // dws is not a recognized Agent → the reverse-index block disappears
    // with it (conditionally rendered with the selected item)
    await expect(page.getByText("Tools installed by this agent")).toHaveCount(0)
    await expect(page.getByRole("button", { name: "Tools", exact: true })).toHaveAttribute(
      "aria-pressed",
      "true",
    )
    // Going back lands in the tools domain
    await page.getByRole("button", { name: "Back to gallery" }).click()
    await expect(page.getByText("All tools")).toBeVisible()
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

  test('Attribution link same-domain jump: card\'s "Installed by Claude Code" → claude detail', async ({
    app,
  }) => {
    const { page } = app
    // gh's attribution row (attribution hits the roster → clickable
    // link; .stop keeps it from opening gh's detail)
    const ghCard = page.locator("article").filter({ has: page.getByText("gh", { exact: true }) })
    await ghCard.getByText("Installed by Claude Code").click()
    await expect(page.getByText("Executable")).toBeVisible()
    // What opens is claude's detail, not gh's
    await expect(page.locator('[data-parity="detail-title"]')).toHaveText("claude")
    // Same domain: the tools segment stays active
    await expect(page.getByRole("button", { name: "Tools", exact: true })).toHaveAttribute(
      "aria-pressed",
      "true",
    )
  })
})

test.describe("Tools×Projects dependency index (cross-domain bidirectional jumps)", () => {
  test.beforeEach(async ({ app }) => {
    await app.page.getByRole("button", { name: "Tools", exact: true }).click()
    await app.page.getByText("All tools").click()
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
    await expect(page.getByText("Used by projects")).toBeVisible()
    // Click the project row → cross-domain switch into the projects
    // domain straight to the project detail (no new morph name, instant)
    await page.locator("button").filter({ hasText: "Demo API Service" }).click()
    await expect(page.locator('[data-parity="detail-title"]')).toHaveText("Demo API Service")
    // The projects segment is active (domain switched)
    await expect(page.getByRole("button", { name: "Projects", exact: true })).toHaveAttribute(
      "aria-pressed",
      "true",
    )
    // The project side of the same index: the local-tools block (name in
    // mono + source text); clicking returns to the tools domain straight
    // to the detail
    await expect(page.getByText("Local tools")).toBeVisible()
    await page.locator('button[title="Open tool gh details"]').click()
    await expect(page.locator('[data-parity="detail-title"]')).toHaveText("gh")
    await expect(page.getByRole("button", { name: "Tools", exact: true })).toHaveAttribute(
      "aria-pressed",
      "true",
    )
    // Going back lands in the tools domain list
    await page.getByRole("button", { name: "Back to gallery" }).click()
    await expect(page.getByText("All tools")).toBeVisible()
  })

  test("Version-history timeline (v6 .tl shape): marker rules — latest (first ≠ current) / current install", async ({
    app,
  }) => {
    const { page } = app
    await page
      .locator("article")
      .filter({ has: page.getByText("gh", { exact: true }) })
      .click()
    await expect(page.getByText("Version history")).toBeVisible()
    // Version numbers and relative times (2.98.0 also appears in the
    // header version slot; assert on a timeline-only version)
    await expect(page.locator(".vt-cli-card").getByText("2.96.0")).toBeVisible()
    await expect(page.locator(".vt-cli-card").getByText("16 days ago")).toBeVisible()
    // Exactly one of each marker: latest (first 2.98.0 ≠ current
    // 2.97.0) + current install (the 2.97.0 row)
    await expect(page.getByText("Latest", { exact: true })).toBeVisible()
    await expect(page.getByText("Current", { exact: true })).toBeVisible()
    // The new detail shape enters the baseline (UI-RULES §7.4): scroll
    // to the "used by projects" block as the origin so both blocks + the
    // .tl timeline shape (dots/connector lines/markers) are in frame —
    // the existing cli-detail viewport does not cover this
    await page.getByText("Used by projects").scrollIntoViewIfNeeded()
    await expect(page).toHaveScreenshot("cli-detail-dep-index.png")
    // Tools without version history (rg: the cargo source carries no
    // history) render no block — honest degradation
    await page.getByRole("button", { name: "Back to gallery" }).click()
    await page
      .locator("article")
      .filter({ has: page.getByText("rg", { exact: true }) })
      .click()
    await expect(page.getByText("Version history")).toHaveCount(0)
  })
})

test.describe("Tool detail enhancements (registry metadata and file facts)", () => {
  test.beforeEach(async ({ app }) => {
    await app.page.getByRole("button", { name: "Tools", exact: true }).click()
    await app.page.getByText("All tools").click()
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
    await expect(page.getByText("Official GitHub CLI")).toBeVisible()
    // The info table's License row (rendered only when present)
    await expect(page.getByText("License")).toBeVisible()
    await expect(page.getByText("MIT")).toBeVisible()
    // Tools without registry metadata render neither row
    await page.getByRole("button", { name: "Back to gallery" }).click()
    await page
      .locator("article")
      .filter({ has: page.getByText("rg", { exact: true }) })
      .click()
    await expect(page.getByText("License")).toHaveCount(0)
  })

  test("Standalone tools: file size + code signature (unsigned = warning dot + text)", async ({
    app,
  }) => {
    const { page } = app
    await page
      .locator("article")
      .filter({ has: page.getByText("dws", { exact: true }) })
      .click()
    await expect(page.getByText("File size")).toBeVisible()
    await expect(page.getByText("18 MB")).toBeVisible()
    await expect(page.getByText("Code signing")).toBeVisible()
    await expect(page.getByText("Unsigned", { exact: true })).toBeVisible()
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
    await expect(page.getByText("Sign-in", { exact: true })).toBeVisible()
    await expect(page.getByText("Signed in", { exact: true })).toBeVisible()
    // MCP mounts block: server names in mono present, the noterm row
    // carries the "NoTerm connected" badge on its right edge
    await expect(page.getByText("MCP servers")).toBeVisible()
    await expect(page.getByText("noterm", { exact: true })).toBeVisible()
    await expect(page.getByText("NoTerm connected")).toBeVisible()
    // claude (fixtures: logged out + config read but nothing mounted) →
    // gray logged-out dot + honest empty state
    await page.getByRole("button", { name: "Back to gallery" }).click()
    await page
      .locator("article")
      .filter({ has: page.getByText("claude", { exact: true }) })
      .click()
    await expect(page.getByText("Signed out", { exact: true })).toBeVisible()
    await expect(page.getByText("No MCP servers mounted")).toBeVisible()
    // gh (a non-Agent tool): neither the login-state row nor the MCP
    // block renders (list/sidebar untouched)
    await page.getByRole("button", { name: "Back to gallery" }).click()
    await page
      .locator("article")
      .filter({ has: page.getByText("gh", { exact: true }) })
      .click()
    await expect(page.getByText("Sign-in")).toHaveCount(0)
    await expect(page.getByText("MCP servers")).toHaveCount(0)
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
    await expect(nav.getByRole("button", { name: "Terminal", exact: true })).toBeVisible()
    await expect(settings.getByText("Language", { exact: true })).toBeVisible()

    // Terminal pane: the pop-up backfills the default + switching
    // persists immediately (the invoked log lives in this page's mock)
    await nav.getByRole("button", { name: "Terminal", exact: true }).click()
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
    await settings.getByText("Language", { exact: true }).waitFor()
    expect((await invoked()).filter((x) => x.cmd === "get_network_settings")).toHaveLength(0)

    const nav = settings.locator('[data-parity="settings-sidebar"]')
    await nav.getByRole("button", { name: "Network", exact: true }).click()
    // Activating fetches settings; the two source-transparency rows
    // render (mock: shell detected / system proxy unset)
    await expect
      .poll(() => invoked().then((xs) => xs.filter((x) => x.cmd === "get_network_settings").length))
      .toBe(1)
    await expect(settings.getByText("Terminal environment", { exact: true })).toBeVisible()
    await expect(settings.getByText("127.0.0.1:20501", { exact: true })).toBeVisible()
    await expect(settings.getByText("Not set", { exact: true })).toBeVisible()
    // Status row: "Using ..." + source small print; the three-state
    // segmented control present (Auto by default)
    await expect(settings.getByText("Using 127.0.0.1:20501")).toBeVisible()
    await expect(settings.getByRole("button", { name: "Auto", exact: true })).toBeVisible()

    // Test connection: the result row expands in place (mock 42ms)
    await settings.getByRole("button", { name: "Test Connection" }).click()
    await expect(settings.getByText("Connected through 127.0.0.1:20501")).toBeVisible()

    // Bypass list: the three locked entries present; Enter adds and
    // saves
    await expect(settings.getByText("localhost")).toBeVisible()
    const bypassInput = settings.getByLabel("Add a host or domain")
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
    await settings.getByRole("button", { name: "Auto", exact: true }).click()
    await expect(settings).toHaveScreenshot("settings-network.png")
    await settings.close()
  })
})
