import type { MessageKey } from "@/lib/i18n"
import type { NewProjectInput, RestartPolicy } from "./types"

/** Env vars are entered line by line as "KEY=VALUE" in the form; parse them into a Record here */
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

/** Tags are separated by commas (ASCII or full-width) or the enumeration
 *  comma; trimmed and deduplicated */
export function parseTags(raw: string): string[] {
  const seen = new Set<string>()
  for (const part of raw.split(/[,，、]/)) {
    const tag = part.trim()
    if (tag) seen.add(tag)
  }
  return [...seen]
}

/** Validation result: error is an i18n message key (the caller renders it
 *  via t(), keeping this module free of UI dependencies) */
export type FormValidation = { error: MessageKey } | { input: NewProjectInput }

/** Validate the new-project form, returning an error key or the parsed
 * input. tags are already split and normalized by TagInput at submit time
 * (parseTags semantics) and merely passed through; the openWith tier maps
 * to url/url_auto/no_ui — in the auto tier form.url is the pre-filled
 * learned entry kept in place (url_auto=true keeps tracking new ports), the
 * url tier is hand-entered (never overwritten), and the none tier carries
 * no access semantics at all */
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
