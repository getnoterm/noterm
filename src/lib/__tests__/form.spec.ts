import { describe, expect, it } from "vitest"
import { parseEnvLines, parseTags, validateForm } from "@/lib/form"

describe("parseEnvLines", () => {
  it("解析 KEY=VALUE 逐行配置", () => {
    expect(parseEnvLines("A=1\nB=two")).toEqual({ A: "1", B: "two" })
  })

  it("跳过空行、注释与无等号行；值中可含等号", () => {
    expect(parseEnvLines("\n# 注释\nBAD\nURL=http://x?a=b")).toEqual({
      URL: "http://x?a=b",
    })
  })

  it("键去空白后生效", () => {
    expect(parseEnvLines("  KEY = value ")).toEqual({ KEY: "value" })
  })
})

describe("parseTags", () => {
  it("中英文逗号与顿号都能分隔，去空白去重", () => {
    expect(parseTags("前端, 官网、api，前端")).toEqual(["前端", "官网", "api"])
  })

  it("空输入返回空数组", () => {
    expect(parseTags("  ")).toEqual([])
  })
})

describe("validateForm", () => {
  const base = {
    name: " 官网 ",
    note: " tailr 后端服务 ",
    path: " /tmp/site ",
    command: " npm run dev ",
    envRaw: "A=1",
    url: "",
    restart: "never" as const,
    tags: ["web", "site"],
  }

  it("缺名称返回 i18n 错误键", () => {
    expect(validateForm({ ...base, name: " " })).toEqual({ error: "errors.nameRequired" })
  })

  it("缺路径 / 缺命令返回对应错误键", () => {
    expect(validateForm({ ...base, path: "" })).toEqual({ error: "errors.pathRequired" })
    expect(validateForm({ ...base, command: "" })).toEqual({ error: "errors.commandRequired" })
  })

  it("访问入口必须以 http(s):// 开头", () => {
    expect(validateForm({ ...base, url: "localhost:3000" })).toEqual({
      error: "errors.urlFormat",
    })
  })

  it("合法输入解析为规整的项目输入（url/tags 条件展开）", () => {
    const result = validateForm(base)
    if (!("input" in result)) throw new Error("应为成功结果")
    expect(result.input).toEqual({
      name: "官网",
      note: "tailr 后端服务",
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
    if (!("input" in minimal)) throw new Error("应为成功结果")
    expect(minimal.input).toHaveProperty("url", "http://localhost:3000")
    expect(minimal.input).not.toHaveProperty("tags")
    const noNote = validateForm({ ...base, note: "" })
    if ("input" in noNote) expect(noNote.input).not.toHaveProperty("note")
  })
})

describe("validateForm 访问方式档位（open_with 三档映射）", () => {
  const base = {
    name: "官网",
    note: "",
    path: "/tmp/site",
    command: "npm run dev",
    envRaw: "",
    url: "http://localhost:5173",
    restart: "never" as const,
    tags: [] as string[],
  }

  it("url 档：url 原样、不带 url_auto（手填永不被学习覆盖）", () => {
    const r = validateForm({ ...base, openWith: "url" })
    if (!("input" in r)) throw new Error("应为成功结果")
    expect(r.input.url).toBe("http://localhost:5173")
    expect(r.input.url_auto).toBeUndefined()
    expect(r.input.no_ui).toBeUndefined()
  })

  it("auto 档：保留预填的已学 url 并带 url_auto=true（继续跟踪新端口）", () => {
    const r = validateForm({ ...base, openWith: "auto" })
    if (!("input" in r)) throw new Error("应为成功结果")
    expect(r.input.url).toBe("http://localhost:5173")
    expect(r.input.url_auto).toBe(true)
  })

  it("none 档：no_ui=true、url 整档清除（且不做 URL 格式校验）", () => {
    const r = validateForm({ ...base, openWith: "none", url: "not-a-url" })
    if (!("input" in r)) throw new Error("应为成功结果")
    expect(r.input.no_ui).toBe(true)
    expect(r.input.url).toBeUndefined()
  })

  it("url 档仍做格式校验", () => {
    expect(validateForm({ ...base, openWith: "url", url: "localhost:3000" })).toEqual({
      error: "errors.urlFormat",
    })
  })
})
