/**
 * Mirror of the server's pattern rules (crates/midgard-rathena/src/ipban.rs) for a live preview; the server
 * decides. rAthena only knows `a.*.*.*`, `a.b.*.*`, `a.b.c.*` and `a.b.c.d`.
 */
export function parseIpPattern(input: string): { pattern: string; addresses: number } | null {
  const s = input.trim()
  let octets: number[]
  let prefix: number
  const cidr = s.match(/^(\d{1,3}(?:\.\d{1,3}){3})\/(8|16|24|32)$/)
  if (cidr) {
    octets = cidr[1].split('.').map(Number)
    prefix = Number(cidr[2]) / 8
  } else {
    const parts = s.split('.')
    if (parts.length === 0 || parts.length > 4) return null
    const fixed = parts.slice(0, parts.findIndex((p) => p === '*') === -1 ? parts.length : parts.findIndex((p) => p === '*'))
    if (fixed.length === 0 || parts.slice(fixed.length).some((p) => p !== '*')) return null
    if (fixed.length < 4 && fixed.length === parts.length) return null
    if (fixed.some((p) => !/^\d{1,3}$/.test(p))) return null
    octets = fixed.map(Number)
    prefix = fixed.length
  }
  if (octets.some((o) => o > 255)) return null
  const shown = [0, 1, 2, 3].map((i) => (i < prefix ? String(octets[i]) : '*'))
  return { pattern: shown.join('.'), addresses: 2 ** (8 * (4 - prefix)) }
}
