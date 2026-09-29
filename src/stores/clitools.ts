import { listen } from "@tauri-apps/api/event"
import { defineStore } from "pinia"
import { computed, ref } from "vue"
import type {
  CliActionLog,
  CliActionLogEvent,
  CliEntry,
  CliEvent,
  CliSnapshot,
  CliUserPatch,
  ProjectLocalTools,
} from "@/lib/cliTypes"
import { api } from "@/lib/commands"

/**
 * CLI 工具清单：引擎侧快照的唯一前端镜像（与 projects store 同构）。
 * 事件只带 seq：收到即全量重拉（清单小，不搞增量协议）；seq 单调丢弃乱序。
 */
export const useCliToolsStore = defineStore("clitools", () => {
  const tools = ref<CliEntry[]>([])
  const loaded = ref(false)
  /** Tools×Projects 依赖索引的项目侧视图（快照携带；项目详情「本地工具」
   *  区块数据源。每轮扫描重算——项目增删改后走下一轮扫描，MVP 不做实时） */
  const projectTools = ref<ProjectLocalTools[]>([])
  /** 扫描进行中：快照携带（引擎单点），rescan 触发时先乐观置真 */
  const scanning = ref(false)
  /** 进行中的动作（key → 动作；局部 spinner 与禁用态依据） */
  const runningActions = ref<Record<string, "update" | "uninstall" | "remove">>({})
  /** 最新版检查进行中（TitleBar 语境按钮的 spinner；事件回流即清） */
  const checking = ref(false)
  /** 动作输出尾巴（key → {kind, running, ok, text}）：实时事件追加，冷开经
   *  cliActionLog 补齐；工具消失时随快照清理。可见性不对称：执行中或上次
   *  失败才出卡，成功卡随 end 收起（结果由徽章位就近呈现） */
  const actionLogs = ref<
    Record<string, { kind: string; running: boolean; ok: boolean | null; text: string }>
  >({})
  /** 用户手动关掉失败卡的 key（下次动作 begin 时复位） */
  const dismissedActionLogs = new Set<string>()
  let inited = false
  let lastSeq = 0

  /** 可更新数量（状态栏计数与侧栏徽标） */
  const updatableCount = computed(
    () => tools.value.filter((t) => t.status === "update_available").length,
  )

  /** 识别出的 Agent 条目（工具快照的 agent_confidence 子集；人工 kind 已在
   *  引擎快照合并为终局值，这里只做子集过滤，判定单点在引擎）。侧栏
   *  「Agents」分组名录与工具详情的反向索引都以它为身份数据源 */
  const agents = computed(() => tools.value.filter((t) => t.tool.agent_confidence != null))

  /** 按来源计数（侧栏来源分组） */
  const sourceCounts = computed(() => {
    const counts = new Map<string, number>()
    for (const t of tools.value) {
      counts.set(t.tool.source, (counts.get(t.tool.source) ?? 0) + 1)
    }
    return counts
  })

  /** 项目详情「本地工具」：该项目的依赖里命中全局清单的工具（(key, name)[]；
   *  空 = 无命中，区块不渲染） */
  function localToolsOf(projectId: string): [string, string][] {
    return projectTools.value.find((p) => p.project_id === projectId)?.tools ?? []
  }

  function applyEvent(ev: CliEvent) {
    if (ev.seq > lastSeq) {
      lastSeq = ev.seq
      refresh().catch(() => {})
    }
  }

  /** 动作输出事件：begin（空文本+running）重置本地尾巴，其余追加；前端
   *  侧同样保尾巴防长输出撑爆内存 */
  function applyActionLogEvent(ev: CliActionLogEvent) {
    if (ev.running && ev.text === "") {
      // begin：重置尾巴，同时复位用户的手动关闭
      dismissedActionLogs.delete(ev.key)
      actionLogs.value[ev.key] = { kind: ev.kind, running: true, ok: null, text: "" }
      return
    }
    const base = actionLogs.value[ev.key] ?? {
      kind: ev.kind,
      running: ev.running,
      ok: ev.ok,
      text: "",
    }
    const text = (base.text + ev.text).slice(-64 * 1024)
    actionLogs.value[ev.key] = { kind: base.kind, running: ev.running, ok: ev.ok, text }
  }

  /** 失败卡的手动关闭（仅影响显示，不动留档） */
  function dismissActionLog(key: string) {
    dismissedActionLogs.add(key)
    delete actionLogs.value[key]
  }

  /** 详情页冷开补齐：本地没有尾巴（如刚启动/事件积压丢块）时拉引擎留档 */
  async function backfillActionLog(key: string) {
    if (actionLogs.value[key]) return
    try {
      const log: CliActionLog | null = await api.cliActionLog(key)
      // 成功过的留档不建卡（结局已由徽章位呈现）；执行中/失败才露面
      if (log && (log.running || log.ok === false)) {
        actionLogs.value[key] = {
          kind: log.kind,
          running: log.running,
          ok: log.ok,
          text: log.text,
        }
      }
    } catch {
      /* 非 Tauri 环境静默 */
    }
  }

  async function init() {
    if (inited) return
    inited = true
    await listen<CliEvent>("cli-event", (e) => applyEvent(e.payload))
    await listen<CliActionLogEvent>("cli-action-log", (e) => applyActionLogEvent(e.payload))
    await refresh()
  }

  async function refresh() {
    const snap: CliSnapshot = await api.cliSnapshot()
    // 事件驱动的重拉可能与并发的命令回推交错：seq 回退的快照直接丢弃
    if (snap.seq < lastSeq) return
    lastSeq = snap.seq
    tools.value = snap.tools
    projectTools.value = snap.project_tools ?? []
    scanning.value = snap.scanning
    runningActions.value = snap.running_actions ?? {}
    // 消失工具的动作输出尾巴一并清（不比工具活得久）
    const live = new Set(snap.tools.map((t) => t.tool.key))
    for (const k of Object.keys(actionLogs.value)) {
      if (!live.has(k)) delete actionLogs.value[k]
    }
    loaded.value = true
    // 任何清单事件回流（含最新版写入）都视作检查动作已落地
    if (snap.seq > 0) checking.value = false
  }

  /** 触发后台重扫（防重入；结果经 cli-event 回流，scanning 随快照清零） */
  async function rescan() {
    scanning.value = true
    try {
      await api.cliRescan()
    } catch {
      scanning.value = false
    }
  }

  /** 查询最新版本（网络动作显式触发；结果经 cli-event 回流清 checking）。
   *  传 key 只查该工具（卡片/详情的局部 spinner 由调用方自管，不动全局）；
   *  缺省查全部（TitleBar ⟳ 走全局 checking） */
  async function checkUpdates(key?: string) {
    if (!key) checking.value = true
    try {
      await api.cliCheckUpdates(key)
    } catch (e) {
      if (!key) checking.value = false
      throw e
    }
    // 兜底：网络慢于 20s 时别让按钮永远转下去
    setTimeout(() => {
      checking.value = false
    }, 20_000)
  }

  /** 人工层写入后引擎会广播 cli-event，无需本地乐观更新 */
  async function setUser(key: string, patch: CliUserPatch) {
    await api.cliSetUser(key, patch)
  }

  /** 执行动作（更新/卸载/独立工具删除）：进度经事件回流（runningActions），
   *  错误抛给调用方 toast */
  async function runAction(key: string, action: "update" | "uninstall" | "remove") {
    await api.cliRunAction(key, action)
  }

  /** 执行人工层自定义命令（检查/升级）；check 返回结果文本供展示 */
  async function runUserCommand(key: string, kind: "check" | "update") {
    return api.cliRunUserCommand(key, kind)
  }

  return {
    tools,
    loaded,
    scanning,
    runningActions,
    checking,
    actionLogs,
    projectTools,
    applyActionLogEvent,
    backfillActionLog,
    dismissActionLog,
    updatableCount,
    sourceCounts,
    agents,
    localToolsOf,
    init,
    refresh,
    applyEvent,
    rescan,
    checkUpdates,
    setUser,
    runAction,
    runUserCommand,
  }
})
