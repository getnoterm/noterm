import { beforeEach, describe, expect, it, vi } from "vitest"
import {
  __dicts,
  failReasonText,
  initI18n,
  locale,
  setLocale,
  statusLabel,
  t,
  tError,
} from "@/lib/i18n"

// get_locale is mocked: reconciliation-semantics unit tests don't depend on
// the real Tauri shell
vi.mock("@tauri-apps/api/core", () => ({
  invoke: vi.fn(async (cmd: string) => (cmd === "get_locale" ? "zh" : null)),
}))

beforeEach(() => {
  localStorage.clear()
  setLocale("zh")
})

describe("dictionary integrity", () => {
  it("en and zh key sets match exactly (guards against missed translations)", () => {
    const zhKeys = Object.keys(__dicts.zh).sort()
    const enKeys = Object.keys(__dicts.en).sort()
    expect(enKeys).toEqual(zhKeys)
    expect(zhKeys.length).toBeGreaterThan(100)
  })

  it("has no empty copy", () => {
    for (const dict of [__dicts.zh, __dicts.en]) {
      for (const [key, value] of Object.entries(dict)) {
        expect(value.trim(), `empty copy: ${key}`).not.toBe("")
      }
    }
  })

  it("en copy retains no Chinese beyond zh-specific interpolation", () => {
    for (const [key, value] of Object.entries(__dicts.en)) {
      // Section titles deliberately show native names in both languages
      // (语言 / Language, 终端 / Terminal); exempted
      if (key === "settings.language" || key === "settings.terminal") continue
      expect(/[\u4e00-\u9fff]/.test(value), `en retains Chinese: ${key} = ${value}`).toBe(false)
    }
  })
})

describe("t()", () => {
  it("returns copy for the current language", () => {
    expect(t("common.start")).toBe("启动")
    setLocale("en")
    expect(t("common.start")).toBe("Start")
  })

  it("interpolates {name}-style params", () => {
    expect(t("app.logAdded", { name: "官网" })).toBe("已添加项目「官网」")
    setLocale("en")
    expect(t("app.logAdded", { name: "site" })).toBe('Added project "site"')
  })

  it("statusLabel covers all four states", () => {
    expect(statusLabel("running")).toBe("正常运行")
    expect(statusLabel("starting")).toBe("正在启动")
    expect(statusLabel("stopped")).toBe("已停止")
    expect(statusLabel("error")).toBe("无法启动")
    setLocale("en")
    expect(statusLabel("running")).toBe("Running")
    expect(statusLabel("error")).toBe("Error")
  })
})

describe("setLocale", () => {
  it("persists to localStorage and switches the reactive locale", () => {
    setLocale("en")
    expect(localStorage.getItem("noterm.locale")).toBe("en")
    expect(locale.value).toBe("en")
    setLocale("zh")
    expect(localStorage.getItem("noterm.locale")).toBe("zh")
    expect(locale.value).toBe("zh")
  })
})

describe("initI18n startup reconciliation", () => {
  it("when localStorage and the Rust-persisted value diverge, the backend wins and is written back", async () => {
    // Old state: frontend storage says en while the backend file says zh
    setLocale("en")
    await initI18n()
    expect(locale.value).toBe("zh")
    expect(localStorage.getItem("noterm.locale")).toBe("zh")
  })

  it("when both sides agree, no extra write path; language unchanged", async () => {
    await initI18n()
    expect(locale.value).toBe("zh")
    expect(localStorage.getItem("noterm.locale")).toBe("zh")
  })
})

describe("failReasonText attribution-code localization", () => {
  it("unit codes produce copy; technical details appended per language convention", () => {
    expect(failReasonText({ fail_reason: "missing_dependency", message: "exit code 1" })).toBe(
      "缺少依赖包，尝试重新安装依赖（如 npm install）（exit code 1）",
    )
  })

  it("data-carrying code (crash_loop) interpolates the count", () => {
    expect(
      failReasonText({ fail_reason: { crash_loop: { attempts: 5 } }, message: "exit code 1" }),
    ).toBe("连续快速崩溃 5 次，已停止自动重启（exit code 1）")
  })

  it("English UI produces English copy", () => {
    setLocale("en")
    expect(failReasonText({ fail_reason: "port_in_use", message: "exit code 1" })).toBe(
      "Port is already in use — another instance may be running (exit code 1)",
    )
    setLocale("zh")
  })

  it("missing code falls back to the raw message (old-snapshot compatibility)", () => {
    expect(failReasonText({ fail_reason: undefined, message: "exit 9" })).toBe("exit 9")
    expect(failReasonText({ fail_reason: undefined, message: undefined })).toBeNull()
  })
})

describe("tError command error-code localization", () => {
  it("CmdError produces copy by code; detail goes into interpolation", () => {
    expect(tError({ code: "spawn_failed", detail: "No such file or directory (os error 2)" })).toBe(
      "启动失败：No such file or directory (os error 2)，请检查路径与命令是否正确",
    )
  })

  it("unknown codes fall back to detail; string errors pass through as-is", () => {
    expect(tError({ code: "mystery", detail: "boom" })).toBe("boom")
    expect(tError("旧版字符串错误")).toBe("旧版字符串错误")
    expect(tError(undefined)).toBe("undefined")
  })
})
