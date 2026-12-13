# Changelog

All notable user-facing changes to NoTerm are documented here. The format
follows [Keep a Changelog](https://keepachangelog.com/en/1.1.0/), and the
project adheres to [Semantic Versioning](https://semver.org/).

## [Unreleased]

## [0.9.7] — 2026-12-13

### Added

- **Homebrew install** — `brew install --cask wunamesst/tap/noterm`, upgraded
  with `brew upgrade --cask noterm`; the GitHub Releases `.dmg` stays
  available as before

### Fixed

- **First launch no longer needs a Terminal command** — the macOS app bundle
  is now fully ad-hoc signed. Builds up to 0.9.6 carried only the linker's
  signature, so Gatekeeper reported a downloaded copy as *damaged* and left
  `xattr` as the only way in. macOS now treats it as an ordinary un-notarized
  app: dismiss the dialog and click **Open Anyway** in System Settings →
  Privacy & Security. Notarization still waits on an Apple Developer ID, so
  the dialog itself remains.

## [0.9.6] — 2026-12-09

### Security

- **Dependency updates clearing the fixable Dependabot advisories**:
  - `cookie` 0.18.2 → 0.18.3 (pulled in by Tauri and linked into the app
    binary; private cookie nonces could repeat in processes that fork)
  - dev tooling: `ws` 8.23.1 (happy-dom test environment), `glob` 14.0.8 and
    `minimatch` 11.0.11 through the pnpm security floors (test-only chains,
    never bundled)
  - `glib` stays open by ruling: pinned by tauri's `gtk ^0.18` constraint,
    never linked into macOS bundles

### Added

- **Sidebar: "Running" view** — a live-state filter between All projects
  and the grouping filters that shows only running (and starting)
  projects. Its count is live on the same predicate as the status bar;
  while anything runs the entry's play icon and count take the accent as
  a solid badge, and at zero the entry reads like every other one. A
  Running view that empties live (the last running project stops) names
  itself and offers a one-click exit instead of the search dead end, and
  turning on "errors only" from it leaves the view (a project is never
  both running and failed).
- **Sidebar sections** — Tags and Stacks get their own labeled sections
  behind hairline dividers instead of running on directly under the
  Projects group.

### Changed

- **English is the default UI language** on first launch; Chinese remains
  available in Settings. Unknown locale values, the tray menu and
  notifications now fall back to English, and engine status labels,
  attribution evidence and error messages are English.
- **English-first repository** — code comments, tests, dev logs, agent
  instructions and design docs are written in English; UI copy stays
  bilingual via `src/lib/i18n.ts`.

### Removed

- Archived HTML mockups and superseded design and research notes are no
  longer tracked in the repository (they live in the maintainer's
  knowledge base); `docs/design/` keeps the design spec and the UI rules.

### Fixed

- **The app bundle states the real minimum system version**: the bundle
  metadata (`LSMinimumSystemVersion`) and the app binary's deployment target
  say macOS 13, matching the documented requirement — previously the bundle
  claimed 10.13 while the binary targeted 11.0.

## [0.9.5] — 2026-12-06

### Security

- **Dependency updates clearing all fixable Dependabot advisories**:
  - rustls 0.23.45 → 0.23.46 (the reqwest TLS stack — the one alert family
    that ships in the binary; four low/medium advisories)
  - dev tooling: vite 8.2.4, vitest 4.1.12 (fixes the `@vitest/mocker`
    advisory window), happy-dom 21.0.4 (four advisories incl. two highs;
    test environment only, never bundled)
  - glob ≥ 14.0.2 / minimatch ≥ 11.0.1 floored via pnpm overrides for the
    dev-only `@vue/test-utils → js-beautify` chain, whose upstream pins
    the old majors; the flagged code paths never run under @vue/test-utils
  - glib < 0.20 remains open by ruling: pinned by tauri's `gtk ^0.18`
    constraint, never linked into macOS bundles

## [0.9.4] — 2026-10-31

### Fixed

- **CLI tool updates no longer time out at 3 minutes** (now 30): brew
  pays an auto-update pass before the first byte and cask-class
  artifacts reach GB scale (e.g. the Flutter SDK), so a 3-minute
  wall clock killed updates mid-download with no error tail — the
  update just stopped at "Fetching". Uninstalls keep the 3-minute cap
  (they only remove files).
- **No more phantom "update available" from a repository's tag list**:
  when a tool's version is looked up on GitHub and the releases API is
  unavailable (anonymous rate limit, common behind a shared proxy), the
  tag-list fallback now only accepts tags that belong to the repository
  itself (`v1.2.3`, `release-1.2`, or a prefix naming the repo). A
  monorepo's sibling tags (`artifact-runtime-v2.4.0` next to codex's
  `rust-v0.165.0`) used to surface as the tool's latest version, so an
  up-to-date tool kept showing an update it could never install. The
  releases-API failure and the fallback are now logged with their cause.
- **Custom update commands are checked before they run**: a command whose
  program is not on the app's PATH now fails up front naming the program
  — and, when the binary exists elsewhere (typically a previous Node
  version's global bin after an nvm switch), its location — instead of
  the bare "update failed" from a `command not found` exit.
- **The update-all result row is no longer a dead end**: a partial result
  offers "Retry failed" (just the failed subset, no second confirmation)
  and both result rows can be dismissed; a failure fixed through the
  row's own update button drops off the result line by itself. Failure
  reasons on the row are now the localized engine errors rather than a
  generic "update failed".
- **Empty tool views no longer render as `matching ""`**: an empty search
  shows a per-view statement — "Nothing to update" for the Updatable
  view, "No tools in this view" for the rest; only a real search quotes
  the query.

### Changed

- **Project detail: "Show process tree" became a toggle switch** (macOS
  System Settings style — label left, switch right, the whole row toggles);
  the label no longer swaps between show/hide since the switch carries the
  state.
- **Tool detail: a manual check/update command is now editable whenever it
  exists** — previously the editor was hidden for tools with a default
  package-manager channel, so a stale manual command (configured before
  the tool was recognized) silently shadowed the default channel with no
  way to clear it from the UI.
- **Project detail: "Edit config" moved into the header action row** (always
  available regardless of service state); the duplicate entries in the ⋯
  menu and the Configuration card header were removed — dogfood feedback:
  a frequent action buried in overflow corners was hard to find, and three
  entries for one action is two too many.
- **Project detail: right-click anywhere opens a context menu** aggregating
  the page's actions (open/start/stop/restart, logs tab, terminal, Finder,
  edit, delete); item availability mirrors the header action row's state,
  and editable fields keep the system copy/paste menu.
- **Card/list context menu: added "Reveal in Finder"** alongside open in
  terminal.
- **Project detail title is now selectable** (copy = select + ⌘C, same as
  other value rows); card titles stay non-selectable to preserve
  click-to-open.
- **License settled: dual MIT OR Apache-2.0** (replacing the provisional
  "MIT, may change"). MIT keeps adoption maximal; Apache-2.0 adds the patent
  grant and patent-retaliation clause — with a local HTTP API, an MCP server
  and proxy settings that may end up on enterprise procurement lists, patents
  are the standard legal question. Pick whichever license suits you; the
  maintainer carries no explanation burden. Full texts in `LICENSE-MIT` /
  `LICENSE-APACHE`; `scripts/check-license.sh` and the CI `license-guard` job
  keep the SPDX expression and the license files from drifting apart.
- **English-first for open-source readiness**: MCP tool descriptions and
  server instructions, HTTP API error messages and engine log strings are now
  English (agent-facing surfaces follow the lingua franca of AI agents);
  GUI-facing errors that previously leaked Chinese into the English interface
  (CLI actions, terminal integration, settings validation) moved to the
  structured error-code channel and render per interface language; system
  notifications now follow the app language. Code comments and test names
  across the codebase were rewritten in English.

## [0.9.3] — 2026-10-19

### Changed

- Settings window "Terminal" icon switched to the plain Terminal glyph from
  the design prototype (was a boxed variant).
- Security dependency bumps: vue 3.5.44 (also clears the
  @vue/server-renderer XSS advisory) and source-map-js 1.2.2 (build tooling) —
  resolving two high-severity Dependabot alerts.

### Documentation

- README overhaul: CI / Release / Platform / License badges; install guidance
  restructured as a user journey (download → drag to Applications → first-run
  Gatekeeper allowance, with a remedy for each interception mode), building
  from source demoted to an alternative; new SECURITY.md and CONTRIBUTING.md;
  three fresh screenshots (current UI, English interface, demo-safe data);
  factual fixes (MCP tool names gained their `noterm_` prefix, the agent
  roster claim narrowed to what is actually probed, and the platform wording
  now reads "Windows/Linux not yet supported; planned for later versions").

## [0.9.2] — 2026-10-16

### Added

- **Proxy settings (Settings → Network)**: a three-state network path —
  **Auto** (default; replicates the terminal environment: shell proxy
  variables first, then the macOS system proxy translated into child-process
  environment variables, direct connection otherwise) / **Direct** /
  **Custom** (manual http(s)/socks5 address with a test-connection button).
  Applies to CLI-tool update/uninstall actions (npm/brew/cargo/pnpm/bun/npx
  and the git ls-remote version fallback) and version-check requests
  (npm registry / crates.io / formulae.brew.sh / GitHub). Fixes the split
  where GUI processes inherit launchd's clean environment and proxy users saw
  "3 seconds in the terminal, 3-minute timeout in the app". Environment
  probing is cached for 30 seconds so mid-session proxy toggles are picked
  up; credentials embedded in proxy URLs are masked in display and error
  copy.
- **Network section enhancements** (per the settings-native.html prototype):
  **source transparency** (Auto mode lists what the shell environment and the
  macOS system proxy each contributed); **bypass list** (visual no_proxy
  editing — Enter adds, Backspace removes the last entry, loopback is always
  bypassed); a **pass proxy to services** toggle (login shells never see
  .zshrc-injected proxy variables; enabling it puts service processes on the
  same network path as the terminal, with per-service environment taking
  precedence), plus an inline "restart N services" batch action after
  changes.
- **Settings window native-materials restyle**: System-Settings-style
  sidebar (colored rounded-square icons, selection filled with the system
  accent color), content-area header toolbar with a hairline on scroll,
  native grouped forms (white rounded groups, label-left/control-right rows,
  section titles outside groups, captions below), native pop-up buttons and
  push-button language; window widened to 720pt.

## [0.9.1] — 2026-10-14

### Added

- **Same-lane serialization for upgrades**: update/uninstall actions queue
  per package-manager family (one lane each for the npm family, Homebrew and
  Cargo), preventing concurrent installs from trampling each other's
  half-updated global directories (the same-family risk behind the codex
  disappearing incident). A failed action does not block the queue.
- **Update all**: a batch entry at the top of the "Updatable" and "Agents"
  views (appears with ≥2 updatable tools), updating only what the current
  view shows; after a native confirmation dialog, items run serially with a
  result row aggregating each from → to, and failures keep their previous
  version for individual retry.
- **Agent missing state**: when a roster agent's home-directory config still
  exists but its binary is gone, the entry stays in the inventory flagged
  "CLI not found" (login state and MCP mounts keep rendering; reinstalling
  restores it automatically). Missing entries expose no actions.

### Changed

- Confirmation dialogs fully switched to **native macOS dialogs** (uninstall
  / move to Trash / stop all / update all), with scene-appropriate icons
  (irreversible = error, recoverable/reversible = warning, batch update =
  info); the in-app custom confirm component is retired.

## [0.9.0] — pending release

First public pre-release (1.0 candidate).

> **0.x disclaimer**: 0.9.x is a pre-release; config and data formats (projects /
> cli-cache / cli-user under `~/Library/Application Support/run.noterm.desktop/`)
> **may change incompatibly** during 0.x. Back that directory up before upgrading
> across versions; downgrades are not guaranteed to read newer formats. Regular
> compatibility commitments start at 1.0.0.

### Added

- **Projects domain (local-service control panel)**: plain-language status
  cards (running / starting / stopped / failed to start), start/stop/restart
  plus batch variants, access-URL auto-detection (log learning with port
  probing as fallback; manual entries are never overwritten), crash
  auto-restart (backoff + consecutive-crash circuit breaker), live health
  (HTTP probing, CPU intensity band, process-tree memory, per-process
  detail), an activity timeline attributing actions to GUI / API / MCP /
  system, tags and search, system notifications, and a persistent menu-bar
  tray.
- **Tools domain (CLI tool / agent management)**: full-disk scanning
  (npm / Homebrew / cargo / pipx / go / standalone installs), version and
  updatable-state tracking, one-click update/uninstall (standalone-tool
  deletion goes through the Trash and is undoable); registry-less tools can
  bind a git repository or custom check/upgrade commands; a built-in agent
  roster auto-identifies ~20 agents (Claude Code, Codex, Gemini CLI,
  opencode, …) including login-state and MCP-mount detection; install
  attribution (who installed it, including agent reports and after-the-fact
  forensics) and project↔tool cross-indexing.
- **AI agent interface (first-class)**: local HTTP API + WebSocket
  (127.0.0.1 only, token via custom header, cross-site requests rejected)
  and an MCP server (`noterm-mcp`, a thin client with 11 tools: list /
  create / update / start / stop / restart / status / logs / url / cli_list
  / cli_report_install). noterm-mcp ships with the dmg and is installed to a
  stable path at app startup
  (`~/Library/Application Support/run.noterm.desktop/bin/noterm-mcp`,
  stable across app updates); the settings window offers per-agent MCP
  config snippets.
- **Standalone settings window** (⌘,): language (Chinese / English with
  instant cross-window sync), default terminal, MCP connection info and
  per-agent config snippets.
- Inventory keyboard operation (arrow keys / ⌘A / Enter, Finder-style
  multi-select), context menus, card/list dual views, light/dark themes, and
  accessibility adaptation (reduce transparency / reduce motion).

### Engineering & security

- Version checks prefer the npm channel: latest-version queries for roster
  agents (including standalone / brew / curl install forms) go through the
  npm registry (anonymous, immune to GitHub API rate limits, mirrorable via
  `NOTERM_NPM_REGISTRY`); GitHub releases/tags remain the fallback for tools
  without an npm package (go install etc.). Version-history timelines are
  kept; per-release summaries were removed.
- Ad-hoc signed distribution (no Apple Developer ID; see the README's
  Gatekeeper notes for first launch). Local builds are unaffected.
- Release discipline: a single source of truth (the workspace `Cargo.toml`)
  plus a CI tag/version-consistency gate, preventing tag-vs-app-version
  drift from producing ghost updates.
- Test system: unit tests (Vitest / cargo test) and Playwright e2e
  (screenshot baselines + parity/contract checks) run in CI.
- Scanning no longer enumerates other apps' data directories (under
  `~/Library/Application Support`, `~/Library/Containers`,
  `~/Library/Group Containers`) — macOS 15+'s "App Data" privacy gating
  prompts on every such read (the Laravel Herd case); CLIs integrated into
  host apps are therefore excluded, while normal CLI directories such as
  `~/Library/pnpm` are unaffected.
