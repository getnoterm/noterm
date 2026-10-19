/**
 * Name matching for the agent reverse index (shared data-source function for
 * the tool-detail "tools installed by this agent" block and the sidebar
 * Agents roster counts). The reported name is a free-form string filled in by
 * the agent (the MCP-reported agent field, with no stable contract), so this
 * does **word-boundary-aware prefix matching** — after both sides are split
 * on non-alphanumerics and camelCase boundaries, the shorter word sequence
 * must align word-by-word with the **start** of the longer one (claude ↔
 * "Claude Code", qwen ↔ "Qwen Code", codex ↔ "Codex CLI"; within-word
 * prefixes also count: codex ↔ "codex-cli"). Brand-first is a hard
 * assumption: the vast majority of reported names lead with the brand
 * ("Claude Code", not "Code by Claude"), and cross-position claiming would
 * pull in false matches.
 *
 * Rejected mismatch forms:
 * - Sub-word containment: "go" ⊄ "cargo", "rg" ⊄ "Ripgrep" (no word relation
 *   after tokenization);
 * - Non-leading word: "code" ⊄ "Claude Code" (equal word form but not at the
 *   start — not enough to claim);
 * - Too short: either side < 2 chars ("c" can't claim anything).
 * The principle that false matches are caught by human eyes still holds —
 * this is tightening, not exactness.
 */
export function agentNameMatches(agentName: string, reported: string): boolean {
  if (agentName.trim().length < 2 || reported.trim().length < 2) return false
  const a = tokenize(agentName)
  const b = tokenize(reported)
  if (a.length === 0 || b.length === 0) return false
  const [short, long] = a.length <= b.length ? [a, b] : [b, a]
  return short.every((word, i) => wordMatches(word, long[i]))
}

/** Word alignment: exact equality, or one is a prefix of the other (shorter side ≥ 3 chars to avoid false matches) */
function wordMatches(x: string, y: string): boolean {
  if (x === y) return true
  const shorter = x.length < y.length ? x : y
  return shorter.length >= 3 && (x.startsWith(y) || y.startsWith(x))
}

/** Tokenize: camelCase boundaries + non-alphanumeric separators ("ClaudeCode 2.1" → claude/code/2/1) */
function tokenize(s: string): string[] {
  return s
    .replace(/([a-z0-9])([A-Z])/g, "$1 $2")
    .toLowerCase()
    .split(/[^a-z0-9]+/)
    .filter((w) => w.length > 0)
}
