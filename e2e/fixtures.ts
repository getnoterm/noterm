import { type Browser, test as base, type Page } from "@playwright/test"
import type { CliEntry, ProjectLocalTools } from "../src/lib/cliTypes"
import type { ServiceSnapshot } from "../src/lib/types"
import { installTauriMock, type MockState } from "./tauri-mock"

/**
 * E2E fixture：真实前端产物 + mock IPC，headless Chromium 运行（不占前台）。
 * 每个用例拿到独立 context：{ page, emit, invoked(), clipboard() }。
 * invoked/clipboard 是即时快照（跨 evaluate 的引用会失联，每次重新拉取）。
 */

const HOUR = 3_600_000

export function projectFixtures(): ServiceSnapshot[] {
  const now = Date.now()
  return [
    {
      config: {
        id: "demo-api",
        name: "演示 API 服务",
        note: "验收用演示项目",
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
        name: "文档站",
        note: "vite 起的本地文档",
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
        name: "旧版 worker",
        path: "/Users/demo/projects/legacy-worker",
        command: "node worker.js",
        env: {},
      },
      state: { status: "error", exit_code: 1, message: "端口 9100 被占用", seq: 7 },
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
        description: "GitHub 官方命令行工具",
        license: "MIT",
        // Tools×Projects 依赖索引（工具侧）：被演示项目使用（id 是跳转键，
        // 与 projectToolsFixtures 的 demo-api 同一身份）
        used_by: [{ id: "demo-api", name: "演示 API 服务" }],
        // 版本历史（服务端 8 条封顶形状；当前安装 2.97.0 在第二位）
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
        // Agent 元数据另一组形态：已登出（灰点）+ 读了配置但没有挂载（诚实空态）
        login_state: false,
        mcp_servers: [],
        attribution: { kind: "manual" },
      },
      status: "up_to_date",
      checkable: true,
      note: "主力 Agent CLI",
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
        // Agent 元数据（引擎 agent_meta 探测形状）：已登录 + MCP 挂载名单
        // （含 noterm 自举形态——「已接入 NoTerm」徽标的数据源）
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
        attribution: { kind: "inferred", evidence: "brew install rg · 时间吻合" },
      },
      status: "up_to_date",
      checkable: true,
      note: undefined,
      pinned: false,
    },
    {
      // npx 缓存形态：有新版 → 有更新按钮（npx -y pkg@latest 刷新缓存），
      // 但右键/详情无卸载（缓存清理是 npm cache clean 的领地）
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
      note: "同事写的发布工具",
      pinned: false,
      check_cmd: "dws self check",
      update_cmd: "dws self update",
    },
    {
      // 0.9.1 ④ 缺失态（cli_missing）：名录 Agent 的家目录配置还在（login/MCP
      // 照探），命令行程序不在了（npm reify 间隙/卸载残态）——行内 warn 徽标 +
      // 动作按钮隐藏 + 计数照常计入；重装后自动恢复
      tool: {
        key: "npm:@google/gemini-cli:gemini",
        name: "gemini",
        // 引擎缺失支路 = 保留上一轮扫描条目原样（不是清空形状）：path/version
        // 等旧事实原样（path 已不在盘上，但字符串还在——消失保护的判定依据），
        // 只打 cli_missing 标
        path: "/opt/homebrew/bin/gemini",
        source: "npm",
        package: "@google/gemini-cli",
        version: "0.14.0",
        latest: "0.14.0",
        checked_at_ms: now - 2 * HOUR,
        installed_at_ms: now - 60 * 24 * HOUR,
        agent_confidence: "known",
        login_state: true,
        // 配置事实照探（0.9.1 ④ 的价值主张：缺失但可感知）
        mcp_servers: ["noterm"],
        cli_missing: true,
        attribution: { kind: "unknown" },
      },
      // 旧事实照常计算：version=latest → 已是最新（缺失行不参与批量与更新箭头，
      // 由 cli_missing 单字段把守，与 status 形状无关）
      status: "up_to_date",
      checkable: true,
      note: undefined,
      pinned: false,
    },
  ]
}

/** Tools×Projects 依赖索引的项目侧视图（cli 快照携带；demo-api ↔ gh 一条关联） */
export function projectToolsFixtures(): ProjectLocalTools[] {
  return [
    {
      project_id: "demo-api",
      project_name: "演示 API 服务",
      tools: [["brew:gh:gh", "gh"]],
    },
  ]
}

export interface MockedApp {
  page: Page
  state: MockState
  /** 模拟 Rust 侧事件广播（service-event / cli-event …） */
  emit: (event: string, payload: unknown) => Promise<void>
  /** invoke 调用记录（即时快照） */
  invoked: () => Promise<Array<{ cmd: string; args: unknown }>>
  /** 剪贴板写入记录（即时快照） */
  clipboard: () => Promise<string[]>
  /** 当前弹出中的原生菜单（条目 id 列表），无弹出菜单时为 null */
  menu: () => Promise<{ id: string; items: Array<{ id: string }> } | null>
  /** 模拟点击当前弹出菜单的条目（经动作通道投递，同真实 muda 链路） */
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
    // freeze：截图稳定优先（reduce 让 View Transitions 直切）；动效契约测试
    // 用 freeze=false（no-preference），过渡保持真实参数
    reducedMotion: freeze ? "reduce" : "no-preference",
  })
  await context.addInitScript(installTauriMock, state)
  const page = await context.newPage()
  // 浏览器侧报错转发到测试输出（mock 漏实现/前端崩溃的第一现场）
  page.on("pageerror", (err) => console.error(`[pageerror] ${err.stack ?? err.message}`))
  page.on("console", (msg) => {
    if (msg.type() === "error") console.error(`[console.error] ${msg.text()}`)
  })
  await page.goto("/")
  // 挂载就绪屏障：首个演示项目可见 = App onMounted 的 IPC 初始化链走完、
  // 画廊首渲染落地。没有这道屏障，紧随其后的 emit（menu-action 等）可能
  // 早于监听注册被 mock 静默丢弃，偶发截图红
  await page.getByText("演示 API 服务").first().waitFor({ state: "visible" })
  if (freeze) {
    // 截图稳定性：禁 CSS 过渡/动画（reducedMotion 管媒体查询与 View Transitions）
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
  /** 常规用例：冻结动效（截图稳定） */
  app: async ({ browser }, use) => makeApp(browser, true, use),
  /** 动效/过渡断言用：不冻结，保留真实 transition 参数 */
  appRaw: async ({ browser }, use) => makeApp(browser, false, use),
})

export { test }
