import type { CliSource } from "@/lib/cliTypes"
import type { MessageKey } from "@/lib/i18n"

/**
 * CLI 来源身份元数据（模块 G）的唯一权威表：一源一色不复用，npm 系
 * （npm/pnpm/bun）共用 npm 红——同一身份。此前 CliToolsPane 与
 * ProjectSidebar 各写一份映射，pnpm/bun 在侧栏圆点漂成 plain 灰
 * （2026-09-27 评审修复），三处消费点一律从这里取。
 *
 * 注意：text-* 与 bg-* 前缀的类名必须逐字写全——Tailwind v4 按源码字面量收集
 * 类名，模板字符串拼接出来的类不会被生成，不能只存一个色名再派生。
 */
export interface CliSourceMeta {
  label: MessageKey
  /** 详情表来源行的文字色 */
  text: string
  /** 侧栏来源分组的圆点底色 */
  dot: string
}

const META: Record<CliSource, CliSourceMeta> = {
  homebrew: { label: "cli.srcHomebrew", text: "text-src-brew", dot: "bg-src-brew" },
  npm: { label: "cli.srcNpm", text: "text-src-npm", dot: "bg-src-npm" },
  pnpm: { label: "cli.srcPnpm", text: "text-src-npm", dot: "bg-src-npm" },
  bun: { label: "cli.srcBun", text: "text-src-npm", dot: "bg-src-npm" },
  cargo: { label: "cli.srcCargo", text: "text-src-cargo", dot: "bg-src-cargo" },
  pipx: { label: "cli.srcPipx", text: "text-src-plain", dot: "bg-src-plain" },
  go: { label: "cli.srcGo", text: "text-src-plain", dot: "bg-src-plain" },
  npx: { label: "cli.srcNpx", text: "text-src-plain", dot: "bg-src-plain" },
  standalone: { label: "cli.srcStandalone", text: "text-src-plain", dot: "bg-src-plain" },
  unknown: { label: "cli.srcUnknown", text: "text-src-plain", dot: "bg-src-plain" },
}

/** 侧栏来源分组的候选序（unknown 不成组：未知来源无筛选价值，
 *  经 cliSourceGroupTag 归入「独立安装」组） */
export const CLI_SOURCE_GROUP_ORDER: readonly CliSource[] = [
  "homebrew",
  "npm",
  "pnpm",
  "bun",
  "cargo",
  "pipx",
  "go",
  "npx",
  "standalone",
]

/** 来源元数据；引擎将来新增枚举（前端未知字符串）按 unknown 兜底 */
export function cliSourceMeta(source: string): CliSourceMeta {
  return META[source as CliSource] ?? META.unknown
}

/** 与侧栏来源分组一致的对齐键：src:<tag> 筛选用，unknown 归 standalone */
export function cliSourceGroupTag(source: string): string {
  return CLI_SOURCE_GROUP_ORDER.includes(source as CliSource) ? source : "standalone"
}
