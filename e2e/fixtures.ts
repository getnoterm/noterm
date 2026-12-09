import { type Browser, test as base, type Page } from "@playwright/test"
import type { CliEntry, ProjectLocalTools } from "../src/lib/cliTypes"
import type { ServiceSnapshot } from "../src/lib/types"
import { installTauriMock, type MockState } from "./tauri-mock"

/**
 * E2E fixture: the real frontend bundle + mocked IPC, running in headless
 * Chromium (no foreground window). Each case gets a fresh context:
 * { page, emit, invoked(), clipboard() }. invoked/clipboard are
 * point-in-time snapshots (references break across evaluates, so they
 * are re-fetched every time).
 */

const HOUR = 3_600_000

export function projectFixtures(): ServiceSnapshot[] {
  const now = Date.now()
  return [
    {
      config: {
        id: "demo-api",
        name: "Demo API Service",
        note: "Demo project for QA",
        path: "/Users/demo/projects/demo-api",
        command: "python -m http.server 8000",
        env: {},
        url: "http://127.0.0.1:8000",
        url_auto: false,
        stacks: [{ name: "Python" }],
      },
      state: { status: "running", pid: 48213, started_at_ms: now - 3 * HOUR, seq: 4 },
    },
    {
      config: {
        id: "docs-site",
        name: "Docs Site",
        note: "Local docs served by Vite",
        path: "/Users/demo/projects/docs-site",
        command: "pnpm dev",
        env: {},
        stacks: [{ name: "Node.js", version: "22" }],
      },
      state: { status: "stopped", seq: 2 },
    },
    {
      config: {
        id: "legacy-worker",
        name: "Legacy Worker",
        path: "/Users/demo/projects/legacy-worker",
        command: "node worker.js",
        env: {},
      },
      state: { status: "error", exit_code: 1, message: "Port 9100 is already in use", seq: 7 },
    },
  ]
}

