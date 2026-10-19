import { invoke } from "@tauri-apps/api/core"
import type { CliActionLog, CliSnapshot, CliUserPatch } from "./cliTypes"
import type {
  DetectedCommand,
  LiveDetail,
  LogLine,
  McpInfo,
  NewProjectInput,
  ServiceSnapshot,
  ServiceState,
} from "./types"

/** A detected terminal (settings dropdown option) */
export interface TerminalApp {
  /** App name for open -a (bundle filename minus .app; also the persisted value) */
  id: string
  /** Display name */
  name: string
}

/** Return of terminal_list: options + current default */
export interface TerminalList {
  current: string
  apps: TerminalApp[]
}

/** Three-state proxy mode (Settings → Network); serde shape of the Rust-side ProxyMode */
export type ProxyMode = { mode: "auto" } | { mode: "direct" } | { mode: "custom"; url: string }

/** Full network pane config (flat serde shape of the Rust-side
 *  NetworkConfig: mode fields and the bypass/service toggles on the same
 *  level); missing fields in old archives are defaulted by Rust */
export type NetworkConfig = ProxyMode & {
  bypass: string[]
  pass_to_services: boolean
}

/** Return of get_network_settings: config + effective source + transparency
 *  data for Auto's two sources (credentials scrubbed from addresses) */
export interface NetworkSettings {
  config: NetworkConfig
  effective_source: "shell_env" | "system_proxy" | "custom" | "direct"
  effective_address: string | null
  auto_shell: string | null
  auto_system: string | null
}

/** Return of test_proxy */
export interface ProxyTestResult {
  ok: boolean
  elapsed_ms: number
  detail: string | null
}

/** Return of restart_running_services: success count + failed (name, error) pairs */
export interface RestartRunningResult {
  ok_count: number
  failed: [string, string][]
}

/**
 * Typed wrappers for Tauri commands.
 * Command names map one-to-one to the generate_handler list in src-tauri/src/lib.rs.
 */
export const api = {
  engineInfo: () => invoke<string>("engine_info"),

  /** "Open existing project": infer the start command from the directory's
   *  manifest files (returns null when uncertain) */
  detectProjectCommand: (path: string) =>
    invoke<DetectedCommand | null>("detect_project_command", { path }),

  /** Container directory: scan a single level to list runnable sub-project
   *  candidates (the user picks which to import) */
  detectSubprojects: (path: string) => invoke<DetectedCommand[]>("detect_subprojects", { path }),

  /** System accent color (hex); null when unset or unreadable (keep the
   *  app's default blue) */
  readAccentColor: () => invoke<string | null>("read_accent_color"),

  listProjects: () => invoke<ServiceSnapshot[]>("list_projects"),

  addProject: (config: NewProjectInput) => invoke<string>("add_project", { config }),

  updateProject: (config: NewProjectInput & { id: string }) =>
    invoke<void>("update_project", { config }),

  removeProject: (id: string) => invoke<void>("remove_project", { id }),

  startService: (id: string) => invoke<ServiceState>("start_service", { id }),

  stopService: (id: string) => invoke<ServiceState>("stop_service", { id }),

  restartService: (id: string) => invoke<ServiceState>("restart_service", { id }),

  tailLogs: (id: string, n = 300) => invoke<LogLine[]>("tail_logs", { id, n }),

  /** Clear project logs: in-memory ring + persisted file together */
  clearProjectLogs: (id: string) => invoke<void>("clear_project_logs", { id }),

  /** Live-check backfill for the detail page right rail: resource curves /
   *  process tree / probes / activity (3s polling) */
  liveDetail: (id: string) => invoke<LiveDetail>("live_detail", { id }),

  /** Drop-target validation: whether the path is a directory */
  pathIsDir: (path: string) => invoke<boolean>("path_is_dir", { path }),

  /** Settings page: MCP connection info (port / token / noterm-mcp binary path) */
  mcpInfo: () => invoke<McpInfo>("mcp_info"),

  /** Open the standalone settings window (shell-level singleton semantics:
   *  bring to front if already open; shared by ⌘, and the toolbar entry) */
  openSettings: () => invoke<void>("open_settings"),

  /** Locale switch sync (tray menu copy follows; unknown values normalize
   *  to zh on the Rust side) */
  setLocale: (locale: string) => invoke<void>("set_locale", { locale }),

  /** Current value of the system accessibility "reduce transparency"
   *  setting (changes pushed via the reduce-transparency event) */
  reduceTransparency: () => invoke<boolean>("reduce_transparency"),

  // ---------- Network (Settings → Network) ----------

  /** Full network config + effective source + transparency data for Auto's
   *  two sources (credentials scrubbed from addresses) */
  networkSettings: () => invoke<NetworkSettings>("get_network_settings"),

  /** Save network config (mode/bypass list/service toggle; Rust validates +
   *  persists + applies immediately) */
  networkSet: (config: NetworkConfig) => invoke<void>("set_network_settings", { config }),

  /** Test connection: perform a real handshake for the candidate mode
   *  (probes the brew version data source) */
  networkTestProxy: (mode: ProxyMode) => invoke<ProxyTestResult>("test_proxy", { mode }),

  /** Batch-restart running services (the "restart N services" flow after
   *  network settings change) */
  networkRestartRunning: () => invoke<RestartRunningResult>("restart_running_services"),

  // ---------- Terminal integration (directory semantics; default terminal
  // is chosen in Settings) ----------

  /** Detected terminal list + current default (settings dropdown data source) */
  terminalList: () => invoke<TerminalList>("terminal_list"),

  /** Open a directory in the default terminal (project working dir / tool
   *  binary dir) */
  terminalOpen: (dir: string) => invoke<void>("terminal_open", { dir }),

  /** Set the default terminal (persisted by the shell, effective immediately) */
  terminalSetDefault: (terminalId: string) => invoke<void>("terminal_set_default", { terminalId }),

  // ---------- CLI tool inventory domain ----------

  /** Inventory snapshot (includes manual-layer merge and status computation) */
  cliSnapshot: () => invoke<CliSnapshot>("cli_snapshot"),

  /** Trigger a background rescan; false = a scan is already running */
  cliRescan: () => invoke<boolean>("cli_rescan"),

  /** Query the tool's latest version (pass key to check only that tool;
   *  results arrive via cli-event push) */
  cliCheckUpdates: (key?: string) => invoke<void>("cli_check_updates", { key }),

  /** Manual-layer writes (attribution correction/note/ignore/pin; GUI-only
   *  entry point) */
  cliSetUser: (key: string, patch: CliUserPatch) => invoke<void>("cli_set_user", { key, patch }),

  /** Run a tool action (update/uninstall/standalone-tool delete; GUI-only
   *  entry point, result errors reject to a toast) */
  cliRunAction: (key: string, action: "update" | "uninstall" | "remove") =>
    invoke<void>("cli_run_action", { key, action }),

  /** Run a manual-layer custom command (check returns parsed/raw result
   *  text; GUI-only entry point) */
  cliRunUserCommand: (key: string, kind: "check" | "update") =>
    invoke<string>("cli_run_user_command", { key, kind }),

  /** Fetch the full help text (executes live over the --help → -h → help
   *  chain; not cached, GUI-only entry point) */
  cliFetchHelp: (key: string) => invoke<string>("cli_fetch_help", { key }),

  /** Archived output of a tool's most recent action (cold-open backfill
   *  for the detail page action-output card) */
  cliActionLog: (key: string) => invoke<CliActionLog | null>("cli_action_log", { key }),
}
