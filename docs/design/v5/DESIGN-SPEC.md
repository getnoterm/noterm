# Design spec — macOS-native process manager UI

Read this file before generating or editing any screen in this app. Reuse the tokens and patterns below exactly — do not invent new values for things already defined here.

## 1. Design goal

The app should read as a native macOS utility (think Finder / Activity Monitor / Xcode), not a web dashboard. Concretely this means:
- No black-filled segmented controls or SaaS-style colored pill badges used as generic decoration.
- No pure-circle buttons in toolbars or lists (reserve circles for avatars only).
- Window chrome (traffic lights, toolbar, vibrancy) follows platform: native on macOS via Tauri, custom-drawn Fluent-style controls on Windows. Content layout below the toolbar is shared across platforms.
- All color, spacing, radius, and type values come from the token table below — never hardcode a one-off hex or px value in a new component.

## 2. Color tokens

Defined as CSS custom properties on `:root`, with a `prefers-color-scheme: dark` override block. Always implement both.

| Token | Light | Dark | Usage |
|---|---|---|---|
| `--bg-window` | `#f0f0f1` | `#1e1e1e` | Outer app background |
| `--bg-toolbar` / `--bg-sidebar` | `#f6f6f7` | `#262626` | Toolbar, sidebar |
| `--bg-content` | `#fbfbfc` | `#1e1e1e` | Main content pane |
| `--bg-card` / `--bg-panel` | `#ffffff` | `#2c2c2e` | Cards, floating panels |
| `--border` | `rgba(0,0,0,.08)` | `rgba(255,255,255,.08)` | Hairline dividers, 0.5px width |
| `--border-strong` | `rgba(0,0,0,.16)` | `rgba(255,255,255,.16)` | Window edge, hover borders |
| `--text-primary` | `#1d1d1f` | `#f5f5f7` | Titles, primary content |
| `--text-secondary` | `#55555a` | `#c7c7cc` | Body/labels |
| `--text-muted` | `#8e8e93` | `#8e8e93` | Meta text, placeholders |
| `--accent` | `#007aff` | `#0a84ff` | Links, chart strokes, selection highlights — should ideally follow the user's system accent color, not be hardcoded. **Not used for the play/run button** (see §6). |
| `--control-bg` | `#ebebeb` | `rgba(255,255,255,.12)` | Neutral filled control (play/stop button) at rest |
| `--control-bg-hover` | `#e0e0e2` | `rgba(255,255,255,.18)` | Neutral filled control, hover |
| `--control-bg-active` | `rgba(0,122,255,.14)` | `rgba(10,132,255,.22)` | Neutral filled control, pressed — the only moment accent color is allowed to show through |
| `--status-running` | `#34c759` | `#34c759` | Running state |
| `--status-stopped` | `#8e8e93` | `#8e8e93` | Stopped state |

**Rule:** a color always carries meaning (status, stack identity, selection). Never add color purely for decoration or "visual interest."

## 3. Typography

```
font-family: -apple-system, BlinkMacSystemFont, "SF Pro Text", "PingFang SC", "Helvetica Neue", Arial, sans-serif;
font-family (mono): "SF Mono", ui-monospace, Menlo, Consolas, monospace;
```

| Role | Size | Weight |
|---|---|---|
| Page title (`h1`) | 20px | 700 |
| Card title / section label | 13–14px | 600 |
| Body / info values | 13px | 400–500 |
| Secondary meta | 12px | 400 |
| Micro (status, counts, statusbar) | 11px | 400–500 |

Sentence case everywhere. No tracked-out uppercase labels, no `WORD — fragment` chrome, no monospace used decoratively outside of actual code/paths/IDs/commands.

## 4. Spacing & radius

- Spacing scale: `4, 8, 12, 14, 16, 18, 20, 24, 28` px — pick from this list, don't invent in-between values.
- Radius scale (2026-09-30 aligned to the apple-design scale):
  - `--radius-sm: 6px` — small controls (search field, sidebar item, segmented tab)
  - `--radius-md: 8px` — buttons, icon buttons
  - `--radius-lg: 10px` — cards, list group containers
  - `--radius-xl: 12px` — floating panels, menus, tooltips
  - `--radius-2xl: 16px` — modal windows, large sheets
- Borders are hairline: `0.5px solid var(--border)`, not 1px.

## 5. Layout structure (applies to every screen)

```
┌───────────────────────────────────────────┐
│ Toolbar (full width, 52px)                 │  traffic lights · sidebar toggle ·
│                                              │  contextual actions · spacer · search · more
├───────────┬──────────────────────────────────┤
│ Sidebar    │ Content                          │
│ (190px,    │ (cards / detail info,             │
│ collapsible│  scrollable)                      │
│ )          │                                   │
├───────────┴──────────────────────────────────┤
│ Status bar (26px) — counts / state only, no    │
│ actions here                                    │
└───────────────────────────────────────────┘
```

