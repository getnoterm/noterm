import { type ClassValue, clsx } from "clsx"
import { twMerge } from "tailwind-merge"

/** 合并 Tailwind class（shadcn-vue 约定的 cn 工具） */
export function cn(...inputs: ClassValue[]) {
  return twMerge(clsx(inputs))
}

/**
 * 从访问入口 URL 解析端口；无 url、非法 url 返回 null。
 * Phase 1.1 先解析手动填写的 url，Phase 3 自动识别上线后数据源无缝替换。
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

/** 运行时长格式化：2h 15m 32s / 5m 04s / 42s */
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

/** 本地时间格式化：YYYY-MM-DD HH:mm:ss */
export function formatDateTime(tsMs: number): string {
  const d = new Date(tsMs)
  const pad = (n: number) => String(n).padStart(2, "0")
  return `${d.getFullYear()}-${pad(d.getMonth() + 1)}-${pad(d.getDate())} ${pad(d.getHours())}:${pad(d.getMinutes())}:${pad(d.getSeconds())}`
}

/**
 * 主目录折叠：/Users/<name> → ~（本应用仅 macOS）。
 * 展示层统一用 ~ 缩写（截屏/分享不暴露用户名）；悬停 title 与复制
 * 仍走绝对路径——给 Agent / 同事的交接需要精确值
 */
export function tildePath(p: string): string {
  return p.replace(/^\/Users\/[^/]+/, "~")
}

/**
 * 列表行短路径：主目录折叠为 ~ ；超长时从头丢段、
 * 保尾段（末段目录名最有辨识度），前缀 …。超出预算的单段交给 CSS 截断兜底。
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
