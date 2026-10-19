/**
 * CLI tool inventory domain types: one-to-one with the serde shapes in
 * crates/noterm-engine/src/cli/mod.rs (snake_case; new sources are additive —
 * unknown sources fall back to unknown on the frontend).
 */

export type CliSource =
  | "homebrew"
  | "npm"
  | "pnpm"
  | "bun"
  | "cargo"
  | "pipx"
  | "go"
  | "npx"
  | "standalone"
  | "unknown"

export type CliStatus = "update_available" | "up_to_date" | "not_checked" | "ignored"

export type AttributionKind = "manual" | "manual_ai" | "agent" | "inferred" | "unknown"

/** Agent detection confidence (produced by the engine scan: manual =
 *  human-marked and final, known = built-in roster. Dependency sniffing has
 *  been removed as a whole layer, so the engine no longer emits sniffed) */
export type AgentConfidence = "manual" | "known"

/** Manual-layer entry kind (agent-identification fallback; undefined = auto-detected) */
export type CliKind = "agent" | "tool"

/** Install attribution (manual corrections already override to manual at the snapshot layer) */
export interface Attribution {
  kind: AttributionKind
  agent?: string
  evidence?: string
  at_ms?: number
}

/** Per-version release records from the registry (npm time / crates.io versions; brew and git sources don't produce them) */
export interface VersionPoint {
  version: string
  /** ISO 8601 release time (relative times are computed by the frontend) */
  iso_time: string
}

/** Project-side view of the Tools×Projects dependency index (carried by the
 *  cli snapshot; recomputed each scan) */
export interface ProjectLocalTools {
  project_id: string
  project_name: string
  /** Tools from this project's dependencies that hit the global inventory:
   *  (identity key, display name), name-ordered */
  tools: [string, string][]
}

/** Tool-side entry of the Tools×Projects dependency index: id is the jump
 *  key (project names can collide or change, ids are stable), name is
 *  display only. Legacy untagged-archive compatibility: a missing id means
 *  the old cache's name-string form, and the jump falls back to name
 *  resolution (re-attached in the new form on the next scan) */
export interface UsedByProject {
  id?: string
  name: string
}

/** Tool entry after merging scan facts with the manual layer */
export interface CliTool {
  key: string
  name: string
  path: string
  source: CliSource
  package?: string
  /** Other command names from the same package (multi-bin package
   *  aggregation; the primary command is name and is not listed) */
  bins?: string[]
  version?: string
  latest?: string
  /** Time of the last latest-version check (throttling basis; lives and dies
   *  with latest) */
  checked_at_ms?: number
  /** Source repository inferred by attribution (curl|sh install evidence;
   *  the manual-layer repo_url wins) */
  repository?: string
  /** Raw install command captured by attribution (copy-paste upgrade advice
   *  for repo-style tools) */
  install_cmd?: string
  installed_at_ms?: number
  /** Homebrew cask (identified via a Caskroom symlink): upgrade/uninstall
   *  commands take --cask */
  cask?: boolean
  /** Agent detection verdict (undefined = not an agent / human veto);
   *  single-point judgment by the engine snapshot */
  agent_confidence?: AgentConfidence
  /** File size of a standalone-installed tool (bytes; undefined = not
   *  standalone / unavailable) */
  file_size?: number
  /** Code signature of a standalone tool (undefined = undeterminable, not
   *  rendered) */
  code_signed?: boolean
  /** Agent sign-in state (probed by the engine's agent_meta from home-dir
   *  config): true/false = probed (signed in / signed out); undefined = not
   *  supported or config file missing (credentials may live in the Keychain —
   *  leave the unknown alone, don't render) */
  login_state?: boolean
  /** MCP servers mounted by the agent (mcpServers/mcp_servers keys in its
   *  config file): empty array = config read but nothing mounted (honest
   *  empty state); undefined = unsupported / no config file. A list
   *  containing "noterm" means the agent is wired to NoTerm (bootstrap
   *  channel, the frontend shows a badge) */
  mcp_servers?: string[]
  /** Registry description (written after the server fetches it; undefined =
   *  not fetched) */
  description?: string
  /** Registry license (same as above) */
  license?: string
  /** Registry version history (overwritten along with checks after the
   *  server fetches it; brew/git sources don't produce it — undefined = not
   *  fetched or unsupported source, don't render the timeline) */
  version_history?: VersionPoint[]
  /** Registered projects using this tool as a project dependency
   *  (Tools×Projects dependency index, recomputed each scan; undefined = no
   *  project uses it, don't render the block) */
  used_by?: UsedByProject[]
  /** CLI not found (engine verdict: home-dir config still present but the
   *  command-line binary is gone — npm reify window / uninstall residue;
   *  serde default false): show an inline warn badge, hide update/uninstall
   *  actions, details stay openable (config facts like login/MCP keep
   *  probing); recovers automatically after reinstall */
  cli_missing?: boolean
  /** Subcommands parsed from --help (fetched on demand by the detail page,
   *  then cached) */
  attribution: Attribution
}