export function cliToolFixtures(): CliEntry[] {
  const now = Date.now()
  const isoDaysAgo = (d: number) => new Date(now - d * 24 * HOUR).toISOString()
  return [
    {
      tool: {
        key: "brew:gh:gh",
        name: "gh",
        path: "/opt/homebrew/bin/gh",
        source: "homebrew",
        package: "gh",
        version: "2.97.0",
        latest: "2.98.0",
        installed_at_ms: now - 40 * 24 * HOUR,
        attribution: { kind: "agent", agent: "Claude Code", at_ms: now - 40 * 24 * HOUR },
        description: "Official GitHub CLI",
        license: "MIT",
        // Tools×Projects dependency index (tool side): used by the demo
        // project (id is the jump key, same identity as demo-api in
        // projectToolsFixtures)
        used_by: [{ id: "demo-api", name: "Demo API Service" }],
        // Version history (server-side shape capped at 8; the installed
        // 2.97.0 sits second)
        version_history: [
          {
            version: "2.98.0",
            iso_time: isoDaysAgo(2),
          },
          { version: "2.97.0", iso_time: isoDaysAgo(16) },
          { version: "2.96.0", iso_time: isoDaysAgo(30) },
          { version: "2.95.0", iso_time: isoDaysAgo(44) },
        ],
      },
      status: "update_available",
      checkable: true,
      note: undefined,
      pinned: false,
    },
    {
      tool: {
        key: "npm:@scope/claude-code:claude",
        name: "claude",
        path: "/opt/homebrew/bin/claude",
        source: "npm",
        package: "@scope/claude-code",
        bins: ["claude-agent", "claude-kit"],
        version: "2.1.263",
        latest: "2.1.263",
        installed_at_ms: now - 10 * 24 * HOUR,
        agent_confidence: "known",
        // Another shape of Agent metadata: logged out (gray dot) + config
        // read but nothing mounted (honest empty state)
        login_state: false,
        mcp_servers: [],
        attribution: { kind: "manual" },
      },
      status: "up_to_date",
      checkable: true,
      note: "Primary Agent CLI",
      pinned: true,
    },
    {
      tool: {
        key: "npm:@openai/codex:codex",
        name: "codex",
        path: "/opt/homebrew/bin/codex",
        source: "npm",
        package: "@openai/codex",
        version: "0.50.0",
        latest: "0.50.0",
        installed_at_ms: now - 20 * 24 * HOUR,
        agent_confidence: "known",
        // Agent metadata (the engine's agent_meta probe shape): logged in
        // + MCP mount list (including the noterm bootstrap shape — the
        // data source of the "connected to NoTerm" badge)
        login_state: true,
        mcp_servers: ["noterm", "exa", "playwright"],
        attribution: { kind: "unknown" },
      },
      status: "up_to_date",
      checkable: true,
      note: undefined,
      pinned: false,
    },
    {
      tool: {
        key: "npm:askdev:askdev",
        name: "askdev",
        path: "/opt/homebrew/bin/askdev",
        source: "npm",
        package: "askdev",
        version: "0.3.2",
        installed_at_ms: now - 5 * 24 * HOUR,
        agent_confidence: "known",
        attribution: { kind: "unknown" },
      },
      status: "not_checked",
      checkable: true,
      note: undefined,
      pinned: false,
    },
    {
      tool: {
        key: "cargo:ripgrep:rg",
        name: "rg",
        path: "/Users/demo/.cargo/bin/rg",
        source: "cargo",
        package: "ripgrep",
        version: "14.1.1",
        installed_at_ms: now - 200 * 24 * HOUR,
        attribution: { kind: "inferred", evidence: "brew install rg · timestamp match" },
      },
      status: "up_to_date",
      checkable: true,
      note: undefined,
      pinned: false,
    },
    {
      // npx cache shape: a newer version → an update button exists (npx
      // -y pkg@latest refreshes the cache), but no uninstall in the
      // context menu/detail (cache cleanup belongs to npm cache clean)
      tool: {
        key: "npx:chrome-devtools-mcp:chrome-devtools-mcp",
        name: "chrome-devtools-mcp",
        path: "/Users/demo/.npm/_npx/0aed0e19bdc09f4b/node_modules/.bin/chrome-devtools-mcp",
        source: "npx",
        package: "chrome-devtools-mcp",
        version: "0.4.0",
        latest: "0.6.1",
        installed_at_ms: now - 30 * 24 * HOUR,
        attribution: { kind: "unknown" },
      },
      status: "update_available",
      checkable: true,
      note: undefined,
      pinned: false,
    },
    {
      tool: {
        key: "bin:dws:/Users/demo/.local/bin",
        name: "dws",
        path: "/Users/demo/.local/bin/dws",
        source: "standalone",
        version: "1.4.2",
        installed_at_ms: now - 150 * 24 * HOUR,
        agent_confidence: undefined,
        file_size: 18_874_368,
        code_signed: false,
        attribution: { kind: "agent", agent: "Codex", at_ms: now - 150 * 24 * HOUR },
      },
      status: null,
      checkable: false,
      note: "Release tool from teammate",
      pinned: false,
      check_cmd: "dws self check",
      update_cmd: "dws self update",
    },
    {
      // Missing state (cli_missing): the rostered Agent's home-dir config
      // is still there (login/MCP still probed), but the binary is gone
      // (npm reify window / uninstall residue) — inline warn badge +
      // action buttons hidden + still counted; recovers automatically on
      // reinstall
      tool: {
        key: "npm:@google/gemini-cli:gemini",
        name: "gemini",
        // The engine's missing branch = keep the last scan's entry as-is
        // (not a blanked shape): old facts like path/version remain (the
        // path is no longer on disk but the string survives — what the
        // disappearance guard keys on), only the cli_missing flag is set
        path: "/opt/homebrew/bin/gemini",
        source: "npm",
        package: "@google/gemini-cli",
        version: "0.14.0",
        latest: "0.14.0",
        checked_at_ms: now - 2 * HOUR,
        installed_at_ms: now - 60 * 24 * HOUR,
        agent_confidence: "known",
        login_state: true,
        // Config facts still probed (the value proposition: missing yet
        // observable)
        mcp_servers: ["noterm"],
        cli_missing: true,
        attribution: { kind: "unknown" },
      },
      // Old facts still computed: version=latest → up to date (the
      // missing row stays out of bulk actions and the update arrow,
      // guarded by the single cli_missing field, independent of the
      // status shape)
      status: "up_to_date",
      checkable: true,
      note: undefined,
      pinned: false,
    },
  ]
}

