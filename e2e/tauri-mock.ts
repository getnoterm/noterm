/**
 * Tauri IPC mock: drives the real frontend bundle in a (Playwright
 * headless) browser with no Tauri shell. Principle — every
 * `@tauri-apps/api` invoke/event bottoms out at
 * `window.__TAURI_INTERNALS__` (invoke / transformCallback / metadata),
 * so injecting this mock before the app bundle runs takes over
 * seamlessly.
 *
 * Test-side hooks on `window.__notermMock`:
 * - `emit(event, payload)`: emulate a Rust-side event broadcast
 *   (service-event / cli-event…)
 * - `invoked`: the full invoke call log (asserting IPC contracts such as
 *   "single-tool check carries key")
 * - `clipboard`: clipboard write log (asserting the copied content of
 *   in-place feedback)
 * - `menu`: the currently popped-up native menu (item id list);
 *   `clickMenuItem(id)` emulates clicking an item (delivered through the
 *   action channel, same chain as real muda → MenuChannels → Channel)
 * - `state`: the mutable data source (cli_set_user really mutates it; the
 *   UI reflects it after the event flows back)
 *
 * Unimplemented commands reject outright — a missing mock turns the test
 * red instead of silently yielding null.
 */
import type { CliEntry, ProjectLocalTools } from "../src/lib/cliTypes"
import type { ServiceSnapshot } from "../src/lib/types"

/** Browser-side serializable data source (fixtures are built in tests) */
export interface MockState {
  engineInfo: string
  projects: ServiceSnapshot[]
  cliTools: CliEntry[]
  /** Project-side view of the Tools×Projects dependency index (carried
   *  by the cli snapshot; optional for backwards compatibility) */
  projectTools?: ProjectLocalTools[]
}

/**
 * This function is serialized via context.addInitScript(fn, state) and
 * runs in every new document: it must not reference any outer identifier
 * beyond the state parameter (closures are not carried along).
 */
