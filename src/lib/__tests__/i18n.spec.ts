import { beforeEach, describe, expect, it } from "vitest"
import { __dicts, locale, setLocale, statusLabel, t } from "@/lib/i18n"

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
