# NoTerm

[![CI](https://github.com/getnoterm/noterm/actions/workflows/ci.yml/badge.svg)](https://github.com/getnoterm/noterm/actions/workflows/ci.yml)
[![Release](https://img.shields.io/github/v/release/getnoterm/noterm)](https://github.com/getnoterm/noterm/releases)
[![Platform](https://img.shields.io/badge/platform-macOS%2013%2B-black)](https://github.com/getnoterm/noterm/releases)
[![License: MIT OR Apache-2.0](https://img.shields.io/badge/license-MIT%20OR%20Apache--2.0-blue.svg)](LICENSE-MIT)

**No terminal, just run.** AI 编程时代的本地服务控制面板（macOS）。

[English](README.md) | 简体中文

AI Agent 每天都在启动本地服务——dev server、隧道、worker——但人对它们一无所知。NoTerm 给你（和你的 Agent）一个唯一的事实来源：**这个本地服务还活着吗、怎么访问它**。它不是终端替代品，也不是服务器运维工具，它看护的是*你这台机器上*的服务。

它是 **Agent 优先**的：内置 MCP 服务器，让 Claude Code、Codex 等 Agent 看到并操作你所看到的一切——见 [MCP 接入](#mcp-接入for-ai-agents)。

| 如果你熟悉… | NoTerm 是… |
|---|---|
| htop / 活动监视器 | …围绕「还活着吗、怎么访问」构建，而不是进程表 |
| Docker Desktop | …面向 Agent 启动的*所有*本地服务，不止容器——而且 Agent 可以直接操作（11 个 MCP 工具） |

![NoTerm — 项目画廊](docs/assets/screenshot-gallery.png)

## 安装

```bash
brew install --cask wunamesst/tap/noterm
```

或者从 [GitHub Releases](https://github.com/getnoterm/noterm/releases) 获取最新 `.dmg`，把 NoTerm 拖入 Applications。

> NoTerm 要求 macOS 13+（Apple Silicon）。Windows/Linux 暂不支持，后续版本会适配。

<details>
<summary><strong>首次打开被 macOS 拦截？</strong> 在系统设置里放行即可，不需要终端</summary>

<br>

NoTerm 是免费开源应用，采用 **ad-hoc 签名**（未购买 Apple Developer ID，下载副本因此没有公证）。所以 macOS 会拦住首次打开的副本——无论它是下载的还是通过 Homebrew 安装的——并建议把它「移到废纸篓」。

不要点「移到废纸篓」。关掉弹窗后，打开**系统设置 → 隐私与安全性**，点**仍要打开**。

0.9.6 及更早的版本签名不完整，macOS 会提示「已损坏」，也不提供「仍要打开」。升级即可解决；如果必须留在旧版本，在终端执行一次 `xattr -cr /Applications/NoTerm.app`。

随包分发的 MCP 组件（`noterm-mcp`）由应用自身写出、不带隔离标记，Agent 可直接执行，无需额外放行。

</details>

> **0.x 数据提示**：NoTerm 的全部数据存放在 `~/Library/Application Support/run.noterm.desktop/`。1.0 之前，升级可能变更落盘格式——跨版本升级前建议备份该目录（降级不保证能读取新数据）。

## 功能特性

- **人话状态**——每个项目一张卡片，用大白话描述状态（运行中 / 启动中 / 已停止 / 无法启动），附端口、路径与运行时长。详情一步可达，但绝不逼你看。
- **CLI 工具管理**——扫描本机 npm / Homebrew / cargo / pipx / go / 独立安装的命令行工具，呈现版本与可更新状态，一键更新 / 卸载；无注册表的工具可绑定 git 仓库或自定义检查 / 升级命令跟踪版本。内置约 20 个编程 Agent 名录（Claude Code、Codex、Gemini CLI、opencode…）自动识别，支持登录态与 MCP 挂载探测、安装归因（"Codex 装的"）与项目↔工具互相索引。
- **实时体检**——详情页实时看护每个服务：访问入口 HTTP 探活（状态码、延迟、近期历史条带）、CPU 负载条带与 2 分钟峰值、进程树内存、逐进程 CPU/内存明细。
- **动态时间线**——每个操作都归因到操作者（GUI / API / MCP / 系统）：启动、停止、重启、崩溃、自动识别的访问入口、接管的进程（NoTerm 在磁盘上发现已在运行的服务并收编看护）。谁在什么时候做了什么，一眼可见。
- **启动、停止、重启**——卡片上、详情页、菜单栏托盘，或批量启停。
- **访问入口自动识别**——从服务日志里学习 URL（兜底扫监听端口）；手动填写的入口永不被覆盖。
- **崩溃自动重启**——按项目可选：不重启 / 仅失败时 / 总是，带退避与连崩熔断。
- **清单识别**——把目录丢给 NoTerm，自动推断启动命令（`package.json` 及 pnpm/yarn/bun 锁文件、`Cargo.toml`、Docker Compose、Python 入口），顺带识别技术栈与锁定版本（`.nvmrc`、`engines.node`、`rust-toolchain`、`requires-python`、`.python-version`）。
- **实时日志**——浮动日志面板与项目日志视图，支持搜索；自动剥离 ANSI 色码。
- **菜单栏托盘**——聚合运行计数与逐项目启停/打开，无需切窗口。关闭窗口后 NoTerm 常驻 Dock 与托盘，服务继续运行。
- **标签与搜索**——按标签分组，按名称/命令/路径/标签过滤。
- **代理感知的网络**——CLI 工具更新与版本检测可走你的代理：自动（复刻终端环境，含 macOS 系统代理）/ 直连 / 自定义（附连接测试）；支持绕过列表；可选把代理环境变量传递给你启动的服务。
- **系统通知**——服务崩溃或恢复时收到系统级通知。
- **原生且无障碍**——毛玻璃与原生平铺布局，跟随系统「降低透明度」「减弱动态效果」设置。
- **Agent 第一公民**——AI Agent 接口是一等公民，不是附加品（见下）。

![NoTerm — 详情页与实时体检](docs/assets/screenshot-detail.png)

![NoTerm — CLI 工具清单与版本更新](docs/assets/screenshot-cli-tools.png)

## MCP 集成（给 AI Agent 用）

NoTerm 自带 MCP 服务器（`noterm-mcp`），经本地 HTTP API 与应用对话。你的 Agent 获得 11 个工具：`noterm_list`、`noterm_create`、`noterm_update`、`noterm_start`、`noterm_stop`、`noterm_restart`、`noterm_status`、`noterm_logs`、`noterm_url`、`noterm_cli_list`、`noterm_cli_report_install`。

打开 **设置（⌘, 独立窗口）** 即可拿到端口、访问令牌和可直接粘贴的配置片段。片段里的 `noterm-mcp` 路径以设置页为准——它指向应用数据目录下的固定位置（`~/Library/Application Support/run.noterm.desktop/bin/noterm-mcp`），应用升级、挪动都不影响，Agent 配一次长期有效。

**Claude Code（命令行）**

```bash
claude mcp add noterm -- /path/to/noterm-mcp
```

**Codex（`~/.codex/config.toml`）**

```toml
[mcp_servers.noterm]
command = "/path/to/noterm-mcp"
```

**Cursor / ZCode / 任意 MCP 客户端（`mcp.json`）**

```json
{
  "mcpServers": {
    "noterm": { "command": "/path/to/noterm-mcp" }
  }
}
```

MCP 服务器是瘦客户端：全部状态都在运行中的 NoTerm 应用里，Agent 看到的就是你看到的。Agent 的操作会在动态时间线里归因为 `MCP`。

安全：API 只绑定 `127.0.0.1`，要求持有令牌（设置页展示），并拒绝跨站请求。

## 开发

技术栈：Tauri 2 + Rust + TypeScript + Vue 3 + Vite + Pinia + Tailwind CSS v4。

```bash
pnpm install          # 安装前端依赖
pnpm tauri:dev        # 桌面应用开发模式
pnpm check:all        # 提交前门禁：Biome + vue-tsc + cargo check
pnpm lint             # Biome（lint + 格式检查）
pnpm format           # Biome 格式化
pnpm build            # vue-tsc + vite 构建

cargo fmt             # Rust 格式化
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
pnpm test:web         # 前端冒烟测试（vitest）
pnpm test:e2e         # Playwright 端到端（构建 + preview，headless）
```

不碰 UI 做端到端验收：

```bash
NOTERM_SEED_DEMO=1 pnpm tauri:dev   # 注入演示项目并自启
```

可选环境变量：

- `NOTERM_GITHUB_TOKEN` — CLI 工具域名（git 托管工具）用的 GitHub 个人访问令牌。把未认证的 GitHub API 配额（60 次/时，由版本检查与发布摘要共享）提升到 5,000 次/时；追踪较多 git 托管工具时有用。公开仓库无需任何 scope。
- `NOTERM_API_PORT` — 覆盖本地 API 端口（默认 `19858`）。
- `NOTERM_API_TOKEN` — MCP 客户端可从此环境变量读取 API 令牌（优先于落盘的令牌文件）。

### 从源码构建

```bash
# 前置：Rust (stable)、pnpm、Xcode Command Line Tools
pnpm install
pnpm tauri:build        # 产物在 target/release/bundle/ 下的 .app / .dmg
```

本地构建的副本无需任何额外步骤（不会被隔离）。

## 架构

```
crates/noterm-engine/  # 进程引擎：生命周期、日志管道、指标、探活（纯 Rust，不依赖 Tauri）
crates/noterm-server/  # 本地 HTTP/WS API（axum）——面向 Agent 的接口面
crates/noterm-mcp/     # MCP stdio 二进制——HTTP API 之上的瘦客户端
src-tauri/             # Tauri 壳（窗口、托盘、通知、菜单）
src/                   # Vue 3 前端
docs/design/           # UI 设计规范与实现规则
```

应用内的唯一 Engine 实例持有全部状态；HTTP API 与 UI 都是同一事实来源的视图。

## 参与贡献与反馈

欢迎提 issue——附上动态时间线条目（或 CLI 工具行的截图）的缺陷报告最快能复现。开发环境与 PR 清单见 [CONTRIBUTING.md](CONTRIBUTING.md)。安全漏洞请看 [SECURITY.md](SECURITY.md)——请不要为漏洞开公开 issue。

## 变更日志

各版本变更见 [CHANGELOG.md](CHANGELOG.md)。

## 许可证

**MIT OR Apache-2.0** 双协议——二选一即可，全文见 [LICENSE-MIT](LICENSE-MIT) 与 [LICENSE-APACHE](LICENSE-APACHE)。