export function installTauriMock(state: MockState): void {
  const callbacks = new Map<number, (payload: unknown) => void>()
  const listeners: Array<{ event: string; handlerId: number; eventId: number }> = []
  let nextCbId = 1
  let nextEventId = 1
  let cliSeq = 1

  // ---- Native menu (plugin:menu|*) ----
  // Modeled on the real wire contract (@tauri-apps/api 2.12): a Channel
  // serializes to "__CHANNEL__:<transformCallback id>", and a Rust-side
  // send delivers { index, message } to that callback. The action-channel
  // registry mirrors tauri's MenuChannels.
  interface MockMenuItem {
    id: string
    /** transformCallback id of the action channel; null = channel
     *  removed (clicks fall on deaf ears) */
    channel: number | null
    channelSeq: number
  }
  const itemResources = new Map<number, MockMenuItem>()
  const menuResources = new Map<number, { id: string; items: MockMenuItem[] }>()
  let nextRid = 1
  /** The currently popped-up menu (popupNativeMenu mounts one at a time;
   *  null after close) */
  let poppedMenu: { id: string; items: MockMenuItem[] } | null = null
  const parseChannel = (v: unknown): number | null => {
    // The mock's invoke skips the real IPC JSON serialization: a Channel
    // in args is an instance, so normalize via @tauri-apps/api's toJSON
    // (__TAURI_TO_IPC_KEY__) contract into
    // "__CHANNEL__:<transformCallback id>" before parsing
    const obj = v as { toJSON?: () => unknown } | null | undefined
    const raw = obj && typeof obj.toJSON === "function" ? obj.toJSON() : v
    const m = /^__CHANNEL__:(\d+)$/.exec(String(raw))
    return m ? Number(m[1]) : null
  }

  const mock = {
    state,
    invoked: [] as Array<{ cmd: string; args: unknown }>,
    clipboard: [] as string[],
    emit(event: string, payload: unknown) {
      for (const l of listeners.filter((x) => x.event === event)) {
        callbacks.get(l.handlerId)?.({ event, id: l.eventId, payload })
      }
    },
    /** The currently popped-up native menu (item id list), null when
     *  none */
    menu: null as { id: string; items: Array<{ id: string }> } | null,
    /** Emulate a user click on a native menu item: deliver the item id
     *  through the action channel (real chain = muda MenuEvent → tauri
     *  MenuChannels → Channel → frontend callback). Throws when the
     *  channel has been removed (the tauri 2.12.1 #16229 regression
     *  semantics; see plugin:menu|new) */
    clickMenuItem(itemId: string) {
      const entry = poppedMenu?.items.find((i) => i.id === itemId)
      if (!entry) {
        throw new Error(`noterm-mock: no item ${itemId} in the popped-up menu`)
      }
      if (entry.channel === null) {
        throw new Error(
          `noterm-mock: the action channel of item ${itemId} has been removed (tauri#16229 regression semantics: inline-config items' channels unregister on the temporary drop)`,
        )
      }
      const cb = callbacks.get(entry.channel)
      if (!cb) throw new Error(`noterm-mock: no callback for item ${itemId}'s action channel`)
      cb({ index: entry.channelSeq, message: itemId })
      entry.channelSeq += 1
    },
  }

  function dispatch(cmd: string, args: Record<string, unknown>): unknown {
    mock.invoked.push({ cmd, args })
    const snapshot = structuredClone(state)
    switch (cmd) {
      case "plugin:event|listen": {
        const eventId = nextEventId++
        listeners.push({ event: String(args.event), handlerId: Number(args.handler), eventId })
        return eventId
      }
      case "plugin:event|unlisten":
        return undefined
      case "plugin:resources|close": {
        // Resource.close(): destroys the item/menu instances held by the
        // frontend (popupNativeMenu closes the previous one wholesale
        // before a new popup). From tauri 2.12.1, dropping an item
        // unregisters its action channel — closed items are removed from
        // the popped-up menu view and later clicks no longer deliver
        const rid = Number(args.rid)
        const closedItem = itemResources.get(rid)
        itemResources.delete(rid)
        menuResources.delete(rid)
        if (closedItem && poppedMenu?.items.includes(closedItem)) {
          poppedMenu = {
            ...poppedMenu,
            items: poppedMenu.items.filter((i) => i !== closedItem),
          }
          mock.menu = { id: poppedMenu.id, items: poppedMenu.items.map((i) => ({ id: i.id })) }
        }
        return null
      }
      case "plugin:menu|new": {
        // Real contract: invoke('plugin:menu|new', { kind, options,
        // handler }) → [rid, id]. In options.items, instance items are
        // [rid, kind] arrays; inline configs carry a handler channel;
        // separators are { item: "Separator" }.
        const kind = String(args.kind)
        const opts = (args.options ?? {}) as {
          id?: string
          items?: unknown[]
        }
        const rid = nextRid++
        const resId = opts.id ?? `${kind.toLowerCase()}-${rid}`
        if (kind === "Menu" || kind === "Submenu") {
          const items: MockMenuItem[] = []
          for (const raw of opts.items ?? []) {
            if (Array.isArray(raw)) {
              // Instance item (built via MenuItem.new then handed to
              // Menu.new): the channel lives with the resource
              const ref = itemResources.get(Number(raw[0]))
              if (!ref)
                throw new Error(`noterm-mock: menu|new references a nonexistent item rid ${raw[0]}`)
              items.push(ref)
            } else if (raw && typeof raw === "object" && "item" in (raw as object)) {
              // Predefined (separators etc.): no action channel
            } else if (raw && typeof raw === "object") {
              // tauri 2.12.1 regression semantics (tauri#16229): an
              // inline-config item is temporarily dropped at the end of
              // the command, and the newly added remove_menu_channel
              // removes the just-registered action channel — the item
              // displays but clicks do nothing. The mock models exactly
              // that (channel null); after upgrading to a version with
              // fix #16231 this should keep the channel instead
              const inline = raw as { id?: string }
              items.push({ id: inline.id ?? `item-${nextRid++}`, channel: null, channelSeq: 0 })
            }
          }
          menuResources.set(rid, { id: resId, items })
          return [rid, resId]
        }
        if (kind === "MenuItem" || kind === "Check" || kind === "Icon") {
          // Standalone-created item: the action hangs off the
          // command-level handler (Channel); once the resource is
          // registered it persists
          const item: MockMenuItem = {
            id: resId,
            channel: parseChannel(args.handler),
            channelSeq: 0,
          }
          itemResources.set(rid, item)
          return [rid, resId]
        }
        if (kind === "Predefined") return [rid, resId]
        throw new Error(`noterm-mock: menu|new unknown item kind ${kind}`)
      }
      case "plugin:menu|popup": {
        // Real contract: popupPromise resolves as soon as the menu pops
        // up; item clicks deliver asynchronously through the channel
        const menu = menuResources.get(Number(args.rid))
        if (!menu)
          throw new Error(
            `noterm-mock: menu|popup references a nonexistent menu rid ${String(args.rid)}`,
          )
        poppedMenu = menu
        mock.menu = { id: menu.id, items: menu.items.map((i) => ({ id: i.id })) }
        return null
      }
      case "plugin:clipboard-manager|write_text":
        mock.clipboard.push(String(args.text))
        return null
      case "plugin:opener|reveal_item_in_dir":
      case "plugin:opener|open_url":
        // opener plugin (Finder reveal / open URL): e2e has no system to
        // pop up; recording the call counts as success
        return null
      case "plugin:dialog|message": {
        // The real wire command of ask()/message() (plugin-dialog 2.8.1:
        // the JS side of ask assembles OkCancelCustom buttons then goes
        // through message; the plugin:dialog|ask from early 2.x docs
        // never existed on the wire). Contract: Rust returns the clicked
        // button's **label string**, and the JS side tests `=== okLabel`
        // — returning true would be judged as cancel
        const buttons = args.buttons as { OkCancelCustom?: [string, string] } | undefined
        return buttons?.OkCancelCustom?.[0] ?? true
      }
      case "window:set_focus":
      // Settings window open/retitle: e2e has no OS windows; recording
      // the call counts as success
      case "open_settings":
      case "window:set_title":
        return null
      case "engine_info":
        return state.engineInfo
      case "list_projects":
        return snapshot.projects
      case "read_accent_color":
        return null
      case "reduce_transparency":
        return false
      case "tail_logs":
        return []
      case "clear_project_logs":
        return null
      case "live_detail":
        return { metrics: [], processes: [], probes: [], events: [] }
      case "mcp_info":
        return { port: 0, token: "test-token", bin_path: "/noterm-mcp", bin_ready: true }
      case "path_is_dir":
        return true
      case "detect_project_command":
        return null
      case "detect_subprojects":
        return []
      case "set_locale":
        return null
      case "get_locale":
        return "en"
      case "get_network_settings":
        return {
          config: { mode: "auto", bypass: [], pass_to_services: false },
          effective_source: "shell_env",
          effective_address: "http://127.0.0.1:20501",
          auto_shell: "http://127.0.0.1:20501",
          auto_system: null,
        }
      case "set_network_settings":
        return null
      case "test_proxy":
        return { ok: true, elapsed_ms: 42, detail: null }
      case "restart_running_services":
        return { ok_count: 0, failed: [] }
      case "terminal_list":
        return {
          current: "Terminal",
          apps: [
            { id: "Terminal", name: "Terminal" },
            { id: "iTerm", name: "iTerm2" },
          ],
        }
      case "terminal_open":
      case "terminal_set_default":
        return null
      case "cli_snapshot":
        return {
          tools: snapshot.cliTools,
          seq: cliSeq,
          scanning: false,
          project_tools: snapshot.projectTools ?? [],
        }
      case "cli_rescan":
        return true
      case "cli_fetch_help":
        return "Usage: demo [options] <command>\n\nCommands:\n  start    Start demo\n  stop     Stop demo\n"
      case "cli_action_log":
        return null
      case "cli_check_updates": {
        // Mirror engine semantics: a landed single-tool check always
        // refreshes checked_at (set_latest always overwrites the
        // timestamp), which is what the frontend's landed-check keys
        // on — broadcasting the event without writing data would leave
        // the spinner correctly waiting until timeout
        const key = args.key === undefined || args.key === null ? null : String(args.key)
        if (key) {
          const entry = state.cliTools.find((e) => e.tool.key === key)
          if (entry) entry.tool.checked_at_ms = Date.now()
        }
        const seq = ++cliSeq
        setTimeout(() => mock.emit("cli-event", { seq }), 300)
        return null
      }
      case "cli_run_action":
      case "cli_run_user_command": {
        // Mirror engine behavior: after the result lands, broadcast
        // cli-event (the frontend refetches the snapshot and clears the
        // spinner). The delayed broadcast leaves an observable
        // "in progress" window — a synchronous emit would make the
        // spinner vanish the moment it appears. The update action
        // mirrors the engine's version write-back semantics (successful
        // upgrade → version catches up to latest, status flips to "up to
        // date") — the from → to aggregation in the Update-all result
        // row reads from this
        if (cmd === "cli_run_action" && args.action === "update") {
          const entry = state.cliTools.find((e) => e.tool.key === args.key)
          if (entry?.tool.latest) {
            entry.tool.version = entry.tool.latest
            entry.status = "up_to_date"
          }
        }
        const seq = ++cliSeq
        setTimeout(() => mock.emit("cli-event", { seq }), 300)
        return null
      }
      case "cli_set_user": {
        const entry = state.cliTools.find((e) => e.tool.key === args.key)
        if (!entry) throw new Error(`noterm-mock: cli_set_user unknown tool ${String(args.key)}`)
        const patch = args.patch as Record<string, unknown>
        // Aligned with the engine's newer protocol: empty string = clear
        // the note; attribution clearing goes through clear_attribution
        if (typeof patch.note === "string") {
          entry.note = patch.note.trim() === "" ? undefined : patch.note
        }
        if (patch.clear_attribution === true) {
          entry.tool.attribution = { kind: "unknown" }
        } else if (patch.attribution !== undefined) {
          entry.tool.attribution =
            patch.attribution === "mine"
              ? { kind: "manual" }
              : { kind: "manual", agent: "Claude Code" }
        }
        if (patch.pinned !== undefined) entry.pinned = Boolean(patch.pinned)
        if (patch.ignored !== undefined) {
          entry.status = patch.ignored ? "ignored" : "not_checked"
        }
        // Repo/custom commands: empty string clears; mirrors engine
        // semantics — binding a repo lights up checkable, a statusless
        // entry flips to "not checked" (the state machine is the
        // engine's single point; the mock only mimics its result shapes)
        if (typeof patch.repo_url === "string") {
          const v = patch.repo_url.trim()
          entry.repo_url = v === "" ? undefined : v
          entry.checkable = Boolean(entry.repo_url) || Boolean(entry.check_cmd)
          if (entry.repo_url && entry.status == null) entry.status = "not_checked"
        }
        if (typeof patch.check_cmd === "string") {
          entry.check_cmd = patch.check_cmd.trim() === "" ? undefined : patch.check_cmd
        }
        if (typeof patch.update_cmd === "string") {
          entry.update_cmd = patch.update_cmd.trim() === "" ? undefined : patch.update_cmd
        }
        // Manual override for Agent recognition: mirrors the engine's
        // snapshot merge (kind=agent → manual; kind=tool → vetoed to
        // undefined; clear → fall back to the automatic conclusion). The
        // automatic-conclusion backup hangs off the entry's _autoAgent
        // (a private field outside the protocol shape; structuredClone
        // carries it along, never rendered in the UI)
        const hidden = entry as { _autoAgent?: string | null }
        if (patch.kind === "agent" || patch.kind === "tool") {
          if (hidden._autoAgent === undefined) {
            hidden._autoAgent = entry.tool.agent_confidence ?? null
          }
          entry.kind = patch.kind
          entry.tool.agent_confidence = patch.kind === "agent" ? "manual" : undefined
        } else if (patch.clear_kind === true) {
          entry.kind = undefined
          entry.tool.agent_confidence = hidden._autoAgent ?? undefined
        }
        mock.emit("cli-event", { seq: ++cliSeq })
        return null
      }
      default:
        throw new Error(`noterm-mock: unimplemented command ${cmd}`)
    }
  }

  ;(window as unknown as Record<string, unknown>).__TAURI_INTERNALS__ = {
    metadata: { currentWindow: { label: "main" }, currentWebview: { label: "main" } },
    plugins: {},
    transformCallback(callback: (payload: unknown) => void) {
      const id = nextCbId++
      callbacks.set(id, callback)
      return id
    },
    unregisterCallback(id: number) {
      callbacks.delete(id)
    },
    invoke(cmd: string, args: Record<string, unknown>) {
      return Promise.resolve().then(() => dispatch(cmd, args ?? {}))
    },
  }
  ;(window as unknown as Record<string, unknown>).__notermMock = mock
}
