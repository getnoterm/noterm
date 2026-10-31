/**
 * Pure logic for "update all": updatable-set computation + serial
 * advancement + outcome aggregation. Decoupled from components (CliToolsPane
 * only does state-machine orchestration and i18n copy assembly), so the
 * state machine is unit-testable.
 *
 * Behavior authority: the iteration plan §3/§4 — after confirmation, the
 * existing single-tool update action is called serially, one at a time (the
 * frontend never fires concurrently; the engine's same-origin queue is a
 * second line of defense, see the iteration plan §2). A single failure
 * doesn't block the rest; from→to are read from the store's versions before
 * and after the action.
 */
import type { CliEntry } from "./cliTypes"

/** Frontend mirror of the action-source matrix (the real source lives in
 *  engine cli/action.rs; same semantics as CliToolsPane's UPDATE_SOURCES) —
 *  eligibility for batch update = eligibility of the inline update button */
const UPDATE_SOURCES = new Set(["homebrew", "npm", "pnpm", "bun", "cargo", "npx"])

/** Single-tool update eligibility (the same verdict as the inline update
 *  button): a package-manager upgrade channel or a self-configured update
 *  command; entries with a missing CLI (cli_missing) have nothing to update
 *  — config present, binary gone */
export function canUpdateEntry(entry: CliEntry): boolean {
  if (entry.tool.cli_missing === true) return false
  return (
    entry.update_cmd !== undefined ||
    (entry.status === "update_available" &&
      UPDATE_SOURCES.has(entry.tool.source) &&
      !!entry.tool.package)
  )
}

/** The updatable set for a batch update (list order preserved = execution
 *  order). Which list to pass is the caller's call — CliToolsPane passes the
 *  current sidebar view's list (batch set = updatable entries within the
 *  view); this function only does eligibility filtering and stays a pure,
 *  testable function */
export function updateAllBatch(tools: CliEntry[]): CliEntry[] {
  return tools.filter((e) => e.status === "update_available" && canUpdateEntry(e))
}

/** Queue item within a batch (snapshot at confirmation time: key + display
 *  name + pre-action version) */
export interface UpdateAllItem {
  key: string
  name: string
  version?: string
}

export function toUpdateAllItem(entry: CliEntry): UpdateAllItem {
  return { key: entry.tool.key, name: entry.tool.name, version: entry.tool.version }
}

/** Batch-update outcome for a single tool (data source for the results row
 *  aggregation) */
export interface UpdateAllOutcome {
  key: string
  name: string
  /** Pre-action version (snapshot at confirmation time) */
  from?: string
  /** Post-action version (read after the action lands and the store
   *  refreshes; undefined on failure) */
  to?: string
  ok: boolean
  /** Failure reason phrase (raw error text; the display layer handles the
   *  localization fallback) */
  reason?: string
}

/** Error → phrase (Error.message / strings as-is; other shapes get no reason) */
export function errorReason(e: unknown): string | undefined {
  if (e instanceof Error) return e.message
  if (typeof e === "string") return e
  return undefined
}

/**
 * Advance the batch update serially: await runOne one at a time (no
 * concurrency); a single failure doesn't block the rest. After each action,
 * readVersionAfter fetches the post-action version (the caller must refresh
 * before reading). onProgress fires as each item starts (0-based index,
 * driving the "updating … (i/n)" display). describeError turns a rejection
 * into the row's reason phrase (default: Error.message / string only — the
 * engine's coded errors need the caller's localizer, see tError).
 */
export async function runUpdateAllSerial(
  items: UpdateAllItem[],
  runOne: (key: string) => Promise<void>,
  readVersionAfter: (key: string) => string | undefined,
  onProgress?: (index: number) => void,
  describeError: (e: unknown) => string | undefined = errorReason,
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
        reason: describeError(e),
      })
    }
  }
  return outcomes
}
