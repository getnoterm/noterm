# NoTerm

[![CI](https://github.com/getnoterm/noterm/actions/workflows/ci.yml/badge.svg)](https://github.com/getnoterm/noterm/actions/workflows/ci.yml)
[![Release](https://img.shields.io/github/v/release/getnoterm/noterm)](https://github.com/getnoterm/noterm/releases)
[![Platform](https://img.shields.io/badge/platform-macOS%2013%2B-black)](https://github.com/getnoterm/noterm/releases)
[![License: MIT OR Apache-2.0](https://img.shields.io/badge/license-MIT%20OR%20Apache--2.0-blue.svg)](LICENSE-MIT)

**No terminal, just run.** A local-service control panel for the AI-coding era (macOS).

English | [简体中文](README.zh-CN.md)

AI agents start local servers all day — dev servers, tunnels, workers — and those services are invisible to humans. NoTerm gives you (and your agents) a single, shared source of truth for **whether a local service is alive and how to open it**. It is not a terminal replacement, and not a server-ops tool. It watches the services on *your* machine.

It is **agent-first**: an MCP server lets Claude Code, Codex and other agents see and drive everything you see — see [MCP integration](#mcp-integration-for-ai-agents).

| If you know… | NoTerm is… |
|---|---|
| htop / Activity Monitor | …built around "is it alive and how do I open it", not process tables |
| Docker Desktop | …for *every* local service your agents start, not just containers — and agents can act on it (11 MCP tools) |

![NoTerm — project gallery](docs/assets/screenshot-gallery.png)

## Install

```bash
brew install --cask wunamesst/tap/noterm
```

Or download the latest `.dmg` from [GitHub Releases](https://github.com/getnoterm/noterm/releases) and drag NoTerm into Applications.

> NoTerm requires macOS 13+ on Apple Silicon. Windows/Linux support is planned for a future release.

<details>
<summary><strong>macOS blocks the first launch?</strong> Open it from System Settings — no Terminal needed</summary>

<br>

NoTerm is a free open-source app. It is **ad-hoc signed** — there is no paid Apple Developer ID, so downloads are not notarized — and macOS therefore refuses to open a downloaded or Homebrew-installed copy on first launch, offering to move it to the Trash.

Leave that dialog without choosing *Move to Trash*, then open **System Settings → Privacy & Security** and click **Open Anyway**.

Builds up to 0.9.6 were not fully signed, so macOS called them *damaged* and offered no *Open Anyway*. Updating fixes that; if you have to stay on one of those builds, run `xattr -cr /Applications/NoTerm.app` in Terminal once instead.

The bundled MCP component (`noterm-mcp`) is written out by the app itself and carries no quarantine attribute, so agents can exec it with no extra Gatekeeper steps.

</details>

> **Pre-1.0 data note:** everything NoTerm stores lives under `~/Library/Application Support/run.noterm.desktop/`. Until 1.0, upgrades may change on-disk formats — back that folder up before crossing versions (downgrades are not guaranteed to read newer data).

## Features

- **Human-readable status** — every project is a card with a plain-language state (running / starting / stopped / failed), port, path and uptime. Details stay one click away, not in your face.
- **CLI tool manager** — scans installed CLI tools across npm / Homebrew / cargo / pipx / go / standalone installs, shows versions and update availability, updates or uninstalls in one click. Tools without a registry can be tracked by their git repo or custom check/update commands. Recognizes ~20 known coding agents (Claude Code, Codex, Gemini CLI, opencode…) — for Claude Code, Codex and Gemini CLI it can additionally introspect login state and MCP mounts — and attributes installs ("installed by Codex"), cross-indexing which projects use which tools.
- **Live health check** — the detail page watches each service in real time: HTTP probe of the access URL (status code, latency, recent history), a CPU load strip with its 2-minute peak, process-tree memory, and per-process CPU/memory breakdown.
- **Activity timeline** — every action is attributed to its actor (GUI / API / MCP / system): starts, stops, restarts, crashes, auto-learned URLs, adopted processes (running servers NoTerm found on disk and took over). Who did what, at a glance.
- **Start, stop, restart** — from the card, the detail page, the menu bar tray, or batch start/stop-all.
- **Automatic URL detection** — NoTerm reads service logs to learn the URL (and falls back to port probing); URLs you set by hand are never overwritten.
- **Crash auto-restart** — opt-in per project: never / on failure / always, with backoff and a circuit breaker after repeated crashes.
- **Manifest detection** — point NoTerm at a folder and it infers the start command (`package.json` with pnpm/yarn/bun lockfiles, `Cargo.toml`, Docker Compose, Python entry points) plus the tech stack and locked versions (`.nvmrc`, `engines.node`, `rust-toolchain`, `requires-python`, `.python-version`).
- **Live logs** — a floating log panel and per-project log view with search; ANSI codes are stripped automatically.
- **Menu bar tray** — aggregated running count and per-project start/stop/open without switching windows. Closing the window keeps NoTerm in the Dock and the tray; services keep running.
- **Tags & search** — group projects with tags, filter by name/command/path/tag.
- **Proxy-aware networking** — route CLI tool updates and version checks through your proxy: Auto (mirrors the terminal environment, including the macOS system proxy), Direct, or Custom with a live connection test; a bypass list; and an opt-in switch to pass proxy env vars to services you start.
- **System notifications** — get notified when a service crashes or recovers.
- **Native, accessible** — vibrancy and flat native layout, honors the system *Reduce Transparency* and *Reduce Motion* accessibility settings.
- **Built for agents first** — the AI-agent interface is a first-class citizen, not an afterthought (see below).

![NoTerm — detail page with live health check](docs/assets/screenshot-detail.png)

![NoTerm — CLI tools view with update availability](docs/assets/screenshot-cli-tools.png)

## MCP integration (for AI agents)

NoTerm ships an MCP server (`noterm-mcp`) that talks to the app over a local HTTP API. Your agent gets 11 tools: `noterm_list`, `noterm_create`, `noterm_update`, `noterm_start`, `noterm_stop`, `noterm_restart`, `noterm_status`, `noterm_logs`, `noterm_url`, `noterm_cli_list`, `noterm_cli_report_install`.

Open **Settings (⌘, — its own window)** to get the port, the access token, and a ready-to-paste snippet. The `noterm-mcp` path in your snippet is copied from Settings — it points to a stable location inside the app-data directory (`~/Library/Application Support/run.noterm.desktop/bin/noterm-mcp`) that survives app updates, so agent configs keep working.

**Claude Code (CLI)**

```bash
claude mcp add noterm -- /path/to/noterm-mcp
```

**Codex (`~/.codex/config.toml`)**

```toml
[mcp_servers.noterm]
command = "/path/to/noterm-mcp"
```

**Cursor / ZCode / any MCP client (`mcp.json`)**

```json
{
  "mcpServers": {
    "noterm": { "command": "/path/to/noterm-mcp" }
  }
}
```

The MCP server is a thin client: all state lives in the running NoTerm app, so what the agent sees is exactly what you see. Actions taken by the agent are attributed to `MCP` in the activity timeline.

Security: the API binds to `127.0.0.1` only, requires a bearer token (shown in Settings), and rejects cross-site requests.

## Development

Tech stack: Tauri 2 + Rust + TypeScript + Vue 3 + Vite + Pinia + Tailwind CSS v4.

```bash
pnpm install          # frontend deps
pnpm tauri:dev        # run the desktop app in dev mode
pnpm check:all        # pre-commit gate: Biome + vue-tsc + cargo check
pnpm lint             # Biome (lint + format check)
pnpm format           # Biome formatting
pnpm build            # vue-tsc + vite build

cargo fmt             # Rust formatting
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
pnpm test:web         # frontend smoke tests (vitest)
pnpm test:e2e         # Playwright end-to-end (builds + preview, headless)
```

Handy for end-to-end checks without touching the UI:

```bash
NOTERM_SEED_DEMO=1 pnpm tauri:dev   # seed a demo project and auto-start it
```

Optional environment variables:

- `NOTERM_GITHUB_TOKEN` — a GitHub personal access token for the CLI tools
  domain. Raises the unauthenticated GitHub API quota (60 req/h, shared by
  version checks and release-note summaries) to 5,000 req/h; useful when you
  track many git-hosted tools. No scopes required for public repos.
- `NOTERM_API_PORT` — override the local API port (default `19858`).
- `NOTERM_API_TOKEN` — MCP clients can read the API token from this variable instead of the on-disk token file (takes precedence).

### Build from source

```bash
# prerequisites: Rust (stable), pnpm, Xcode Command Line Tools
pnpm install
pnpm tauri:build        # produces .app / .dmg under target/release/bundle/
```

Locally built copies run without any extra steps (nothing is quarantined).

## Architecture

```
crates/noterm-engine/  # process engine: lifecycle, log pipeline, metrics, probes (pure Rust, no Tauri)
crates/noterm-server/  # local HTTP/WS API (axum) — the agent-facing surface
crates/noterm-mcp/     # MCP stdio binary — thin client over the HTTP API
src-tauri/             # Tauri shell (window, tray, notifications, menus)
src/                   # Vue 3 frontend
docs/design/           # UI design spec and implementation rules
```

One engine instance inside the app owns all state; the HTTP API and the UI are views over the same source of truth.

## Contributing & feedback

Issues are welcome — bug reports that include the activity-timeline entry (or a screenshot of the CLI tool row) are the fastest to reproduce. See [CONTRIBUTING.md](CONTRIBUTING.md) for the dev setup and PR checklist. Security vulnerabilities: see [SECURITY.md](SECURITY.md) — please don't open public issues for them.

## Changelog

Release notes and per-version changes live in [CHANGELOG.md](CHANGELOG.md).

## License

Dual-licensed under **MIT OR Apache-2.0** — pick whichever suits you; full texts in [LICENSE-MIT](LICENSE-MIT) and [LICENSE-APACHE](LICENSE-APACHE).