/** Version lookup source (aligned with the engine's serde externally-tagged
 *  shape: unit variants are strings, GitRepo is {GitRepo:{host,repo}};
 *  consumed by the server's grouped update checks, not by the frontend) */
export type VersionSource =
  | "NpmRegistry"
  | "CratesIo"
  | "BrewApi"
  | "BrewCaskApi"
  | { GitRepo: { host: string; repo: string } }

/** Snapshot entry: status and manual-layer fields are computed by the
 *  engine, consumed as-is by the frontend */
export interface CliEntry {
  tool: CliTool
  /** None/undefined = no update source (e.g. a standalone install without a
   *  repo URL); any status would be a lie */
  status: CliStatus | null
  /** Has an update source to query (registry or git repo; single-point
   *  verdict by the engine; the frontend shows/hides check controls based on
   *  this) */
  checkable?: boolean
  /** Effective version lookup source (resolved in one place by the engine:
   *  manual repo > install-channel registry > roster npm identity >
   *  automatic repo fallback; consumed by the server's grouped update
   *  checks, ignorable by the frontend) */
  version_source?: VersionSource
  /** Ident for the lookup source (package name / "owner/repo"; for a
   *  standalone agent, the roster's npm identity) */
  source_ident?: string
  /** Effective source repository (manual-layer repo_url > automatic-layer
   *  inference; None = undetermined) */
  repo_url?: string
  note?: string
  pinned: boolean
  /** Manual-layer custom commands (self-check/self-upgrade channel for
   *  standalone tools) */
  check_cmd?: string
  update_cmd?: string
  /** Manual-layer agent mark (undefined = auto-detected; when Some,
   *  agent_confidence is the final verdict) */
  kind?: CliKind
}

export interface CliSnapshot {
  tools: CliEntry[]
  seq: number
  /** Scan in progress (UI loading state; empty list + scanning ≠ empty
   *  result) */
  scanning: boolean
  /** Actions in flight (key → update/uninstall/remove; basis for local
   *  spinners and disabled states) */
  running_actions?: Record<string, "update" | "uninstall" | "remove">
  /** Project-side view of the Tools×Projects dependency index (the "local
   *  tools" block in project details) */
  project_tools?: ProjectLocalTools[]
}

/** CLI inventory change event (payload carries only seq; on receipt,
 *  refetch everything) */
export interface CliEvent {
  seq: number
}

/** Value of a manual attribution correction (serde externally tagged: unit
 *  variants are bare strings) */
export type ManualAttribution = "mine" | { ai: { agent?: string } }

/**
 * Manual-layer write patch (IPC semantics aligned with serde): an absent
 * field = no change. "Clearing" must use explicit semantics — over IPC `null`
 * deserializes as "absent" (the serde double-option trap): clearing the note
 * = pass an empty string for note; clearing attribution = clear_attribution.
 */
export interface CliUserPatch {
  /** Empty string = clear the note */
  note?: string
  attribution?: ManualAttribution
  /** true = clear the manual attribution (fall back to the automatic layer) */
  clear_attribution?: boolean
  ignored?: boolean
  pinned?: boolean
  /** Custom check/update commands; empty string = clear */
  check_cmd?: string
  update_cmd?: string
  /** Version source repo (e.g. github.com/o/r, scheme optional); empty
   *  string = clear (fall back to automatic-layer inference) */
  repo_url?: string
  /** Manual agent mark (agent/tool); clearing goes through clear_kind */
  kind?: CliKind
  /** true = clear the manual agent mark (fall back to auto detection) */
  clear_kind?: boolean
}

/** Archived output of a tool's most recent action (engine-side in-memory
 *  tail) */
export interface CliActionLog {
  kind: "check" | "update" | "uninstall" | string
  running: boolean
  /** Outcome (null = still running; success cards collapse on end, failure
   *  cards stay) */
  ok: boolean | null
  text: string
  updated_at_ms?: number
}

/** Action output event (broadcast chunk by chunk; begin is running=true
 *  with empty text) */
export interface CliActionLogEvent {
  key: string
  kind: string
  text: string
  running: boolean
  ok: boolean | null
}