/** Project-side view of the Tools×Projects dependency index (carried by
 * the cli snapshot; one link demo-api ↔ gh) */
export function projectToolsFixtures(): ProjectLocalTools[] {
  return [
    {
      project_id: "demo-api",
      project_name: "Demo API Service",
      tools: [["brew:gh:gh", "gh"]],
    },
  ]
}

export interface MockedApp {
  page: Page
  state: MockState
  /** Emulate a Rust-side event broadcast (service-event / cli-event …) */
  emit: (event: string, payload: unknown) => Promise<void>
  /** invoke call log (point-in-time snapshot) */
  invoked: () => Promise<Array<{ cmd: string; args: unknown }>>
  /** Clipboard write log (point-in-time snapshot) */
  clipboard: () => Promise<string[]>
  /** The currently popped-up native menu (item id list), null when none */
  menu: () => Promise<{ id: string; items: Array<{ id: string }> } | null>
  /** Emulate a click on a popped-up menu item (delivered through the
   * action channel, same chain as the real muda path) */
  clickMenuItem: (itemId: string) => Promise<void>
}

async function makeApp(browser: Browser, freeze: boolean, use: (v: MockedApp) => Promise<void>) {
  const state: MockState = {
    engineInfo: "noterm-engine 0.1.0 (mock)",
    projects: projectFixtures(),
    cliTools: cliToolFixtures(),
    projectTools: projectToolsFixtures(),
  }
  const context = await browser.newContext({
    // freeze: screenshot stability first (reduce makes View Transitions
    // cut directly); motion-contract tests use freeze=false
    // (no-preference) so transitions keep their real parameters
    reducedMotion: freeze ? "reduce" : "no-preference",
  })
  await context.addInitScript(installTauriMock, state)
  const page = await context.newPage()
  // Forward browser-side errors to test output (the first crime scene
  // for mock gaps/frontend crashes)
  page.on("pageerror", (err) => console.error(`[pageerror] ${err.stack ?? err.message}`))
  page.on("console", (msg) => {
    if (msg.type() === "error") console.error(`[console.error] ${msg.text()}`)
  })
  await page.goto("/")
  // Mount-ready barrier: the first demo project visible = App
  // onMounted's IPC init chain has run and the gallery's first render has
  // landed. Without it, a closely following emit (menu-action etc.) can
  // land before listeners register and be silently dropped by the mock —
  // flaky screenshot failures
  await page.getByText("Demo API Service").first().waitFor({ state: "visible" })
  if (freeze) {
    // Screenshot stability: disable CSS transitions/animations
    // (reducedMotion governs media queries and View Transitions)
    await page.addStyleTag({
      content:
        "*,*::before,*::after{transition:none!important;animation:none!important;caret-color:transparent!important}",
    })
  }
  await use({
    page,
    state,
    emit: (event, payload) =>
      page.evaluate(
        ([e, p]) =>
          (
            window as unknown as { __notermMock: { emit: (e: string, p: unknown) => void } }
          ).__notermMock.emit(e, p),
        [event, payload],
      ),
    invoked: () =>
      page.evaluate(
        () => (window as unknown as { __notermMock: { invoked: unknown[] } }).__notermMock.invoked,
      ) as Promise<Array<{ cmd: string; args: unknown }>>,
    clipboard: () =>
      page.evaluate(
        () =>
          (window as unknown as { __notermMock: { clipboard: string[] } }).__notermMock.clipboard,
      ),
    menu: () =>
      page.evaluate(
        () => (window as unknown as { __notermMock: { menu: unknown } }).__notermMock.menu,
      ) as Promise<{ id: string; items: Array<{ id: string }> } | null>,
    clickMenuItem: (itemId) =>
      page.evaluate(
        (id) =>
          (
            window as unknown as {
              __notermMock: { clickMenuItem: (id: string) => void }
            }
          ).__notermMock.clickMenuItem(id),
        itemId,
      ),
  })
  await context.close()
}

const test = base.extend<{ app: MockedApp; appRaw: MockedApp }>({
  /** Regular cases: motion frozen (stable screenshots) */
  app: async ({ browser }, use) => makeApp(browser, true, use),
  /** For motion/transition assertions: not frozen, real transition
   *  parameters kept */
  appRaw: async ({ browser }, use) => makeApp(browser, false, use),
})

export { test }
