import { describe, expect, it } from "vitest"
import { useGallerySelection } from "@/lib/useGallerySelection"

const IDS = ["a", "b", "c", "d"]

function setup(ids: string[] = IDS) {
  return useGallerySelection(() => ids)
}

describe("useGallerySelection", () => {
  it("Cmd 点选增减成员并移动锚点", () => {
    const s = setup()
    s.toggleSelect("a")
    s.toggleSelect("b")
    expect(s.selectedIds.value).toEqual(["a", "b"])
    s.toggleSelect("a")
    expect(s.selectedIds.value).toEqual(["b"])
  })

  it("Shift 点选取锚点到当前项的连续范围；锚点随每次范围选中移动", () => {
    const s = setup()
    s.toggleSelect("a") // 锚点 a
    s.rangeSelectTo("c")
    expect(s.selectedIds.value).toEqual(["a", "b", "c"])
    // 锚点已移到 c：反向范围取 c..b
    s.rangeSelectTo("b")
    expect(s.selectedIds.value).toEqual(["b", "c"])
  })

  it("锚点不在当前行序（被筛掉）时退化为单点切换（并入当前选中）", () => {
    const s = setup(["x", "y"])
    s.toggleSelect("a") // a 已不在可见集合
    s.rangeSelectTo("y")
    expect(s.selectedIds.value).toEqual(["a", "y"])
  })

  it("selectSingle 游标/选中/锚点一起归位", () => {
    const s = setup()
    s.toggleSelect("a")
    s.toggleSelect("b")
    s.selectSingle("d")
    expect(s.selectedIds.value).toEqual(["d"])
    expect(s.focusedId.value).toBe("d")
    s.rangeSelectTo("a")
    expect(s.selectedIds.value).toEqual(["a", "b", "c", "d"])
  })

  it("selectAllRows 全选并落锚点在首项；clearSelection 清空", () => {
    const s = setup()
    s.selectAllRows()
    expect(s.selectedIds.value).toEqual(IDS)
    s.rangeSelectTo("b")
    expect(s.selectedIds.value).toEqual(["a", "b"])
    s.clearSelection()
    expect(s.selectedIds.value).toEqual([])
    expect(s.isSelected("a")).toBe(false)
  })
})
