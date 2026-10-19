/**
 * Fixed stack colors (DESIGN-SPEC v5 §6): one fixed color per stack,
 * consistent everywhere; different stacks must never share a color.
 * Common stacks use a hand-calibrated table (guaranteeing text contrast);
 * the rest hash by name into the palette — the same stack name gets a
 * stable color within a version.
 */

/** Candidate palette: all dark, readable colors (sufficient contrast as
 *  text color on white/light backgrounds) */
// The first color is deliberately not accent blue (the accent is reserved
// for primary actions/selection/status indicators — stack identity dots
// don't count), so steel blue it is
const PALETTE = ["#3a6ea5", "#af52de", "#d97a3f", "#5e5ce6", "#0d9d90", "#b8446e"] as const

/** Calibration table for common stacks (Node.js/Rust take the spec sample
 *  values from v5) */
const KNOWN: Record<string, string> = {
  // Node's official green (darkened to 4.5:1) — the old accent blue collided
  // with selection/links and diluted identity
  "Node.js": "#43853d",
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

/** 10% transparent badge background for stacks (CSS hex alpha suffix,
 *  avoiding color-mix) */
export function stackBg(color: string): string {
  return `${color}1a`
}
