import { listen } from "@tauri-apps/api/event"
import { defineStore } from "pinia"
import { computed, ref } from "vue"
import { api } from "@/lib/commands"
import type { LogEvent, LogLine } from "@/lib/types"

export type LogLevel = "info" | "warn" | "error"
/** 过滤档：全部 / stdout / stderr+错误（"报错"= stderr 流 ∪ 系统 error 级） */
export type LogFilter = "all" | "out" | "err"

/** 面板条目；project 字段是项目 id（渲染时经 projects.nameOf 解析名称）。
 *  stream 与 level 解耦：大量服务把常规日志打到 stderr，不能一律渲染成红色
 *  "错误"——err 流中性色展示，红色只留给系统级 error 事件 */
export interface LogEntry {
  time: string
  project: string
  level: LogLevel
  stream: "out" | "err" | "system"
  msg: string
}

/** 每项目内存环上限：详情页显示最后 200 条，留一倍过滤上下文；
 *  超出立即从环头丢弃——日志是"最近的上下文"，不是无限累积的档案 */
const PER_PROJECT_MAX = 500

function timestamp(tsMs?: number): string {
  const d = tsMs != null ? new Date(tsMs) : new Date()
  const p = (n: number) => String(n).padStart(2, "0")
  return `${p(d.getHours())}:${p(d.getMinutes())}:${p(d.getSeconds())}`
}

/** 右侧浮岛日志面板：订阅引擎 service-log 实时流；启动时经 tail_logs
 *  拉取各项目持久化的历史输出（引擎侧 1MB 截半压实，前端环按项目 500 条） */
export const useLogsStore = defineStore("logs", () => {
  const entries = ref<LogEntry[]>([])
  const filter = ref<LogFilter>("all")
  let inited = false
  /** 每项目条目计数（entries 是全项目扁平数组，环淘汰按项目算） */
  const counts = new Map<string, number>()

  const filtered = computed(() => {
    switch (filter.value) {
      case "out":
        return entries.value.filter((l) => l.stream === "out")
      case "err":
        return entries.value.filter((l) => l.stream === "err" || l.level === "error")
      default:
        return entries.value
    }
  })

  async function init() {
    if (inited) return
    inited = true
    await listen<LogEvent>("service-log", (e) => {
      const entry = serviceEntry(e.payload.project_id, e.payload.line)
      if (entry) append(entry)
    })
  }

  /** 每项目"已入面板"的行 seq 集合（滑动窗口）：订阅之后、回填 tail 之前
   *  产生的行会走两条通道到达（实时事件 + tail 快照都含它），按 seq 精确去重。
   *  不能用水位线（seq ≤ max 即丢）——回填的历史行 seq 天然更小，会被误杀 */
  const shownSeq = new Map<string, Set<number>>()
  const SHOWN_WINDOW = 1024

  /** 标记 seq 已入面板；重复到达返回 false。窗口裁剪按"当前 seq − 半窗"删旧，
   *  双通道并存的重复只发生在启动窗口内，1024 的余量绰绰有余 */
  function markShown(project: string, seq: number): boolean {
    let set = shownSeq.get(project)
    if (!set) {
      set = new Set()
      shownSeq.set(project, set)
    }
    if (set.has(seq)) return false
    set.add(seq)
    if (set.size > SHOWN_WINDOW) {
      const cutoff = seq - SHOWN_WINDOW / 2
      for (const s of set) {
        if (s < cutoff) set.delete(s)
      }
    }
    return true
  }

  /** 服务行 → 面板条目；重复到达（seq 已入面板）返回 null */
  function serviceEntry(project: string, line: LogLine): LogEntry | null {
    if (!markShown(project, line.seq)) return null
    return {
      time: timestamp(line.ts_ms),
      project,
      level: "info",
      stream: line.stream === "err" ? "err" : "out",
      msg: line.text,
    }
  }

  /** 启动回填：把引擎从日志文件加载的最近输出拉进内存（tail_logs 取每项目
   *  最后 500 条），按时间排序后并入——历史行带真实时间戳，重启不再失忆 */
  async function loadRecent(projectIds: string[]) {
    if (projectIds.length === 0) return
    const batches = await Promise.all(
      projectIds.map(async (id) => ({
        id,
        lines: await api.tailLogs(id, PER_PROJECT_MAX).catch(() => []),
      })),
    )
    const merged: { tsMs: number; entry: LogEntry }[] = []
    for (const { id, lines } of batches) {
      for (const l of lines) {
        const entry = serviceEntry(id, l)
        if (entry) merged.push({ tsMs: l.ts_ms, entry })
      }
    }
    merged.sort((a, b) => a.tsMs - b.tsMs)
    for (const { entry } of merged) append(entry)
  }

  /** 系统级提示（含操作结果反馈）；服务输出走 pushService */
  function push(project: string, level: LogLevel, msg: string) {
    append({ time: timestamp(), project, level, stream: "system", msg })
  }

  function append(entry: LogEntry) {
    entries.value.push(entry)
    const count = (counts.get(entry.project) ?? 0) + 1
    counts.set(entry.project, count)
    if (count <= PER_PROJECT_MAX) return
    // 淘汰该项目最旧的 (count - MAX) 条：其余项目的条目穿插其间，按索引精确剔除
    const drop = count - PER_PROJECT_MAX
    const idxs: number[] = []
    for (let i = 0; i < entries.value.length && idxs.length < drop; i++) {
      if (entries.value[i].project === entry.project) idxs.push(i)
    }
    for (let k = idxs.length - 1; k >= 0; k--) entries.value.splice(idxs[k], 1)
    counts.set(entry.project, PER_PROJECT_MAX)
  }

  /** 清空：带 id 只清该项目（内存 + 持久化文件），不带清全部视图 */
  function clear(projectId?: string) {
    if (projectId == null) {
      entries.value = []
      counts.clear()
      return
    }
    entries.value = entries.value.filter((l) => l.project !== projectId)
    counts.set(projectId, 0)
    void api.clearProjectLogs(projectId).catch(() => {})
  }

  return { entries, filter, filtered, init, loadRecent, push, clear }
})

/** 手写便捷别名：系统级提示（非服务输出） */
export function systemLog(store: ReturnType<typeof useLogsStore>, level: LogLevel, msg: string) {
  store.push("system", level, msg)
}
