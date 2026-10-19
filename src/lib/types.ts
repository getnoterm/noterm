/** Aligned with noterm-engine's ServiceStatus (Rust-side serde snake_case) */
export type ServiceStatus = "starting" | "running" | "stopped" | "error"

/** Startup display window: the first 3 seconds after entering running still
 * show "starting" — the process is up, but the service may not be ready */
export const STARTING_WINDOW_MS = 3000

/** Stack entry (auto-detected by the engine from the project directory;
 *  aligned with Rust StackInfo) */
export interface StackInfo {
  /** Language/runtime name, e.g. Node.js / Rust / Python / Docker */
  name: string
  /** Version pinned by a manifest (e.g. the .nvmrc content); absent when
   *  not pinned */
  version?: string
}

/** Crash auto-restart policy (aligned with Rust RestartPolicy, serde snake_case; default never) */
export type RestartPolicy = "always" | "on_failure" | "never"

/** Project config — maps one-to-one to the fields of Rust noterm_engine::ProjectConfig */
export interface ProjectConfig {
  id: string
  name: string
  /** Note (optional): plain-language purpose, shown on card and list sub-rows */
  note?: string
  /** Working directory */
  path: string
  /** Start command (shell mode) */
  command: string
  env: Record<string, string>
  /** Access entry (the URL for users to click, optional) */
  url?: string
  /** true means the url was auto-learned by the engine from logs; false
   *  once entered manually */
  url_auto?: boolean
  /** Headless service (No UI): don't learn/probe access entries, no "Open"
   *  button (the third open_with tier) */
  no_ui?: boolean
  /** Crash auto-restart policy (absent is treated as never) */
  restart?: RestartPolicy
  /** Grouping tags (P1 project grouping; searchable/filterable) */
  tags?: string[]
  /** Stacks (auto-detected by the engine from path on add/update; read-only
   *  display on the frontend) */
  stacks?: StackInfo[]
}

/** Structured failure attribution code (serde shape of the engine's
 *  FailReason): unit variants = snake strings, the data-carrying variant =
 *  { crash_loop: { attempts } }. Copy is rendered by the frontend (i18n
 *  failReason.*) */
export type FailReason =
  | "port_in_use"
  | "missing_dependency"
  | "command_not_found"
  | "path_not_found"
  | "permission_denied"
  | "unexpected_exit"
  | "spawn_failed"
  | "repeated_exit"
  | { crash_loop: { attempts: number } }

/** Live service state snapshot; the monotonically increasing seq is used to
 *  discard out-of-order events */
export interface ServiceState {
  status: ServiceStatus
  pid?: number
  exit_code?: number
  message?: string
  /** Structured failure attribution; message is pure technical detail at
   *  this point (exit code / raw OS error) */
  fail_reason?: FailReason
  /** Unix millisecond timestamp of the last transition to running (for
   *  uptime computation) */
  started_at_ms?: number
  seq: number
}

/** List item: config + current state */
export interface ServiceSnapshot {
  config: ProjectConfig
  state: ServiceState
}

/** State-change event (Rust-side global broadcast forwarded via service-event) */
export interface ServiceEvent {
  project_id: string
  state: ServiceState
}

/** Config-change event (currently emitted only when an access entry is
 *  auto-learned, forwarded via service-config) */
export interface ConfigEvent {
  project_id: string
  url?: string | null
}

export type LogStream = "out" | "err"

export interface LogLine {
  ts_ms: number
  /** Engine-level monotonic sequence number: the same line carries it whether
   *  it arrives via a live event or a tail replay (for startup backfill dedup) */
  seq: number
  stream: LogStream
  text: string
}

/** Log event (forwarded via service-log) */
export interface LogEvent {
  project_id: string
  line: LogLine
}

// ---------- Detail page right rail "live check" (backfilled from the
// engine ring, 3s incremental polling) ----------

/** One resource sample (process-tree total; CPU is the sum of per-core
 *  percentages and can exceed 100) */
export interface MetricsSample {
  ts_ms: number
  cpu_percent: number
  mem_bytes: number
}

/** One row of the process tree (depth drives the indented rendering; the
 *  leading process is 0) */
export interface ProcRow {
  pid: number
  name: string
  cpu_percent: number
  mem_bytes: number
  depth: number
}

/** One access-entry probe result (both connection failures and 4xx/5xx are
 *  ok=false, but the signal differs) */
export interface ProbeRecord {
  ts_ms: number
  ok: boolean
  status?: number
  latency_ms: number
  error?: string
}

/** Actor attribution (gui/api/mcp/system) */
export type AuditActor = "gui" | "api" | "mcp" | "system"

/** One activity event (action kind + actor + detail) */
export interface AuditEvent {
  ts_ms: number
  project_id: string
  actor: AuditActor
  action: "start" | "stop" | "restart" | "crash" | "exit" | "learn_url" | "adopt"
  detail?: string
}

/** One live_detail payload: full history available on open, no warm-up needed */
export interface LiveDetail {
  metrics: MetricsSample[]
  /** Only non-empty while running */
  processes: ProcRow[]
  probes: ProbeRecord[]
  events: AuditEvent[]
}

/** Manifest detection result (returned by the detect_project_command
 *  command; null means no confident inference — leave it empty for the user
 *  to fill in) */
export interface DetectedCommand {
  command: string
  /** Source manifest / entry filename of the detection (e.g. package.json);
   *  the UI labels it "detected from xx, editable" */
  source: string
  /** Stacks detected for the directory at the same time */
  stacks?: StackInfo[]
  /** Matched directory (relative to the queried directory; "." is the
   *  queried directory itself; the sub-directory name for
   *  detect_subprojects) */
  dir: string
  /** Description from the manifest (description; falls back to the package
   *  name), used to pre-fill the note */
  note?: string
}

/** Sub-project candidate in a container directory (returned by
 *  detect_subprojects; the user picks one to import) */
export interface SubprojectCandidate {
  /** Full path of the sub-project (parent directory + sub-directory name) */
  path: string
  /** Sub-directory name (used as the project name by default) */
  name: string
  command: string
  source: string
  /** Manifest description or package name (pre-fills the note) */
  note: string
}

/** MCP connection info (shown/copied on the settings page). bin_path
 *  prefers the stable path of the staged copy (bin/noterm-mcp in the app
 *  data directory, stable across updates); bin_ready=false means staging
 *  hasn't landed yet (e.g. dev without a built mcp), and the snippet area
 *  should show a hint instead of a bogus path */
export interface McpInfo {
  port: number
  token: string
  bin_path: string
  bin_ready: boolean
}

/** Form input when creating a project (the id is generated by the engine) */
export type NewProjectInput = Partial<
  Pick<ProjectConfig, "id" | "note" | "url" | "url_auto" | "no_ui" | "restart" | "tags">
> &
  Pick<ProjectConfig, "name" | "path" | "command" | "env">
