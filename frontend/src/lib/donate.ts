import type { Schemas } from '@/lib/session'

type Package = Schemas['Package']

export const ICONS = ['coins', 'pouch', 'chest', 'gem', 'crown'] as const

/** The package's picture: chosen by staff, else by price (cheapest coins … dearest crown). */
export function packageIcon(all: Package[], p: Package): string {
  if (p.icon) return p.icon
  const ranked = [...all].sort((a, b) => a.amount - b.amount)
  const rank = ranked.findIndex((x) => x.id === p.id)
  if (ranked.length <= 1 || rank < 0) return ICONS[0]
  return ICONS[Math.round((rank * (ICONS.length - 1)) / (ranked.length - 1))]
}

/** Extra credits per money compared to the cheapest package, in whole percent (0 = none). */
export function packageBonus(all: Package[], p: Package): number {
  const cheapest = [...all].sort((a, b) => a.amount - b.amount)[0]
  if (!cheapest || cheapest.amount <= 0 || p.amount <= 0) return 0
  const base = cheapest.credits / cheapest.amount
  const pct = Math.round(((p.credits / p.amount) / base - 1) * 100)
  return pct >= 1 ? pct : 0
}

type Tier = { min_total: number }

/** The highest tier the total reaches, and the next one (tiers in any order). */
export function tierStanding<T extends Tier>(tiers: T[], total: number): { current: T | null; next: T | null } {
  const sorted = [...tiers].sort((a, b) => a.min_total - b.min_total)
  return {
    current: sorted.filter((t) => t.min_total <= total).at(-1) ?? null,
    next: sorted.find((t) => t.min_total > total) ?? null,
  }
}

/** Discord's colour number as CSS; 0 means "no colour". */
export function roleColor(color: number): string | undefined {
  return color > 0 ? `#${color.toString(16).padStart(6, '0')}` : undefined
}
