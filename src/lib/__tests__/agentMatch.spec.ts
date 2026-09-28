import { describe, expect, it } from "vitest"
import { agentNameMatches } from "@/lib/agentMatch"

/** 反向索引名字匹配的边界矩阵（2026-09-28 评审 P2-4 收紧） */
describe("agentNameMatches", () => {
  it("命中：品牌词开头（整词或前缀）", () => {
    expect(agentNameMatches("claude", "Claude Code")).toBe(true)
    expect(agentNameMatches("claude", "claude-code")).toBe(true)
    expect(agentNameMatches("claude", "ClaudeCode 2.1")).toBe(true)
    expect(agentNameMatches("codex", "Codex")).toBe(true)
    expect(agentNameMatches("codex", "Codex CLI")).toBe(true)
    expect(agentNameMatches("qwen", "Qwen Code")).toBe(true)
    expect(agentNameMatches("gemini", "Gemini CLI")).toBe(true)
    expect(agentNameMatches("opencode", "opencode")).toBe(true)
    // 词内前缀（短者 ≥3）
    expect(agentNameMatches("codex", "codexlm")).toBe(true)
  })

  it("拒绝：子词包含（切词后无词关系）", () => {
    // 评审点名用例
    expect(agentNameMatches("go", "cargo")).toBe(false)
    // 旧子串互含会命中的收紧回归：rg ⊂ Ripgrep
    expect(agentNameMatches("rg", "Ripgrep")).toBe(false)
  })

  it("拒绝：词形相等但不在开头（跨位不认领）", () => {
    // 评审点名用例："code" ⊄ "Claude Code"
    expect(agentNameMatches("code", "Claude Code")).toBe(false)
    // 同构形态：品牌不在句首的上报名不认领（旧"互含"曾命中——收紧是有意
    // 的取舍：词级信息无法区分"OpenAI Codex"与"Claude Code"里的品牌词，
    // 跨位认领的误配代价高于漏配，归因详情仍可见上报名原文）
    expect(agentNameMatches("codex", "OpenAI Codex")).toBe(false)
  })

  it("拒绝：过短与空值", () => {
    expect(agentNameMatches("c", "Claude Code")).toBe(false)
    expect(agentNameMatches("claude", "x")).toBe(false)
    expect(agentNameMatches("claude", "")).toBe(false)
    expect(agentNameMatches("", "Claude Code")).toBe(false)
    expect(agentNameMatches("claude", "   ")).toBe(false)
  })

  it("拒绝：无关名字", () => {
    expect(agentNameMatches("claude", "Codex")).toBe(false)
    expect(agentNameMatches("dws", "Gemini CLI")).toBe(false)
  })
})
