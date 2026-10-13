/**
 * 「全部更新」（0.9.1 ②）的纯逻辑：可更新集计算 + 串行推进 + 结果聚合。
 * 与组件解耦（CliToolsPane 只做状态机编排与 i18n 文案组装），状态机可单测。
 *
 * 行为权威：0.9.1 迭代规划 §三 §四——确认后逐个串行调用既有单工具更新动作
 * （前端不并发发起；引擎同源队列是第二道兜底，见迭代规划 §二），单个失败
 * 不阻塞后续，from→to 从动作前后 store 里的版本取。
 */
import type { CliEntry } from "./cliTypes"

/** 动作来源矩阵的前端镜像（真源在 engine cli/action.rs；与 CliToolsPane 的
 *  UPDATE_SOURCES 同一份语义）——批量更新的资格 = 行内更新按钮的资格 */
const UPDATE_SOURCES = new Set(["homebrew", "npm", "pnpm", "bun", "cargo", "npx"])

/** 单工具更新资格（行内更新按钮同一判定）：包管理器升级通道或自配升级命令；
 *  CLI 缺失（cli_missing）的条目无可更新——配置还在、本体不在 */
export function canUpdateEntry(entry: CliEntry): boolean {
  if (entry.tool.cli_missing === true) return false
  return (
    entry.update_cmd !== undefined ||
    (entry.status === "update_available" &&
      UPDATE_SOURCES.has(entry.tool.source) &&
      !!entry.tool.package)
  )
}

/** 批量更新的可更新集（保持清单顺序 = 执行顺序）。传入哪份清单由调用方定——
 *  2026-10-13 作用域二次裁定：CliToolsPane 传当前侧栏视图清单（批量集 =
 *  视图内可更新条目），本函数只管资格过滤，保持纯函数可测 */
export function updateAllBatch(tools: CliEntry[]): CliEntry[] {
  return tools.filter((e) => e.status === "update_available" && canUpdateEntry(e))
}

/** 批内队列项（确认时刻的快照：key + 展示名 + 动作前版本） */
export interface UpdateAllItem {
  key: string
  name: string
  version?: string
}

export function toUpdateAllItem(entry: CliEntry): UpdateAllItem {
  return { key: entry.tool.key, name: entry.tool.name, version: entry.tool.version }
}

/** 单个工具的批量更新结局（结果行聚合的数据源） */
export interface UpdateAllOutcome {
  key: string
  name: string
  /** 动作前版本（确认时刻快照） */
  from?: string
  /** 动作后版本（动作落地刷新后读取；失败 = undefined） */
  to?: string
  ok: boolean
  /** 失败原因短语（原始错误文本；展示层负责本地化兜底） */
  reason?: string
}

/** 错误 → 短语（Error.message / 字符串原样；其余形状不给理由） */
export function errorReason(e: unknown): string | undefined {
  if (e instanceof Error) return e.message
  if (typeof e === "string") return e
  return undefined
}

/**
 * 串行推进批量更新：逐个 await runOne（不并发），单个失败不阻塞后续；
 * 每个动作完成后经 readVersionAfter 取动作后版本（调用方负责先刷新再读）。
 * onProgress 在每个项开始时回调（0 起始下标，驱动「正在更新 …（i/n）」）。
 */
export async function runUpdateAllSerial(
  items: UpdateAllItem[],
  runOne: (key: string) => Promise<void>,
  readVersionAfter: (key: string) => string | undefined,
  onProgress?: (index: number) => void,
): Promise<UpdateAllOutcome[]> {
  const outcomes: UpdateAllOutcome[] = []
  for (let i = 0; i < items.length; i++) {
    const item = items[i]
    onProgress?.(i)
    try {
      await runOne(item.key)
      outcomes.push({
        key: item.key,
        name: item.name,
        from: item.version,
        to: readVersionAfter(item.key),
        ok: true,
      })
    } catch (e) {
      outcomes.push({
        key: item.key,
        name: item.name,
        from: item.version,
        to: undefined,
        ok: false,
        reason: errorReason(e),
      })
    }
  }
  return outcomes
}
