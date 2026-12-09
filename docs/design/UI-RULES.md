# NoTerm UI Implementation Rules (UI-RULES)

> **Purpose**: Implementation-layer rules beneath the visual design spec — layout skeleton, interaction conventions, feedback language, motion, and cross-domain consistency guardrails. Read before writing any UI.
> Visual tokens follow the active `DESIGN-SPEC` (`docs/design/v5/DESIGN-SPEC.md`); structure, interaction, and feedback follow this document. If the two ever conflict, align before coding.
> Applies across versions and domains (Projects and CLI Tools / Agents).

---

## 1. Layout Skeleton (Immutable)

```
┌────────────────────────────────────────────────────────┐
│ Full-width 52px toolbar (bg-sidebar-bg + bottom line)  │
│ [traffic lights pl-80][sidebar toggle][back slot w-7]  │
│ [domain segment] ···· flex spacer ···· [actions][find] │
├────────────┬───────────────────────────────────────────┤
│ Flat       │ Flat content pane (cards sit on surface)  │
│ sidebar    │ Detail view: covers sidebar full-width    │
│ 190px      │ (bg-card-bg island seamless with toolbar) │
│ (240~320)  │                                           │
├────────────┴───────────────────────────────────────────┤
│ 26px status bar (full-width bottom, bg-sidebar-bg)     │
└────────────────────────────────────────────────────────┘
```

- **Detail view covers the sidebar full-width**: When detail opens in any domain, sidebar width collapses to `0` and gets `inert` (preventing ghost Tab focus); closing detail restores it. The detail root (`bg-card-bg`) fills the content area, and `TitleBar` switches to `border-b-transparent bg-card-bg` to blend seamlessly into the card surface.
- **Permanent back-button slot** (`w-7`, one `icon-btn` width): Empty in gallery view, populated in detail view — left-side toolbar controls never shift horizontally across state changes.
- **Domain switch = left-toolbar icon segmented control** (Folder = Projects / Wrench = Tools): Icon-only, elevated white thumb, persistent even inside detail views (switching domains while in detail exits detail). **Direct shortcuts `⌘P` / `⌘T`** (App global `keydown`, sharing `onSwitchDomain` — prevents default Print/New Tab, rejects `⌥`/`⇧` modifiers; segment `:title` includes shortcut hint). The sidebar **renders only the active domain's filter groups** (single active domain prevents dual selection).
- **Counts live only in the status bar**; the toolbar holds actions only. Gallery view has no large page title (identity comes from the sidebar).
- **Projects sidebar order**: All projects → Running → tags → stacks, in labeled sections (Projects / Tags / Stacks) separated by `0.5px` hairline dividers; an empty tags or stacks group drops its label and divider. Running is a live-state filter (live count = the same predicate as the status-bar count): while anything runs its play icon takes the accent and the count becomes a solid accent badge (white numeral, `--nt-on-accent`) — the sidebar's one solid badge, and status colors stay out of navigation; at zero both fall back to the plain entry look. Like every selected icon it dims with the selection when the window is unfocused; the badge keeps its fill. The sidebar entry is the only entry point — the status bar stays read-only. A status filter that empties live (the last running project stops) names itself in the empty state with a one-click exit — never a search dead end.
- **Menus are scoped strictly per domain**: Projects `⋯` = view / settings / batch start-stop; Tools `⋯` = view / settings / rescan. Before adding an item to a domain menu, verify the action actually belongs to that domain.
- **Settings = standalone OS window** (`settings.html` independent webview): Left pane navigation (`204px`, icon chip + label, active state uses soft fill + accent text matching the sidebar) + right content column (`15px` pane title + `bg-panel` grouped cards). Fetches its own data via Tauri commands (zero shared JS store with main window); language switches stay synced via the `locale-changed` event. **Platform differences live under root `data-os`** (macOS: Overlay title bar + `44px` drag strip clearing traffic lights at `y = 24`; Windows: native title bar, no drag strip) — future platform ports touch only `tauri.conf.json` and `[data-os="win"]` CSS, never forked components. Singleton window (statically declared `visible: false` in `tauri.conf.json`, raised via `open_settings`; closing hides instead of destroying).

