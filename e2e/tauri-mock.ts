/**
 * Tauri IPC mock：在浏览器（Playwright headless）里驱动真实前端产物，
 * 不需要 Tauri 壳。原理——`@tauri-apps/api` 的所有 invoke/event 最终都
 * 走 `window.__TAURI_INTERNALS__`（invoke / transformCallback / metadata），
 * 在应用 bundle 执行前注入本 mock 即可无缝接管。
 *
 * 测试侧钩子 `window.__notermMock`：
 * - `emit(event, payload)`：模拟 Rust 侧事件广播（service-event / cli-event…）
 * - `invoked`：全部 invoke 调用记录（断言"单工具检查携带 key"等 IPC 合同）
 * - `clipboard`：剪贴板写入记录（断言就近反馈的复制内容）
 * - `menu`：当前弹出中的原生菜单（条目 id 列表）；`clickMenuItem(id)` 模拟
 *   点击条目（经动作通道投递，链路同真实 muda → MenuChannels → Channel）
 * - `state`：可变数据源（cli_set_user 会真的改它，事件回流后 UI 反映）
 *
 * 未实现的命令直接 reject——漏 mock 会在测试里红出来，而不是静默 null。
 */
import type { CliEntry, ProjectLocalTools } from "../src/lib/cliTypes"
import type { ServiceSnapshot } from "../src/lib/types"

/** 浏览器侧可序列化的数据源（fixture 在测试里构造） */
export interface MockState {
  engineInfo: string
  projects: ServiceSnapshot[]
  cliTools: CliEntry[]
  /** Tools×Projects 依赖索引的项目侧视图（cli 快照携带；可选向后兼容） */
  projectTools?: ProjectLocalTools[]
}

/**
 * 该函数经 context.addInitScript(fn, state) 序列化后运行在每个新文档里：
 * 除 state 参数外不得引用任何外部标识符（闭包不会被带上）。
 */
