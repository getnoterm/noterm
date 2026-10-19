import { describe, expect, it } from "vitest"
import { agentNameMatches } from "@/lib/agentMatch"

/** Boundary matrix for reverse-index name matching */
describe("agentNameMatches", () => {
  it("matches: brand word leading (whole word or prefix)", () => {
    expect(agentNameMatches("claude", "Claude Code")).toBe(true)
    expect(agentNameMatches("claude", "claude-code")).toBe(true)
    expect(agentNameMatches("claude", "ClaudeCode 2.1")).toBe(true)
    expect(agentNameMatches("codex", "Codex")).toBe(true)
    expect(agentNameMatches("codex", "Codex CLI")).toBe(true)
    expect(agentNameMatches("qwen", "Qwen Code")).toBe(true)
    expect(agentNameMatches("gemini", "Gemini CLI")).toBe(true)
    expect(agentNameMatches("opencode", "opencode")).toBe(true)
    // Within-word prefix (shorter side ≥ 3)
    expect(agentNameMatches("codex", "codexlm")).toBe(true)
  })

  it("rejects: sub-word containment (no word relation after tokenization)", () => {
    // Case called out in review
    expect(agentNameMatches("go", "cargo")).toBe(false)
    // Tightening regression that the old substring-containment rule would
    // have matched: rg ⊂ Ripgrep
    expect(agentNameMatches("rg", "Ripgrep")).toBe(false)
  })

  it("rejects: equal word form not in the leading position (no cross-position claiming)", () => {
    // Case called out in review: "code" ⊄ "Claude Code"
    expect(agentNameMatches("code", "Claude Code")).toBe(false)
    // Isomorphic shape: reported names with the brand not leading are not
    // claimed (the old "containment" rule matched these — the tightening is
    // a deliberate trade-off: word-level information can't distinguish the
    // brand word in "OpenAI Codex" from "Claude Code"; the cost of
    // cross-position false positives outweighs missed matches, and the
    // attribution detail still shows the raw reported name)
    expect(agentNameMatches("codex", "OpenAI Codex")).toBe(false)
  })

  it("rejects: too short and empty values", () => {
    expect(agentNameMatches("c", "Claude Code")).toBe(false)
    expect(agentNameMatches("claude", "x")).toBe(false)
    expect(agentNameMatches("claude", "")).toBe(false)
    expect(agentNameMatches("", "Claude Code")).toBe(false)
    expect(agentNameMatches("claude", "   ")).toBe(false)
  })

  it("rejects: unrelated names", () => {
    expect(agentNameMatches("claude", "Codex")).toBe(false)
    expect(agentNameMatches("dws", "Gemini CLI")).toBe(false)
  })
})
