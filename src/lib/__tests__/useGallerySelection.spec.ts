import { describe, expect, it } from "vitest"
import { useGallerySelection } from "@/lib/useGallerySelection"

const IDS = ["a", "b", "c", "d"]

function setup(ids: string[] = IDS) {
  return useGallerySelection(() => ids)
}

describe("useGallerySelection", () => {
  it("Cmd click toggles membership and moves the anchor", () => {
    const s = setup()
    s.toggleSelect("a")
    s.toggleSelect("b")
    expect(s.selectedIds.value).toEqual(["a", "b"])
    s.toggleSelect("a")
    expect(s.selectedIds.value).toEqual(["b"])
  })

  it("Shift click takes the contiguous range from the anchor to the clicked item; the anchor moves with each range selection", () => {
    const s = setup()
    s.toggleSelect("a") // anchor a
    s.rangeSelectTo("c")
    expect(s.selectedIds.value).toEqual(["a", "b", "c"])
    // anchor has moved to c: the reverse range takes c..b
    s.rangeSelectTo("b")
    expect(s.selectedIds.value).toEqual(["b", "c"])
  })

  it("an anchor outside the current row order (filtered out) degrades to a single-point toggle (merged into the current selection)", () => {
    const s = setup(["x", "y"])
    s.toggleSelect("a") // a is no longer in the visible set
    s.rangeSelectTo("y")
    expect(s.selectedIds.value).toEqual(["a", "y"])
  })

  it("selectSingle settles cursor/selection/anchor together", () => {
    const s = setup()
    s.toggleSelect("a")
    s.toggleSelect("b")
    s.selectSingle("d")
    expect(s.selectedIds.value).toEqual(["d"])
    expect(s.focusedId.value).toBe("d")
    s.rangeSelectTo("a")
    expect(s.selectedIds.value).toEqual(["a", "b", "c", "d"])
  })

  it("selectAllRows selects all and anchors on the first item; clearSelection empties", () => {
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