export function installTauriMock(state: MockState): void {
  const callbacks = new Map<number, (payload: unknown) => void>()
  const listeners: Array<{ event: string; handlerId: number; eventId: number }> = []
  let nextCbId = 1
  let nextEventId = 1
  let cliSeq = 1

  // ---- 原生菜单（plugin:menu|*）----
  // 按真实 wire 合同建模（@tauri-apps/api 2.12）：Channel 序列化为
  // "__CHANNEL__:<transformCallback id>"，Rust 侧 send = 向该回调投递
  // { index, message }。动作通道注册表对应 tauri 的 MenuChannels。
  interface MockMenuItem {
    id: string
    /** 动作通道的 transformCallback id；null = 通道已被移除（点击落空） */
    channel: number | null
    channelSeq: number
  }
  const itemResources = new Map<number, MockMenuItem>()
  const menuResources = new Map<number, { id: string; items: MockMenuItem[] }>()
  let nextRid = 1
  /** 当前弹出中的菜单（popupNativeMenu 一次只挂一个；close 后置 null） */
  let poppedMenu: { id: string; items: MockMenuItem[] } | null = null
  const parseChannel = (v: unknown): number | null => {
    // mock 的 invoke 不走真实 IPC 的 JSON 序列化：args 里的 Channel 是实例，
    // 按 @tauri-apps/api 的 toJSON（__TAURI_TO_IPC_KEY__）契约先归一成
    // "__CHANNEL__:<transformCallback id>" 再解析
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
    /** 当前弹出中的原生菜单（条目 id 列表），无弹出菜单时为 null */
    menu: null as { id: string; items: Array<{ id: string }> } | null,
    /** 模拟用户点击原生菜单条目：经动作通道投递条目 id（真实链路 =
     *  muda MenuEvent → tauri MenuChannels → Channel → 前端回调）。
     *  通道已被移除（tauri 2.12.1 #16229 回归语义，见 plugin:menu|new）时抛错 */
    clickMenuItem(itemId: string) {
      const entry = poppedMenu?.items.find((i) => i.id === itemId)
      if (!entry) {
        throw new Error(`noterm-mock: 弹出菜单中没有条目 ${itemId}`)
      }
      if (entry.channel === null) {
        throw new Error(
          `noterm-mock: 条目 ${itemId} 的动作通道已被移除（tauri#16229 回归语义：内联配置条目的通道随临时 drop 反注册）`,
        )
      }
      const cb = callbacks.get(entry.channel)
      if (!cb) throw new Error(`noterm-mock: 条目 ${itemId} 的动作通道回调不存在`)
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
        // Resource.close()：前端持有的条目/菜单实例销毁（popupNativeMenu 在
        // 新弹窗前整体关闭上一个）。tauri 2.12.1 起条目 drop 会反注册动作
        // 通道——已关条目从弹出菜单视图里摘除，后续点击不再投递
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
        // 真实合同：invoke('plugin:menu|new', { kind, options, handler }) → [rid, id]。
        // options.items 里实例条目是 [rid, kind] 数组；内联配置带 handler 通道；
        // 分隔线是 { item: "Separator" }。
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
              // 实例条目（MenuItem.new 建好后交给 Menu.new）：通道随资源常驻
              const ref = itemResources.get(Number(raw[0]))
              if (!ref) throw new Error(`noterm-mock: menu|new 引用了不存在的条目 rid ${raw[0]}`)
              items.push(ref)
            } else if (raw && typeof raw === "object" && "item" in (raw as object)) {
              // Predefined（分隔线等）：无动作通道
            } else if (raw && typeof raw === "object") {
              // tauri 2.12.1 回归语义（tauri#16229）：内联配置条目在命令收尾被
              // 临时 drop，新增的 remove_menu_channel 顺手移除刚注册的动作通道
              // ——条目能显示、点击落空。mock 按此建模（channel 置 null）；
              // 升级到含修复 #16231 的版本后应改为保留通道
              const inline = raw as { id?: string }
              items.push({ id: inline.id ?? `item-${nextRid++}`, channel: null, channelSeq: 0 })
            }
          }
          menuResources.set(rid, { id: resId, items })
          return [rid, resId]
        }
        if (kind === "MenuItem" || kind === "Check" || kind === "Icon") {
          // 独立创建的条目：动作挂在命令级 handler（Channel），资源进表后常驻
          const item: MockMenuItem = {
            id: resId,
            channel: parseChannel(args.handler),
            channelSeq: 0,
          }
          itemResources.set(rid, item)
          return [rid, resId]
        }
        if (kind === "Predefined") return [rid, resId]
        throw new Error(`noterm-mock: menu|new 未知条目类型 ${kind}`)
      }
      case "plugin:menu|popup": {
        // 真实合同：popupPromise 在菜单弹出即 resolve；点击条目经通道异步投递
        const menu = menuResources.get(Number(args.rid))
        if (!menu)
          throw new Error(`noterm-mock: menu|popup 引用了不存在的菜单 rid ${String(args.rid)}`)
        poppedMenu = menu
        mock.menu = { id: menu.id, items: menu.items.map((i) => ({ id: i.id })) }
        return null
      }
      case "plugin:clipboard-manager|write_text":
        mock.clipboard.push(String(args.text))
        return null
      case "plugin:opener|reveal_item_in_dir":
      case "plugin:opener|open_url":
        // opener 插件（Finder 显示 / 打开访问入口）：e2e 无系统可弹，记调用即成功
        return null
      case "plugin:dialog|message": {
        // ask()/message() 的真实 wire 命令（plugin-dialog 2.8.1：JS 侧 ask
        // 组装 OkCancelCustom 按钮后走 message；2.x 早期文档的
        // plugin:dialog|ask 从未存在于 wire 上）。合同：Rust 返回被点按钮的
        // **标签字符串**，JS 侧按 `=== okLabel` 判真——返回 true 会被判为取消
        const buttons = args.buttons as { OkCancelCustom?: [string, string] } | undefined
        return buttons?.OkCancelCustom?.[0] ?? true
      }
      case "window:set_focus":
      // 设置独立窗口打开/改标题：e2e 无 OS 窗口，记调用即成功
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
        return "zh"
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
        // 模拟引擎语义：单工具检查落地必刷 checked_at（set_latest 恒盖时间戳），
        // 前端的落地判定以此为据——不写数据只广播事件，spinner 会正确地等到超时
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
        // 模拟引擎行为：结果落盘后广播 cli-event（前端据此重拉快照清 spinner）。
        // 延迟广播留出可观测的"进行中"窗口——同步 emit 会让 spinner 出现即消失。
        // update 动作镜像引擎的版本回填语义（升级成功 → 版本追平 latest、状态
        // 翻「已是最新」）——Update all 结果行的 from → to 聚合以此为数据源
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
        if (!entry) throw new Error(`noterm-mock: cli_set_user 未知工具 ${String(args.key)}`)
        const patch = args.patch as Record<string, unknown>
        // 与 engine 新协议对齐：空串 = 清除备注；归因清除走 clear_attribution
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
        // 仓库/自定义命令（P1 循环 C 起仓库绑定进入闭环测试）：空串清除，
        // 镜像引擎语义——绑定仓库即 checkable 亮起、无状态条目翻「未检查」
        //（状态机是引擎单点，mock 只模拟其结果形状）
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
        // Agent 识别的人工兜底：镜像引擎快照合并（kind=agent → manual；
        // kind=tool → 一票否决为 undefined；clear → 回退自动结论）。自动结论
        // 备份挂在条目的 _autoAgent（协议形状外的私有字段，structuredClone
        // 原样带上，不进 UI 渲染）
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
        throw new Error(`noterm-mock: 未实现的命令 ${cmd}`)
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
