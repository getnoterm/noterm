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
  it("Enter confirms the draft: emits after splitting/normalizing, draft cleared", async () => {
    const wrapper = await mountWith()
    await typeDraft(wrapper, "frontend, site、api")
    await input(wrapper).trigger("keydown", { key: "Enter" })
    expect(wrapper.emitted("update:modelValue")?.[0]).toEqual([["frontend", "site", "api"]])
    expect(input(wrapper).element.value).toBe("")
  })

  it("draft ending with a separator commits in place, no Enter needed", async () => {
    const wrapper = await mountWith(["web"])
    await typeDraft(wrapper, "api,")
    expect(wrapper.emitted("update:modelValue")?.[0]).toEqual([["web", "api"]])
  })

  it("Enter during IME composition is character selection, not confirmation; commits only when composition ends with a separator", async () => {
    const wrapper = await mountWith()
    await input(wrapper).trigger("compositionstart")
    await typeDraft(wrapper, "frontend,")
    await input(wrapper).trigger("keydown", { key: "Enter", isComposing: true })
    expect(wrapper.emitted("update:modelValue")).toBeUndefined()
    await input(wrapper).trigger("compositionend")
    expect(wrapper.emitted("update:modelValue")?.[0]).toEqual([["frontend"]])
  })

  it("duplicate tags are rejected; Backspace on empty input deletes the last tag, does nothing with a draft", async () => {
    const wrapper = await mountWith(["web"])
    await typeDraft(wrapper, "web")
    await input(wrapper).trigger("keydown", { key: "Enter" })
    expect(wrapper.emitted("update:modelValue")).toBeUndefined()

    await typeDraft(wrapper, "")
    await input(wrapper).trigger("keydown", { key: "Backspace" })
    expect(wrapper.emitted("update:modelValue")?.[0]).toEqual([[]])

    // With a draft, Backspace is editing behavior
    const wrapper2 = await mountWith(["web"])
    await typeDraft(wrapper2, "ap")
    await input(wrapper2).trigger("keydown", { key: "Backspace" })
    expect(wrapper2.emitted("update:modelValue")).toBeUndefined()
  })

  it("clicking × removes the tag and returns focus to the input", async () => {
    const wrapper = await mountWith(["web", "api"])
    // happy-dom's activeElement doesn't reflect programmatic focus; assert focus() was called instead
    const focus = vi.spyOn(input(wrapper).element, "focus").mockImplementation(() => {})
    await wrapper.findAll("button")[0].trigger("click")
    expect(wrapper.emitted("update:modelValue")?.[0]).toEqual([["api"]])
    expect(focus).toHaveBeenCalled()
  })

  it("blur finalizes: an unconfirmed draft isn't lost", async () => {
    const wrapper = await mountWith()
    await typeDraft(wrapper, "api")
    await input(wrapper).trigger("blur")
    expect(wrapper.emitted("update:modelValue")?.[0]).toEqual([["api"]])
  })
})