## 2. Visual Spec Quick Reference

| Element | Specification |
|---|---|
| Colors | Semantic tokens only (`bg-card-bg`, `text-ink-secondary`, `border-hairline`, …). Never hardcode colors; define dedicated CSS variables in `src/style.css` for translucent variants instead of Tailwind `/alpha` modifiers. |
| Borders | Always `0.5px hairline`, deepening to `hairline-strong` on hover. No `1px` solid gray borders. |
| Radius | Five tiers: controls/tabs/small badges `6px`, buttons/inputs `8px`, **cards/grouped list containers `10px`**, popovers/menus `12px`, **modals/large panels `16px`**. Concentric rule: inner radius = outer radius minus padding step (grouped cards inside a `16px` panel use `10px`). |
| Typography | Base `text-[13px]`; express hierarchy with the three text tokens (`ink` / `ink-secondary` / `ink-muted`) and font weight — avoid oversized fonts and uppercase letter-spaced labels. |
| Detail header | **Two-column `dheadrow`**: Left = `20px` bold title + status pill + **adjacent context value** (version/uptime directly beside the pill, not split to opposite edges) + summary line; top-right = action row aligned with the right rail's right edge ("right = actions & outputs"). |
| Detail info block | **Tools domain = two-column `fgrid`** (`.fgrid`/`.fcell`, single implementation in `src/style.css`): `11.5px` `ink-muted` label stacked above `13px` `ink` value (`12px` mono for machine values), each cell self-contained with whitespace gap (`14px 24px`) and **no row dividers** (prevents false row-pairing). Top/bottom hairlines frame the basic-info section; **long values (path/command/URL) span two columns via `.wide` at the end**. Composite sections (multi-line env KV with reveal toggle, tag chips) stay standalone sections. **Never repeat title/version/status already shown in the header.** **Projects domain = `.drow`/`.dcard` grouped cards**: `104px` left label / right value with hairline row dividers (Runtime / Configuration, etc.). Both anatomies coexist without replacing each other. |
| Right rail containers | **Single emphasized container per page** = actionable short-content card (common commands / action output, `fill` background + rounded corners). Lists (MCP mounts / reverse project index) step down to **unfilled hairline lists** (`border-b` dividers, `16px` small icons). Low-frequency prose (help/man output) steps down to **top divider + small heading** directly on the page background (eliminates gray-on-gray nesting). |
| Cards | Equal height `min-h-[150px]`, hairline border, no resting shadow; hover adds shadow + stronger hairline only (**no vertical lift**). |
| List rows | Notes-style: rounded hover fill (`rounded-[8px] hover:bg-fill-active`), no inter-row dividers. **Column anatomy**: `14px status-dot slot (dot only, no text) → name column → facts column`. Name is always the first content column, prefixed by a fixed `14px` pin slot + `6px` gap (text never shifts whether pinned or not); secondary line indents `20px` to align with name text; status text does not take a column (conveyed by dot color + version column + dimmed bottom placement for ignored rows). Status dot vertically aligns to the primary name line's midpoint, not the combined two-line row height. |
| Status colors | Running `#34c759`, error `#ff3b30`, warning `#ff9500` (use `-deep` for text in light mode), stopped `#8e8e93`. Dense lists/cards use dot + text; pill badges appear only in detail headers. |
| Start/stop controls | Neutral `--control-bg` fill + `currentColor` icon, tinting accent only on press; **never color by status**. |
| Stack / source colors | One dedicated color per stack/source (`stacks.ts` / `src-*` tokens), never reused; identity dots stay consistent across the entire app. |

## 3. Interaction Conventions

