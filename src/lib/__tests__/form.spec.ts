import { describe, expect, it } from "vitest"
import { parseEnvLines, parseTags, validateForm } from "@/lib/form"

describe("parseEnvLines", () => {
  it("parses KEY=VALUE lines", () => {
    expect(parseEnvLines("A=1\nB=two")).toEqual({ A: "1", B: "two" })
  })

  it("skips blank lines, comments, and lines without '='; values may contain '='", () => {
    expect(parseEnvLines("\n# comment\nBAD\nURL=http://x?a=b")).toEqual({
      URL: "http://x?a=b",
    })
  })

  it("keys take effect after trimming whitespace", () => {
    expect(parseEnvLines("  KEY = value ")).toEqual({ KEY: "value" })
  })
})

describe("parseTags", () => {
  it("separates on ASCII/full-width commas and the enumeration comma; trims and dedupes", () => {
    expect(parseTags("frontend, site、api，frontend")).toEqual(["frontend", "site", "api"])
  })

  it("empty input returns an empty array", () => {
    expect(parseTags("  ")).toEqual([])
  })
})

describe("validateForm", () => {
  const base = {
    name: " Website ",
    note: " tailr backend service ",
    path: " /tmp/site ",
    command: " npm run dev ",
    envRaw: "A=1",
    url: "",
    restart: "never" as const,
    tags: ["web", "site"],
  }

  it("missing name returns the i18n error key", () => {
    expect(validateForm({ ...base, name: " " })).toEqual({ error: "errors.nameRequired" })
  })

  it("missing path / missing command return their error keys", () => {
    expect(validateForm({ ...base, path: "" })).toEqual({ error: "errors.pathRequired" })
    expect(validateForm({ ...base, command: "" })).toEqual({ error: "errors.commandRequired" })
  })

  it("access URL must start with http(s)://", () => {
    expect(validateForm({ ...base, url: "localhost:3000" })).toEqual({
      error: "errors.urlFormat",
    })
  })

  it("valid input parses into a normalized project input (url/tags spread conditionally)", () => {
    const result = validateForm(base)
    if (!("input" in result)) throw new Error("expected a success result")
    expect(result.input).toEqual({
      name: "Website",
      note: "tailr backend service",
      path: "/tmp/site",
      command: "npm run dev",
      env: { A: "1" },
      restart: "never",
      tags: ["web", "site"],
    })

    const minimal = validateForm({
      ...base,
      tags: [],
      url: "http://localhost:3000",
      openWith: "url",
    })
    if (!("input" in minimal)) throw new Error("expected a success result")
    expect(minimal.input).toHaveProperty("url", "http://localhost:3000")
    expect(minimal.input).not.toHaveProperty("tags")
    const noNote = validateForm({ ...base, note: "" })
    if ("input" in noNote) expect(noNote.input).not.toHaveProperty("note")
  })
})

describe("validateForm access tiers (open_with three-tier mapping)", () => {
  const base = {
    name: "Website",
    note: "",
    path: "/tmp/site",
    command: "npm run dev",
    envRaw: "",
    url: "http://localhost:5173",
    restart: "never" as const,
    tags: [] as string[],
  }

  it("url tier: url kept as-is, no url_auto (hand-entered is never overwritten by learning)", () => {
    const r = validateForm({ ...base, openWith: "url" })
    if (!("input" in r)) throw new Error("expected a success result")
    expect(r.input.url).toBe("http://localhost:5173")
    expect(r.input.url_auto).toBeUndefined()
    expect(r.input.no_ui).toBeUndefined()
  })

  it("auto tier: keeps the pre-filled learned url with url_auto=true (keeps tracking new ports)", () => {
    const r = validateForm({ ...base, openWith: "auto" })
    if (!("input" in r)) throw new Error("expected a success result")
    expect(r.input.url).toBe("http://localhost:5173")
    expect(r.input.url_auto).toBe(true)
  })

  it("none tier: no_ui=true, url cleared entirely (and no URL format validation)", () => {
    const r = validateForm({ ...base, openWith: "none", url: "not-a-url" })
    if (!("input" in r)) throw new Error("expected a success result")
    expect(r.input.no_ui).toBe(true)
    expect(r.input.url).toBeUndefined()
  })

  it("url tier still validates the format", () => {
    expect(validateForm({ ...base, openWith: "url", url: "localhost:3000" })).toEqual({
      error: "errors.urlFormat",
    })
  })
})
