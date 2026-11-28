import type { Schemas } from '@/lib/session'

export type Order = Schemas['OrderView']

/** One word for an order: refunded, or where its items are (all waiting, all received, under review, on the way). */
export function orderState(o: Order): 'refunded' | 'pending' | 'received' | 'needs_review' | 'delivering' {
  if (o.refunded_at) return 'refunded'
  if (o.states.length > 0 && o.states.every((s) => s === 'pending')) return 'pending'
  if (o.states.length > 0 && o.states.every((s) => s === 'received')) return 'received'
  if (o.states.includes('needs_review')) return 'needs_review'
  return 'delivering'
}

/** A fresh key per purchase attempt; the server returns the first order when the same key comes again. */
export function newKey() {
  return crypto.randomUUID()
}

type Wearable = { id: string; slots: string[] }

/**
 * Puts a product on: whatever already sits in one of its slots comes off, like equipping in the game.
 * The newest piece goes last, because the server dresses in order and later pieces win.
 */
export function putOn<T extends Wearable>(outfit: T[], p: T): T[] {
  return [...outfit.filter((o) => o.id !== p.id && !o.slots.some((s) => p.slots.includes(s))), p]
}

/** What the pieces cost together, one sum per currency (in first-seen order). */
export function totals(products: { currency: string; price: number }[]): { currency: string; price: number }[] {
  const sum = new Map<string, number>()
  for (const p of products) sum.set(p.currency, (sum.get(p.currency) ?? 0) + p.price)
  return [...sum].map(([currency, price]) => ({ currency, price }))
}
