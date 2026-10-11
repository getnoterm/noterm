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

// get_locale 走 mock：对账语义的单测不依赖真 Tauri 壳
vi.mock("@tauri-apps/api/core", () => ({
  invoke: vi.fn(async (cmd: string) => (cmd === "get_locale" ? "zh" : null)),
}))

beforeEach(() => {
  localStorage.clear()
  setLocale("zh")
})

describe("字典完整性", () => {
  it("en 与 zh 键集完全一致（防漏译）", () => {
    const zhKeys = Object.keys(__dicts.zh).sort()
    const enKeys = Object.keys(__dicts.en).sort()
    expect(enKeys).toEqual(zhKeys)
    expect(zhKeys.length).toBeGreaterThan(100)
  })

  it("没有任何空文案", () => {
    for (const dict of [__dicts.zh, __dicts.en]) {
      for (const [key, value] of Object.entries(dict)) {
        expect(value.trim(), `空文案: ${key}`).not.toBe("")
      }
    }
  })

  it("en 文案不残留 zh 专属插值之外的中文", () => {
    for (const [key, value] of Object.entries(__dicts.en)) {
      // 节标题刻意用双语原生名展示（语言 / Language、终端 / Terminal），豁免
      if (key === "settings.language" || key === "settings.terminal") continue
      expect(/[\u4e00-\u9fff]/.test(value), `en 残留中文: ${key} = ${value}`).toBe(false)
    }
  })
})

describe("t()", () => {
  it("按当前语言取文案", () => {
    expect(t("common.start")).toBe("启动")
    setLocale("en")
    expect(t("common.start")).toBe("Start")
  })

  it("参数插值 {name} 形式", () => {
    expect(t("app.logAdded", { name: "官网" })).toBe("已添加项目「官网」")
    setLocale("en")
    expect(t("app.logAdded", { name: "site" })).toBe('Added project "site"')
  })

  it("statusLabel 覆盖四种状态", () => {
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
  it("持久化到 localStorage 并切换响应式 locale", () => {
    setLocale("en")
    expect(localStorage.getItem("noterm.locale")).toBe("en")
    expect(locale.value).toBe("en")
    setLocale("zh")
    expect(localStorage.getItem("noterm.locale")).toBe("zh")
    expect(locale.value).toBe("zh")
  })
})

describe("initI18n 启动对账", () => {
  it("localStorage 与 Rust 持久化值分叉时，以后端为准并回写", async () => {
    // 旧状态：前端存储为 en（曾以前端为权威反向推送），后端文件实为 zh
    setLocale("en")
    await initI18n()
    expect(locale.value).toBe("zh")
    expect(localStorage.getItem("noterm.locale")).toBe("zh")
  })

  it("两边一致时不产生多余写入路径，语言不变", async () => {
    await initI18n()
    expect(locale.value).toBe("zh")
    expect(localStorage.getItem("noterm.locale")).toBe("zh")
  })
})

describe("failReasonText 归因码本地化", () => {
  it("单元码出文案，技术细节按语言习惯缀尾", () => {
    expect(failReasonText({ fail_reason: "missing_dependency", message: "exit code 1" })).toBe(
      "缺少依赖包，尝试重新安装依赖（如 npm install）（exit code 1）",
    )
  })

  it("带数据码（crash_loop）插值次数", () => {
    expect(
      failReasonText({ fail_reason: { crash_loop: { attempts: 5 } }, message: "exit code 1" }),
    ).toBe("连续快速崩溃 5 次，已停止自动重启（exit code 1）")
  })

  it("英文界面产出英文文案", () => {
    setLocale("en")
    expect(failReasonText({ fail_reason: "port_in_use", message: "exit code 1" })).toBe(
      "Port is already in use — another instance may be running (exit code 1)",
    )
    setLocale("zh")
  })

  it("无码回落原始 message（旧快照兼容）", () => {
    expect(failReasonText({ fail_reason: undefined, message: "exit 9" })).toBe("exit 9")
    expect(failReasonText({ fail_reason: undefined, message: undefined })).toBeNull()
  })
})

describe("tError 命令错误码本地化", () => {
  it("CmdError 按码出文案，detail 进插值", () => {
    expect(tError({ code: "spawn_failed", detail: "No such file or directory (os error 2)" })).toBe(
      "启动失败：No such file or directory (os error 2)，请检查路径与命令是否正确",
    )
  })

  it("未知码回落 detail；字符串错误原样透传", () => {
    expect(tError({ code: "mystery", detail: "boom" })).toBe("boom")
    expect(tError("旧版字符串错误")).toBe("旧版字符串错误")
    expect(tError(undefined)).toBe("undefined")
  })
})
