import type { CliSource } from "@/lib/cliTypes"
import type { MessageKey } from "@/lib/i18n"

/**
 * Single authoritative table of CLI source identity metadata: one color per
 * source, never reused; the npm family (npm/pnpm/bun) shares npm red — one
 * identity. All consuming components (CliToolsPane, ProjectSidebar, …) must
 * read from here instead of keeping their own copies.
 *
 * Note: text-* and bg-* class names must be spelled out verbatim — Tailwind
 * v4 collects class names from source literals, and classes assembled from
 * template strings are never generated, so we can't store one color name and
 * derive the variants.
 */
export interface CliSourceMeta {
  label: MessageKey
  /** Dot background color for sidebar source groups (the sole carrier of the
   *  source identity color — dense rows and detail-table source lines are
   *  plain text, see the v5 source-color usage notes; npm red is kin to the
   *  error red and would read as a warning if used as text color) */
  dot: string
}

const META: Record<CliSource, CliSourceMeta> = {
  homebrew: { label: "cli.srcHomebrew", dot: "bg-src-brew" },
  npm: { label: "cli.srcNpm", dot: "bg-src-npm" },
  pnpm: { label: "cli.srcPnpm", dot: "bg-src-npm" },
  bun: { label: "cli.srcBun", dot: "bg-src-npm" },
  cargo: { label: "cli.srcCargo", dot: "bg-src-cargo" },
  pipx: { label: "cli.srcPipx", dot: "bg-src-plain" },
  go: { label: "cli.srcGo", dot: "bg-src-plain" },
  npx: { label: "cli.srcNpx", dot: "bg-src-plain" },
  standalone: { label: "cli.srcStandalone", dot: "bg-src-plain" },
  unknown: { label: "cli.srcUnknown", dot: "bg-src-plain" },
}

/** Candidate order for sidebar source groups (unknown never forms its own
 *  group: an unknown source has no filtering value, and cliSourceGroupTag
 *  folds it into the "standalone" group) */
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

/** Source metadata; future engine-side enum additions (strings unknown to
 *  the frontend) fall back to unknown */
export function cliSourceMeta(source: string): CliSourceMeta {
  return META[source as CliSource] ?? META.unknown
}

/** Alignment key consistent with the sidebar source grouping: used for src:<tag>
 *  filters, unknown maps to standalone */
export function cliSourceGroupTag(source: string): string {
  return CLI_SOURCE_GROUP_ORDER.includes(source as CliSource) ? source : "standalone"
}
