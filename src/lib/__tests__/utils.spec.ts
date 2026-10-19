import { describe, expect, it } from "vitest"
import { formatDateTime, formatUptime, portOfUrl, shortPath } from "@/lib/utils"

describe("portOfUrl", () => {
  it("explicit port wins", () => {
    expect(portOfUrl("http://localhost:5173")).toBe("5173")
  })

  it("protocol default ports when no explicit port", () => {
    expect(portOfUrl("https://example.com")).toBe("443")
    expect(portOfUrl("http://example.com")).toBe("80")
  })

  it("invalid and missing input returns null", () => {
    expect(portOfUrl("not a url")).toBeNull()
    expect(portOfUrl(undefined)).toBeNull()
  })
})

describe("formatUptime", () => {
  it("three tiers: seconds / minutes-seconds / hours-minutes-seconds", () => {
    expect(formatUptime(1000, 43_000)).toBe("42s")
    expect(formatUptime(0, 304_000)).toBe("5m 04s")
    expect(formatUptime(0, 8_132_000)).toBe("2h 15m 32s")
  })

  it("negative values from clock rollback clamp to 0", () => {
    expect(formatUptime(5_000, 1_000)).toBe("0s")
  })
})

describe("formatDateTime", () => {
  it("outputs YYYY-MM-DD HH:mm:ss (local timezone)", () => {
    const d = new Date(2026, 7, 31, 9, 5, 3)
    expect(formatDateTime(d.getTime())).toBe("2026-08-31 09:05:03")
  })
})

describe("shortPath", () => {
  it("folds /Users/<name> to ~", () => {
    expect(shortPath("/Users/wuguofeng/code/tailr")).toBe("~/code/tailr")
  })

  it("returns as-is within budget", () => {
    expect(shortPath("/tmp", 46)).toBe("/tmp")
  })

  it("when overlong, drops segments from the front keeping the tail, with the …/ prefix", () => {
    const long = "/Users/wuguofeng/workspace/code/lab/tencent-rtc/tencent-im-web-voice-demo"
    const out = shortPath(long, 46)
    expect(out.startsWith("…/")).toBe(true)
    expect(out.endsWith("tencent-im-web-voice-demo")).toBe(true)
    expect(out.length).toBeLessThanOrEqual(46)
  })

  it("a single segment over budget is kept whole (left to CSS truncation as the fallback)", () => {
    const seg = `/Users/x/${"a".repeat(60)}`
    expect(shortPath(seg, 46)).toBe(`…/${"a".repeat(60)}`)
  })
})
