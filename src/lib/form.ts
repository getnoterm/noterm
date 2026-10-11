import type { MessageKey } from "@/lib/i18n"
import type { NewProjectInput, RestartPolicy } from "./types"

/** 表单里环境变量以 "KEY=VALUE" 逐行填写，这里解析为 Record */
export function parseEnvLines(raw: string): Record<string, string> {
  const out: Record<string, string> = {}
  for (const line of raw.split("\n")) {
    const trimmed = line.trim()
    if (!trimmed || trimmed.startsWith("#")) continue
    const eq = trimmed.indexOf("=")
    if (eq <= 0) continue
    const key = trimmed.slice(0, eq).trim()
    const value = trimmed.slice(eq + 1).trim()
    if (key) out[key] = value
  }
  return out
}

/** 标签按逗号（中英文）/ 顿号分隔，去空白与重复 */
export function parseTags(raw: string): string[] {
  const seen = new Set<string>()
  for (const part of raw.split(/[,，、]/)) {
    const tag = part.trim()
    if (tag) seen.add(tag)
  }
  return [...seen]
}

/** 校验结果：error 为 i18n 文案键（调用方经 t() 渲染，保持本模块无 UI 依赖） */
export type FormValidation = { error: MessageKey } | { input: NewProjectInput }

/** 校验新建项目表单，返回错误键或解析后的输入。tags 已由 TagInput 在提交时
 * 切分规整（parseTags 语义），这里只透传；openWith 档位映射 url/url_auto/
 * no_ui——auto 档 form.url 是预填保留的已学入口（url_auto=true 继续跟踪新
 * 端口），url 档手填（永不覆盖），none 档整档无访问语义 */
export function validateForm(form: {
  name: string
  note: string
  path: string
  command: string
  envRaw: string
  url: string
  restart: RestartPolicy
  tags: string[]
  openWith?: "auto" | "url" | "none"
}): FormValidation {
  if (!form.name.trim()) return { error: "errors.nameRequired" }
  if (!form.path.trim()) return { error: "errors.pathRequired" }
  if (!form.command.trim()) return { error: "errors.commandRequired" }
  const wantsUrl = form.openWith !== "none"
  if (wantsUrl && form.url.trim() && !/^https?:\/\//.test(form.url.trim())) {
    return { error: "errors.urlFormat" }
  }
  const url = wantsUrl ? form.url.trim() : ""
  return {
    input: {
      name: form.name.trim(),
      ...(form.note.trim() ? { note: form.note.trim() } : {}),
      path: form.path.trim(),
      command: form.command.trim(),
      env: parseEnvLines(form.envRaw),
      restart: form.restart,
      ...(form.tags.length ? { tags: form.tags } : {}),
      ...(form.openWith === "none"
        ? { no_ui: true }
        : url
          ? { url, ...(form.openWith === "auto" ? { url_auto: true } : {}) }
          : {}),
    },
  }
}