### 3.1 Action Placement: High-Frequency Object Actions Live in the Detail Header Action Row

- **High-frequency object actions → detail header right action row**: `btn-secondary` chrome (`fill` background + hairline + **icon + text dual encoding**, `12.5px` — icon-only buttons carry too much cognitive load for non-technical users), aligned with the title row and right rail's right edge. **Conditional rendering**: Update appears only when a newer version is available or a custom update command is configured (placed first); Check Updates appears only when checkable (either built-in source or custom check command); Open appears only when an access URL exists; Restart appears only when running.
  - **Tools action row**: Update (accent primary button) / Check Updates.
  - **Projects action row**: Single state-driven primary accent button (reachable → Open with Globe icon; unresponsive → Restart; stopped/error → Start; running `No UI` → no primary button) + secondary buttons (Stop first / Restart / Open in neutral `btn-secondary`) + **persistent Edit button at the tail** (always clickable regardless of service state; removed from `⋯`). This single state-driven primary button is an explicit detail-header exception to the neutral start/stop rule; card and list-row start/stop controls remain neutral.
- **Info / Logs tabs live in `TitleBar`**: Detail headers keep object actions only. Project detail `TitleBar` holds Back / Domain segment / Info–Logs tabs (`SegGroup` in `tablist` mode) / `⋯`.
- **Right-rail "Common commands" card**: Label above value (`11px` muted label, white `6px`-rounded `12px` mono command line inside a gray grouped card). **Clicking a command line selects the full line and copies it** — the selection itself is the feedback (no copy icon, no toast). This is the sole remaining click-to-copy surface; all other detail values use drag selection.
- **"Reveal in Finder" lives in `⋯` across both domains**: Path values already appear inline with middle truncation and full-path tooltip, so Reveal in Finder belongs in `⋯` as a lower-frequency inspection action.
- **Detail `TitleBar` holds record-level management only**: Back / Domain segment / Pin (Tools) / Info–Logs tabs (Projects) / `⋯`.
  - Tools `⋯`: Open in Terminal / Reveal in Finder / Registry page / Ignore update checks / Agent tag (3 states) / `Uninstall…`
  - Projects `⋯`: Open in Terminal / Reveal in Finder / `Delete…` (Edit lives in the action row; path copying uses text selection, not a menu item).
- **Context menus are accelerators, never a second action surface**: Card/list-row native context menu offers Start/Stop / Restart / Open / Logs / Terminal / Reveal in Finder / Edit / Copy Path / Delete (narrowed to valid bulk actions under multi-select). **Right-clicking anywhere on a detail surface opens an aggregated context menu** mirroring the page's exact action visibility and enabled states (Open only when URL exists and enabled only when running; Starting shows disabled Start and hides Stop/Restart; `No UI` hides Open). Context menus must never expose actions the page itself does not currently offer. Right-clicking inside `input`/`textarea` keeps the native OS edit menu.
- **`⋯` menu absorbs low-frequency, destructive, and state-dependent actions**: Menu contents adapt to item state (Ignore ↔ Unignore, 3-state Agent tag, Uninstall only for uninstallable sources). Prefer disabling over hiding when honest feedback helps. **Destructive actions have a single entry point** (menu + two-step confirmation); lightweight edits happen inline (click to edit); copying uses drag selection (§4) with no duplicate "actions box".
- **Empty-state CTAs that require prose explanation** (such as linking an update source on a standalone tool) remain in the content area — the only case where buttons belong inside detail body content.
- Before adding any new action, ask frequency: **used less than once a week → put it in a menu**.

### 3.2 Open / Close & View Transition Morphing

