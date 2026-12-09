# Product

<!-- impeccable:product-schema 1 -->

## Platform

web

## Users

- **AI Agents (Claude Code, Cursor, Codex, and other coding agents)**: Start local dev servers on the user's machine and need structured interfaces (HTTP API / WebSocket / MCP Server) to register, control, and query service state instead of running ad-hoc `ps` / `lsof` commands in a shell. The Agent interface is the product's first-class persona; the UI is the human's window into what Agents are doing.
- **Non-technical vibe coders**: Build software with AI while knowing nothing about the command line — the terminal isn't merely high friction, it is unusable. They need to tell at a glance whether their app is alive and open it in one click, with zero terminal exposure.
- **Power users / professional developers**: Run multiple local services concurrently (frontend, backend, database, AI tools) and want control over ports, PIDs, commands, logs, and resource usage without repeating `lsof` or digging through shell history. They want the same thing as beginners — dual density on a single card serves both audiences without compromise.
- **Team tech leads (secondary)**: Standardize local development setups for new teammates via portable configuration import/export.

## Product Purpose

NoTerm (`noterm.run`) is a free, open-source macOS desktop **local service control panel** for the AI-coding era: it makes local services started by AI Agents visible and controllable to humans, and lets people who don't use the terminal run, inspect, and open apps on their own machine. Core premise: the single shared view between humans and Agents of whether local services are alive and how to access them. Success is measured by open-source adoption (GitHub stars, active installations), ecosystem integration (listed as a recommended MCP Server by coding Agents), community health, and retention — explicitly no revenue gates, no paywalls, and no unnecessary telemetry.

## Positioning

A desktop "local service state hub" serving both humans and Agents. A combination adjacent products do not replicate: (1) **AI-Agent-native read/write** — HTTP API + WebSocket + MCP are P0 first-class surfaces so any Agent can query, start, and stop services with structured feedback; (2) **Cross-tool aggregation** — services started by any Agent or manually all appear and stay manageable in one place, independent of any IDE or Agent vendor; (3) **Zero-terminal visual management** — not a "simpler terminal", but a default experience with no terminal traces at all. Explicitly **not**: a terminal replacement (iTerm/Warp), a server ops supervisor (PM2/systemd), or a "prettier process manager". Being open-source, free, and data-local is a trust mechanism, not a monetization funnel.

## Operating Context

- Developers work on macOS with AI coding tools; Agents start dev servers, databases, or local model servers. NoTerm stays resident as a desktop app (closing the window hides it to the menu bar); humans observe and control via the panel while Agents read/write the exact same resident engine state through HTTP/WS/MCP (single source of truth).
- Shipped core capabilities include the local HTTP/WS API + `noterm-mcp` stdio thin client, dual-entry project creation (drag folder / manual form), two-channel access URL detection (log parsing + `lsof` port fallback without overwriting manual URLs), crash auto-restart with circuit breaking (5 rapid crashes), native notifications, process-tree resource metrics, tag grouping, batch start/stop, menu bar tray controls, native context menus, standalone settings window (language, network proxy, MCP token/snippets), and CLI tools/Agents inventory & updates.

## Capabilities and Constraints

- **macOS 13+ only** for MVP (Windows/Linux are explicitly out of scope); Tauri 2 + Rust (`noterm-engine` pure Rust crate with zero Tauri dependency) + Vue 3 + Pinia + Tailwind CSS v4. `noterm-mcp` must stay a thin client talking only to the resident engine over the local HTTP API — never maintain two disconnected process managers.
- **Decoupled launch vs. access modeling**: Users care about how to open a service, not what command starts it; start command and access URL are independent fields (including explicit `No UI` headless services).
- **Dual density on one card**: Cards always display human-readable status plus key facts (port / path / uptime), while Detail expands full PID, command, logs, and resource tree — one data model, never two parallel UIs.
- **Descriptive human-readable status**: Status copy describes state only (Running / Failed to start / Starting), avoiding raw strings like `running · pid 48213` and unclickable instructional prompts.
- **Local HTTP API security surface**: Binding to `127.0.0.1` alone is not enough — enforce `Origin`/`Referer` checks against cross-site requests and require auth tokens in the `x-noterm-token` header only (never URL query parameters or cookies).
- **License**: Dual-licensed under **MIT OR Apache-2.0**.
- **Open governance questions** (do not finalize unilaterally): contributor governance/CLA, stack-detection source boundaries, and long-term non-commercial sustainability.

## Brand Commitments

- Name: **NoTerm**; domain: **noterm.run** (`no term(inal) + .run`); slogan: **"No terminal. Just run."**
- Code, repository docs, and default UI locale are English, with bilingual Chinese (`zh`) UI support and a Chinese README (`README.zh-CN.md`).
- Open-source, free, and zero data collection are public trust commitments and must never be violated in releases or messaging.

## Evidence on Hand

- In-repo: runnable Tauri + Vue desktop app (`pnpm tauri:dev`; `NOTERM_SEED_DEMO=1` seeds a demo service for verification), unit/integration tests, and Playwright E2E + visual regression baselines.
- No fabricated user metrics, testimonials, press quotes, or case studies — never invent them in future work.

## Product Principles

1. **AI Agent interface is the first-class persona**: HTTP/WS/MCP parity is never secondary to the UI; every feature starts with "can Agents use this?"
2. **Everything centers on the shared "alive + how to access" view**: Keep scope tight and avoid feature sprawl into a generic developer swiss-army knife.
3. **Dual density, one surface**: Essential facts live on the card; full internals unfold in Detail using the same data model.
4. **Plain language first**: Status and copy serve users who never touch a terminal — descriptive, concise, and free of raw jargon.
5. **Trust first**: Local-first, open-source, free, and zero telemetry — a tool entrusted with starting and stopping local processes earns trust first.

## Accessibility & Inclusion

- Primary inclusion goal: allow users unfamiliar with the command line to operate local services independently with zero terminal friction.
- Bilingual UI: English (`en`) is the default locale, with full Chinese (`zh`) coverage switchable in Settings and persisted across restarts.
- No formal WCAG conformance tier is currently mandated.