- **Toolbar** spans the full window width, sitting directly under the traffic lights, above both sidebar and content — never split into a separate sidebar header + content header.
- **Toolbar** holds actions only (buttons, search). Never put stats/text-only info here.
- **Status bar** holds state/counts only (e.g. "6 projects · 0 running"). Never put actions here.
- **Sidebar** is for navigation/filtering (categories, groups, stacks) as a list with trailing counts, not a horizontal segmented control. Filter groups form labeled sections (Projects / Tags / Stacks) separated by hairline dividers. Selected state = subtle background tint (`--selected-bg` / `rgba(0,0,0,.06)`), never a solid black or accent fill.

## 6. Component patterns

**Icon button** — 28×28px, transparent, `--radius-sm`, `--text-secondary` icon color, subtle background on hover (`rgba(0,0,0,.06)` light / `rgba(255,255,255,.08)` dark). Used for toolbar actions (add, back, stop, restart, open, more).

**Play/stop button** — 30×30px, `--radius-md`, filled with `--control-bg` (neutral gray), icon in `currentColor`/`--text-primary`, SVG icon (not icon-font glyph — icon fonts can fail to load and disappear silently). This is a single toggle control, not two different buttons: the container color never changes between states — only the icon glyph swaps (triangle for stopped/"can start", rounded square for running/"can stop"). `--control-bg-hover` on hover, `--control-bg-active` (a brief accent tint) on press only. Do not color-code this button by state — the status dot and label next to it already communicate running/stopped, so a color-changing button duplicates that signal and reads as busier than it needs to be.

**Status indicator** — small dot (`6–7px` circle) in `--status-running` / `--status-stopped`, plus text label. Never a solid pill/badge for status in dense list contexts (cards); a pill badge is acceptable on a detail page header where there's more room and it's the single most important piece of state on the page. The one navigation-level solid badge is the sidebar Running entry, whose live count renders as an accent badge — status colors stay out of navigation.

**Stack/tag pill** — only on detail pages or sidebar groupings, not repeated on every card in a dense grid. Each stack (Node.js, Rust, …) has one fixed color, reused consistently everywhere it appears — never reuse a color across two different stacks.

**Segmented tabs (Info/Logs)** — light gray track (`rgba(0,0,0,.05)`), active tab gets a white/`--bg-content` background with a small shadow, not a black fill.

**Info row (detail page)** — fixed-width label column (130px) + value, hairline divider between rows, monospace for machine values (paths, commands, PIDs, ports), sans-serif for human text (notes).

**Floating metrics panel** — `--bg-panel`, `--radius-lg`, contains labeled metrics (CPU/Memory), a thin sparkline (SVG polyline, `--accent` stroke, no fill, no axes/gridlines), and a slim progress track (4px, rounded) for bounded values like memory.

## 7. Explicit anti-patterns (do not do these)

- Black-filled segmented control for filters → use sidebar list instead.
- Circular buttons in toolbars/lists → rounded-rectangle only.
- Same accent color reused for two unrelated tech stacks.
- Saturated, high-contrast pill badges scattered across a dense card grid.
- Icon-only buttons with no accessible label/title attribute.
- Icon-font glyphs for anything functionally important (prefer inline SVG so a failed font load doesn't leave an invisible button).
- Repeating the window title as an in-content heading (the OS title bar already shows it — use `setTitle` natively rather than duplicating "All Projects" as a big heading, if the platform surface allows it).
- Stats/counts inside the toolbar, or actions inside the status bar — keep those two rows single-purpose.
- Coloring an action button by state (e.g. play button turns blue/green when stopped, gray when running) — the status dot/label already carries that meaning; let the icon glyph, not the button color, indicate what the action will do.

## 8. Cross-platform notes (Tauri)

- macOS: native `decorations: true`, `titleBarStyle: Overlay`, `hiddenTitle: true`, traffic-light inset via `tauri-plugin-decorum`/`decoration`, real vibrancy via `window-vibrancy` (`NSVisualEffectMaterial`).
- Windows: `decorations: false`, custom minimize/maximize/close drawn to match Fluent (rectangular hover highlight, not circular), Mica/Acrylic via the platform's compositor APIs instead of `NSVisualEffect`.
- Detect platform in the frontend via `@tauri-apps/plugin-os` `platform()`; branch only the toolbar/window-chrome component. The sidebar, content, cards, and detail layout in this spec are shared and unchanged across platforms.
- Font stack should switch on Windows to lead with `"Segoe UI Variable", "Segoe UI"` if true per-OS native typography is the goal; otherwise keep the shared font stack for a consistent brand look, at the cost of 100% platform purity (see earlier discussion — this is a deliberate trade-off, not an oversight).
