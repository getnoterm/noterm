/**
 * 技术栈固定配色（v5 §6）：每个栈一个固定颜色、处处一致，不同栈不得复用同色。
 * 常见栈走人工校准表（保证文字对比度），其余按名字哈希落到调色板——
 * 同名栈在同一版本内颜色稳定。
 */

/** 备选调色板：全部为深色可读色（作文字色时白/浅底对比度够用） */
const PALETTE = ["#007aff", "#af52de", "#d97a3f", "#5e5ce6", "#0d9d90", "#b8446e"] as const

/** 常见栈校准表（Node.js/Rust 取 v5 规范样例值） */
const KNOWN: Record<string, string> = {
  "Node.js": "#007aff",
  Rust: "#d97a3f",
  Python: "#af52de",
  Go: "#0d9d90",
  Docker: "#5e5ce6",
}

export function stackColor(name: string): string {
  const known = KNOWN[name]
  if (known) return known
  let h = 0
  for (let i = 0; i < name.length; i++) {
    h = (h * 31 + name.charCodeAt(i)) >>> 0
  }
  return PALETTE[h % PALETTE.length]
}

/** 栈徽标的 /10 透明底（CSS 十六进制 alpha 后缀，避免 color-mix） */
export function stackBg(color: string): string {
  return `${color}1a`
}
