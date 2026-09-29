/**
 * Agent 反向索引的名字匹配（工具详情「由此 Agent 安装的工具」区块与侧栏
 * Agents 名录计数共用的数据源函数）。上报名是 Agent 自由填写的字符串
 * （MCP 上报的 agent 字段，无稳定契约），这里做**词边界感知的前缀匹配**
 * ——两侧按非字母数字字符与驼峰边界切词后，短词序列逐词对齐长词序列的
 * **开头**（claude ↔ "Claude Code"、qwen ↔ "Qwen Code"、codex ↔ "Codex
 * CLI"；词内前缀也认，codex ↔ "codex-cli"）。品牌词开头是硬假设：上报名
 * 把品牌放句首是绝大多数（"Claude Code" 而非 "Code by Claude"），跨位认领
 * 会收进误配。
 *
 * 拒绝的误配形态（2026-09-28 评审收紧，取代此前的子串互含）：
 * - 子词包含："go" ⊄ "cargo"、"rg" ⊄ "Ripgrep"（切词后无词关系）；
 * - 非开头词："code" ⊄ "Claude Code"（词形相等但不在开头，不足以认领）；
 * - 过短：任一侧 <2 字符（"c" 认领不了任何东西）。
 * 误配由人眼兜底的原则不变——这里是收紧不是精确化。
 */
export function agentNameMatches(agentName: string, reported: string): boolean {
  if (agentName.trim().length < 2 || reported.trim().length < 2) return false
  const a = tokenize(agentName)
  const b = tokenize(reported)
  if (a.length === 0 || b.length === 0) return false
  const [short, long] = a.length <= b.length ? [a, b] : [b, a]
  return short.every((word, i) => wordMatches(word, long[i]))
}

/** 单词对齐：整词相等，或一方是另一方的前缀（短者 ≥3 字符防误配） */
function wordMatches(x: string, y: string): boolean {
  if (x === y) return true
  const shorter = x.length < y.length ? x : y
  return shorter.length >= 3 && (x.startsWith(y) || y.startsWith(x))
}

/** 切词：驼峰边界 + 非字母数字分隔（"ClaudeCode 2.1" → claude/code/2/1） */
function tokenize(s: string): string[] {
  return s
    .replace(/([a-z0-9])([A-Z])/g, "$1 $2")
    .toLowerCase()
    .split(/[^a-z0-9]+/)
    .filter((w) => w.length > 0)
}
