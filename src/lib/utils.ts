import { type ClassValue, clsx } from "clsx"
import { twMerge } from "tailwind-merge"

/** Merge Tailwind classes (the cn utility conventional in shadcn-vue) */
export function cn(...inputs: ClassValue[]) {
  return twMerge(clsx(inputs))
}

/**
 * Parse the port from an access-entry URL; null for a missing or invalid
 * url. Starts with manually entered urls; when auto-detection ships, the
 * data source swaps in seamlessly.
 */
export function portOfUrl(url?: string): string | null {
  if (!url) return null
  try {
    const parsed = new URL(url)
    if (parsed.port) return parsed.port
    if (parsed.protocol === "https:") return "443"
    if (parsed.protocol === "http:") return "80"
    return null
  } catch {
    return null
  }
}

/** Uptime formatting: 2h 15m 32s / 5m 04s / 42s */
export function formatUptime(fromMs: number, nowMs: number): string {
  const total = Math.max(0, Math.floor((nowMs - fromMs) / 1000))
  const h = Math.floor(total / 3600)
  const m = Math.floor((total % 3600) / 60)
  const s = total % 60
  const pad = (n: number) => String(n).padStart(2, "0")
  if (h > 0) return `${h}h ${pad(m)}m ${pad(s)}s`
  if (m > 0) return `${m}m ${pad(s)}s`
  return `${s}s`
}

/** Local time formatting: YYYY-MM-DD HH:mm:ss */
export function formatDateTime(tsMs: number): string {
  const d = new Date(tsMs)
  const pad = (n: number) => String(n).padStart(2, "0")
  return `${d.getFullYear()}-${pad(d.getMonth() + 1)}-${pad(d.getDate())} ${pad(d.getHours())}:${pad(d.getMinutes())}:${pad(d.getSeconds())}`
}

/**
 * Home-directory folding: /Users/<name> → ~ (this app is macOS-only).
 * The display layer uniformly uses the ~ abbreviation (screenshots/sharing
 * don't leak the username); hover titles and copies still use the absolute
 * path — handoffs to agents/colleagues need the exact value
 */
export function tildePath(p: string): string {
  return p.replace(/^\/Users\/[^/]+/, "~")
}

/**
 * Short path for list rows: home directory folded to ~; when overlong, drop
 * segments from the front and keep the tail (the last directory name is the
 * most identifiable), prefixed with …. A single segment over budget is left
 * to CSS truncation as the fallback.
 */
export function shortPath(p: string, max = 46): string {
  const tilde = tildePath(p)
  if (tilde.length <= max) return tilde
  const segs = tilde.split("/").filter(Boolean)
  let kept: string[] = []
  for (let i = segs.length - 1; i >= 0; i--) {
    const next = [segs[i], ...kept]
    if (next.join("/").length + 2 > max && kept.length > 0) break
    kept = next
  }
  return `…/${kept.join("/")}`
}

/** True when the element is a text-editing target: right-clicks on these
 *  keep the system copy/paste menu instead of any custom context menu
 *  (shared by the App-level default-menu interceptor and detail-page
 *  context menus). */
export function isEditableTarget(el: EventTarget | null): boolean {
  return (
    el instanceof HTMLElement &&
    (el.tagName === "INPUT" || el.tagName === "TEXTAREA" || el.isContentEditable)
  )
}