- Clicking a card/list row or pressing Enter opens Detail via **View Transitions** (`withViewTransition`): apply the anchor class first (`nextTick`), then start the transition; on close, move the anchor back onto the target card.
- Use **separate named morph layers** (`.vt-project-card` / `.vt-cli-card`) so two elements never collide under the same `view-transition-name`.
- **VT hard rule**: Every element along the transition path must update instantaneously with zero CSS/Vue transitions (in-flight transitions during snapshot capture cause a reveal pop).
- `Esc` closes Detail (yielding first to an active inline note editor).

### 3.3 Inline Editing Controls

- **Notes / lightweight text: click-to-edit** — clicking the value turns it directly into an auto-focused input; blur or Enter saves, Esc cancels; no Save button. Guard save handlers against double-firing on blur/Enter.
- **Radio-style choices: grouped together** (shared border + hairline dividers + subtle active fill), not separate floating cards. Explanatory notes tuck into an `ⓘ` InfoTip instead of consuming layout space.

### 3.4 Per-Item Actions Stay Scoped to That Item

- Actions on a card or detail view operate **only on that item** (single-tool update check queries only that tool's key). Global actions live in global controls (`TitleBar` refresh).
- Keep progress feedback local (per-item spinner rather than spinning a global toolbar button).

### 3.5 List Region Keyboard Model (Shared by Projects & Tools)

- **The region container is the sole Tab stop**: `tabindex="0"` + domain marker (`data-gallery-region` / `data-tools-region`) live on the outer list container. Cards and rows themselves are not focusable (no `tabindex` or `role="button"`), and inline row buttons carry `tabindex="-1"` (still clickable). Keyboard navigation = Arrow keys to move + Enter to open Detail.
- **Key bindings**: Arrow keys move cursor and single-select (card grid wraps by actual column count; list view moves up/down), `⌘A` selects all, `Enter` opens Detail; `⌘`/`⌃`-click toggles selection, `⇧`-click selects a range, plain click opens Detail, right-clicking an unselected row resets selection to that row (Finder convention), clicking empty region space clears multi-select (clicking outer chrome grays selection without clearing). Tools view does not bind `Delete` or `Space`: destructive actions remain menu + confirm only (§3.1) and start/stop has no Tools equivalent.
- **Selection visuals and inactive graying**: Cards use `.is-selected` (accent ring), list rows use `.row-selected` (rounded fill). Window blur (`app-window-blurred`), region inactivity (`gallery-unfocused`), and pressing empty space while holding a selection (`is-pressing`) all turn selection gray using one shared CSS rule set across both domains.
- **Single-semaphore active-region discipline** (see `AGENTS.md` WKWebView focus pitfalls): exactly three factual write sites (`pointerdown` target, `focusin` target, regional `keydown`). Never derive from `focus-within` or add a fourth write site. `App.vue` orchestrates focus restoration on window reactivation and Tab wrapping across the mutually exclusive domain containers.
- Entering Detail clears multi-select and preserves the cursor on the opened item (returning and pressing Tab lands back on it). List-view scroll containers use `role="listbox"`, rows use `role="option"`, and `aria-activedescendant` tracks the cursor.

## 4. Feedback Language

- **Prefer inline, local feedback; zero toasts on success**: Copying shows the text selection itself; deleting removes the row; saving closes the dialog and updates the data.
- **Copy = drag selection**: Detail values (project title, port, path, package name, errors, etc.) are plain selectable text (`select-text` on the detail surface + subtle blue `::selection` globally), copied with drag + `⌘C`. Hover background on value rows carries exactly one meaning: **editable affordance** (command / note, `rounded-[6px]` + `bg-fill-hover` + negative inset matching the input geometry). The only click-to-copy exception is the right-rail "Common commands" line (click selects the full line and copies to clipboard).
- **Interrupt only on failure**: Use error toasts or attribute failures in project logs; silent fallback is acceptable where no log channel applies (rare clipboard failures).
- **Keep unknowns dignified**: State `"Unknown"` / `"Not checked"` plainly — never guess and never embed unclickable instructions like "Click here to check" (the action belongs on the button).

## 5. Tooltips & Motion (Locked by E2E Contracts)

- **Two-track tooltip rule**: Toolbar/icon buttons use `:title` (matching neighboring controls); tips that must always be visible (health cards, strips, form `ⓘ` hints) use `.nt-tip` + `data-tip` (WKWebView does not render native `title` tooltips, so `.nt-tip` is the single authoritative visible tooltip). Always match the immediate neighborhood before applying a global pattern.
- **Single motion curve**: `--ease-smooth: cubic-bezier(0.2, 0.8, 0.2, 1)`, durations `0.15–0.3s`. Segmented control thumbs use `transition-transform 200ms ease-smooth`.
- `e2e/conventions.spec.ts` enforces toolbar `:title` usage, segmented thumb parameters, and the **page-wide transition timing-function allowlist** (only `ease-smooth` and Tailwind defaults).

## 6. Status & Copy

- **Human-readable status is descriptive only** (Product Invariant 4): `"Running"` / `"Failed to start"`, `"Update available"` / `"Up to date"` / `"Not checked"`.
- **One domain's status answers one question**: The CLI status machine is a pure 4-state version model (`update_available` / `up_to_date` / `not_checked` / `ignored`) — do not mix recency or usage heuristics into version state.
- **Drop entire data chains that cannot be reliably populated** rather than displaying columns full of `"Unknown"` (e.g. Spotlight last-used timestamps). Reliable metadata such as APFS birthtime install timestamps can stay.
- **Aggregate multi-bin packages into one entry** (primary command = bin matching package name, secondary commands listed under `bins`) so multi-binary tools don't flood the inventory.
- List sort order: pinned > status priority > newest installed > name.

## 7. Consistency Checklist (Before Shipping Any New Screen)

Verify every item before merging a new screen:

1. **Find the counterpart**: What is this screen's counterpart in the other domain? Align visual specs 1:1 (card ↔ card, detail ↔ detail, list ↔ list).
2. **`data-parity` anchors**: Add matching `data-parity` attributes (`card`, `card-title`, `detail-title`, `detail-scroll`, `detail-actions`, `detail-fgrid`) so `e2e/parity.spec.ts` compares computed styles automatically.
3. **Three contract checks**: Tooltip track (§5), motion curve (§5), and feedback language (§4).
4. **Screenshot baselines**: Add key states to `e2e/app.spec.ts` (`toHaveScreenshot`) and refresh baselines via `pnpm test:e2e:base`.
5. **Menus & actions**: Domain scope check (§1); high-frequency object actions in the detail header action row, low-frequency/destructive actions in `⋯` (§3.1).
6. **Overlays & backdrops**: `bg-overlay` + `backdrop-blur-[2px]` (`ConfirmDialog` recipe). Content layers are solid, but **never layer translucent text over the translucent sidebar** — overlays covering the sidebar must render mutually exclusively.
7. **Full verification**: `pnpm lint && pnpm check:ts && pnpm test:web && pnpm test:e2e`.

## 8. Implementation Pitfalls Quick Reference (Full Details in `AGENTS.md`)

- Never place an HTML comment before the root element of a `.vue` template (fragments break event dispatch).
- Unimported components in templates silently render empty; always inspect imports after running `biome --write` on `.vue` files.
- `view-transition-name` creates an independent stacking context — the container must own its own `z-index`.
- Sidebar keyboard-navigable rows must carry `data-nav-key` or cursor tracking breaks.
- Scroll-container top fade masks must sit inside padding (`pt-[10px]`) so they don't clip the first row at rest.
- `--nt-bg-*` layering: content/card/panel are solid, while `bg-sidebar` stays translucent vibrancy — anything stacked over the sidebar needs a solid fill or mutually exclusive rendering.
- WKWebView quirks: native `title` does not display (use `.nt-tip`); mouse clicks on buttons do not guarantee DOM focus (call `.focus()` explicitly where required).