- Structured failure reasons and command error codes: engine state carries a
  closed set of `fail_reason` codes (port in use / missing dependency /
  command not found / path problems / permissions / crash-loop give-up …)
  and command-layer errors carry machine codes — all interface copy renders
  per interface language, eliminating mixed Chinese/English output under
  the English UI; the HTTP/MCP agent channel stays plain-language.
- Project detail and add/edit dialogs rebuilt per the detail-optimization /
  add-edit-project prototypes: two-column detail cards (left: runtime /
  config with inline command & note editing and a restart-policy dropdown /
  activity timeline; right: access health & resources — probe band, 60s
  charts, per-process memory, collapsible process tree; the timeline moved
  to the left column rather than the prototype's full-width band), a
  composite "running × reachable" status pill in the header, the access URL
  promoted to the primary link, and a status-driven primary action button
  (reachable → Open / unresponsive → Restart / stopped → Start); dialog
  fields rearranged (path first + command shortcuts + access-mode segmented
  control + a "More options" collapse + an environment-variable row editor
  with masked sensitive values and whole-.env paste import).
- Detail second pass: Info/Logs tabs and Reveal/edit moved into the TitleBar
  (⋯ menu gains Reveal), the header action row keeps only object-level
  actions (Stop before Restart); paths truncate mid-segment (~ abbreviation
  + final project-name segment intact); Resources shows CPU/memory as
  big-number rows with their own 60s charts (CPU with peak markers);
  inline-editing unified (hand cursor, no edit icon, click value = edit);
  the auto-restart dropdown gained an affordance; access mode gained a third
  "No UI" tier (`no_ui` end to end: the engine neither learns nor probes
  access URLs, cards and detail hide "Open"; auto tier keeps the
  `url_auto` tracking semantics for learned URLs); inactive dialog input
  backgrounds stepped down.
- Detail third pass: value-row interaction language unified (copy / edit
  share the same hover pill and trailing glyph; editable pill geometry =
  input geometry with three-state text alignment); TitleBar tabs reuse
  SegGroup (slider motion shared with all segmented controls); primary
  action button icon-text spacing fixed ("Open" keeps the ExternalLink
  icon — Globe collided with the settings language icon); "crash
  auto-restart" simplified to "auto-restart"; also fixed a missing import
  that silently blanked the log-filter SegGroup.
- Full-surface UI audit (14 screens, light and dark, screenshot + DOM):
  fixed dark-mode focused inputs rendering white (all `bg-white`/`#fff`
  moved into the new `--nt-field-focus` token — a pure white field washes
  near-white text invisible in dark mode; e2e gained a dark-semantics
  contract to lock the regression); activity-card dates/times follow the
  interface language (previously hardcoded zh-CN); the dialog "More
  options" group wrongly expanded with no tags/vars; /alpha modifiers on
  variable-based tokens (color-mix breaks macOS 13 compatibility) and
  hardcoded rgba replaced with semantic variables; inline-edit borders
  aligned to the 0.5px hairline spec; detail rows and card shells extracted
  into `.drow`/`.dcard` component classes; unreferenced DetailLiveRail
  removed; design docs (UI-RULES / AGENTS.md) synced with the new detail
  model.
- Value-row copy retired in favor of mouse text selection: the two hover
  languages (editable pill vs one-click copy) could not be unified, so the
  `CopyValue` component and trailing copy icons were removed; detail
  surfaces (project / tool) enable `select-text` selection with a globally
  unified subdued selection color; value-row hover now signals only
  "editable" (command / note); the resources-panel "common commands" rows
  keep click-to-select-copy as an explicit action. No separator line pressed
  under card headers (matching the prototype's `.ch+.row` rule);
  activity-card times switched to 24-hour format with a regression test
  (the en locale's 12-hour PM suffix overflowed the 38px time column and
  collided with the source badge).
- Inline editing narrowed: **command inline-editing retired** (same policy
  as path — a typo in a redefine field breaks startup, so it goes through
  the dialog); quick edits are now note (click to edit) and auto-restart
  (dropdown) only; the auto-restart and settings-terminal dropdowns use the
  **System-Settings style** (shared `.nt-select`): borderless at rest,
  twin arrows in a right-side gray pill, whole-control gray hover, system
  menu on open with no blue focus ring; the environment-variable empty
  state no longer offers an "add variable" link (value rows carry no
  actions; editing goes through the card header into the dialog); the
  access-health card's caption block drops to its own line and wraps
  instead of truncating.
- npx-cache-form tools gained an update action (`npx -y <pkg>@latest`
  refreshes the cache; scanning picks up the newest cache directory) —
  previously a new version could be detected but not updated; uninstall
  stays unavailable (cache cleanup belongs to `npm cache clean`).

[0.9.0]: https://github.com/getnoterm/noterm/releases/tag/v0.9.0
