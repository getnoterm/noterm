# Security Policy

## Supported versions

Only the latest tagged release receives security fixes. NoTerm is pre-1.0; minor releases (0.x) may change data formats between versions — see the disclaimer in [CHANGELOG.md](CHANGELOG.md).

## Reporting a vulnerability

Please use GitHub's **private vulnerability reporting** (Security tab → Report a vulnerability) instead of opening a public issue. Include a reproduction and, if possible, the affected commit or release tag. You'll get an acknowledgment within a week.

## Scope

NoTerm exposes three local surfaces — all of them are in scope:

- **Local HTTP/WS API** — binds to `127.0.0.1` only, requires a bearer token, rejects cross-site requests. Of interest: anything that lets a web page (CSRF/DNS-rebinding) or another local user reach it without the token.
- **MCP server (`noterm-mcp`)** — stdio binary spawned by AI agents; holds the token in its config. Of interest: token leakage paths, prompt-injection → destructive action chains (actions are GUI-only by design and attributed in the timeline).
- **CLI tool actions** — update/uninstall/delete are GUI-only by design (no MCP/HTTP write path). Of interest: any way for agent-controlled content (logs, package names, tool output) to trigger an action.

Out of scope: the user's machine already being compromised, and social engineering of the human.

## Design notes

The threat model assumes the agent is semi-trusted: actions that mutate the system (start/stop/update/uninstall/delete) have **no agent-facing write path** — only the GUI can trigger them, and every action is attributed in the activity timeline. The token never appears in URLs or logs. Proxies never intercept loopback traffic.
