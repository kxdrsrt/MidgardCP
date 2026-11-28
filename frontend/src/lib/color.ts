/**
 * Colours of theme tokens: `#rrggbb` or `oklch(L C H [/ A])` (the two forms the server accepts), converted to sRGB
 * for the colour picker and for WCAG contrast (docs/08 §3: warn below 4.5:1 for text, 3:1 for input borders).
 */

export type Rgb = [number, number, number]

const OKLCH = /^oklch\(\s*([\d.]+)(%?)\s+([\d.]+)\s+([\d.]+)\s*(?:\/\s*([\d.]+)(%?)\s*)?\)$/i
const HEX = /^#([0-9a-f]{6})$/i

/** Linear sRGB → gamma-encoded 0..1. */
function encode(x: number): number {
  const v = x <= 0.0031308 ? 12.92 * x : 1.055 * Math.pow(x, 1 / 2.4) - 0.055
  return Math.min(1, Math.max(0, v))
}

function decode(v: number): number {
  return v <= 0.04045 ? v / 12.92 : Math.pow((v + 0.055) / 1.055, 2.4)
}

/** sRGB 0..1 per channel, or null if `value` is not a colour the theme accepts. Alpha is ignored. */
export function parseColor(value: string): Rgb | null {
  const hex = HEX.exec(value.trim())
  if (hex) {
    const n = parseInt(hex[1], 16)
    return [(n >> 16) / 255, ((n >> 8) & 255) / 255, (n & 255) / 255]
  }
  const m = OKLCH.exec(value.trim())
  if (!m) return null
  const L = Number(m[1]) / (m[2] ? 100 : 1)
  const C = Number(m[3])
  const h = (Number(m[4]) * Math.PI) / 180
  const a = C * Math.cos(h)
  const b = C * Math.sin(h)
  // OKLab → LMS (cubed) → linear sRGB (Björn Ottosson's matrices).
  const l = (L + 0.3963377774 * a + 0.2158037573 * b) ** 3
  const mm = (L - 0.1055613458 * a - 0.0638541728 * b) ** 3
  const s = (L - 0.0894841775 * a - 1.291485548 * b) ** 3
  return [
    encode(4.0767416621 * l - 3.3077115913 * mm + 0.2309699292 * s),
    encode(-1.2684380046 * l + 2.6097574011 * mm - 0.3413193965 * s),
    encode(-0.0041960863 * l - 0.7034186147 * mm + 1.707614701 * s),
  ]
}

export function toHex(rgb: Rgb): string {
  return '#' + rgb.map((c) => Math.round(c * 255).toString(16).padStart(2, '0')).join('')
}

function luminance([r, g, b]: Rgb): number {
  return 0.2126 * decode(r) + 0.7152 * decode(g) + 0.0722 * decode(b)
}

/** WCAG 2 contrast ratio (1–21), or null if a colour cannot be read. */
export function contrast(a: string, b: string): number | null {
  const x = parseColor(a)
  const y = parseColor(b)
  if (!x || !y) return null
  const [hi, lo] = [luminance(x), luminance(y)].sort((p, q) => q - p)
  return (hi + 0.05) / (lo + 0.05)
}

/** Pairs the editor checks: foreground token, background token, minimum ratio. */
export const CONTRAST_CHECKS: readonly [string, string, number][] = [
  ['text-primary', 'bg-surface', 4.5],
  ['text-secondary', 'bg-surface', 4.5],
  ['text-muted', 'bg-surface', 4.5],
  ['text-muted', 'bg-canvas', 4.5],
  ['accent-ink', 'bg-surface', 4.5],
  ['text-on-accent', 'accent-primary', 4.5],
  ['danger', 'bg-surface', 4.5],
  ['warning', 'bg-surface', 4.5],
  ['success', 'bg-surface', 4.5],
  ['rank-gold', 'bg-surface', 4.5],
  ['border-strong', 'bg-surface', 3],
]
