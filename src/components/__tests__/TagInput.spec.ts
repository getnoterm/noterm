import { mount } from "@vue/test-utils"
import { describe, expect, it, vi } from "vitest"
import TagInput from "@/components/TagInput.vue"

async function mountWith(tags: string[] = []) {
  const wrapper = mount(TagInput, {
    props: {
      modelValue: tags,
      "onUpdate:modelValue": (v: string[]) => wrapper?.setProps({ modelValue: v }),
    },
  })
  return wrapper
}

const input = (wrapper: ReturnType<typeof mount>) => wrapper.find<HTMLInputElement>("input")

async function typeDraft(wrapper: ReturnType<typeof mount>, text: string) {
  input(wrapper).element.value = text
  await input(wrapper).trigger("input")
}

describe("TagInput", () => {
  it("回车确认草稿：切分规整后 emit，草稿清空", async () => {
    const wrapper = await mountWith()
    await typeDraft(wrapper, "前端, 官网、api")
    await input(wrapper).trigger("keydown", { key: "Enter" })
    expect(wrapper.emitted("update:modelValue")?.[0]).toEqual([["前端", "官网", "api"]])
    expect(input(wrapper).element.value).toBe("")
  })

  it("草稿以分隔符收尾就地提交，不必回车", async () => {
    const wrapper = await mountWith(["web"])
    await typeDraft(wrapper, "api,")
    expect(wrapper.emitted("update:modelValue")?.[0]).toEqual([["web", "api"]])
  })

  it("IME 组合期 Enter 是选字不是确认；组合结束带分隔符才提交", async () => {
    const wrapper = await mountWith()
    await input(wrapper).trigger("compositionstart")
    await typeDraft(wrapper, "前端,")
    await input(wrapper).trigger("keydown", { key: "Enter", isComposing: true })
    expect(wrapper.emitted("update:modelValue")).toBeUndefined()
    await input(wrapper).trigger("compositionend")
    expect(wrapper.emitted("update:modelValue")?.[0]).toEqual([["前端"]])
  })

  it("重复标签不收；空输入 Backspace 删末位，有草稿时不动", async () => {
    const wrapper = await mountWith(["web"])
    await typeDraft(wrapper, "web")
    await input(wrapper).trigger("keydown", { key: "Enter" })
    expect(wrapper.emitted("update:modelValue")).toBeUndefined()

    await typeDraft(wrapper, "")
    await input(wrapper).trigger("keydown", { key: "Backspace" })
    expect(wrapper.emitted("update:modelValue")?.[0]).toEqual([[]])

    // 有草稿时 Backspace 属于编辑行为
    const wrapper2 = await mountWith(["web"])
    await typeDraft(wrapper2, "ap")
    await input(wrapper2).trigger("keydown", { key: "Backspace" })
    expect(wrapper2.emitted("update:modelValue")).toBeUndefined()
  })

  it("点 × 移除对应标签并把焦点还给输入框", async () => {
    const wrapper = await mountWith(["web", "api"])
    // happy-dom 的 activeElement 不反映程序化 focus，改断言 focus() 被调用
    const focus = vi.spyOn(input(wrapper).element, "focus").mockImplementation(() => {})
    await wrapper.findAll("button")[0].trigger("click")
    expect(wrapper.emitted("update:modelValue")?.[0]).toEqual([["api"]])
    expect(focus).toHaveBeenCalled()
  })

  it("失焦收尾：未回车的草稿不丢", async () => {
    const wrapper = await mountWith()
    await typeDraft(wrapper, "api")
    await input(wrapper).trigger("blur")
    expect(wrapper.emitted("update:modelValue")?.[0]).toEqual([["api"]])
  })
})
