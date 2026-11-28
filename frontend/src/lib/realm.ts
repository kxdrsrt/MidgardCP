import { useSyncExternalStore } from 'react'
import { useRealms, useSession } from './session'

// The realm the player looks at, shared by every page and remembered in the browser. Without a choice made in this
// browser, a signed-in account's preferred realm (set under "My account") applies, then the first configured realm.
const KEY = 'midgard.realm'
const listeners = new Set<() => void>()

function read(): string | null {
  try {
    return localStorage.getItem(KEY)
  } catch {
    return null
  }
}

export function selectRealm(id: string) {
  try {
    localStorage.setItem(KEY, id)
  } catch {
    // Private mode: the choice lasts until reload.
  }
  stored = id
  for (const l of listeners) l()
}

let stored = read()

function subscribe(l: () => void) {
  listeners.add(l)
  return () => listeners.delete(l)
}

/** Selected realm: this browser's choice, else the account's preferred realm, else the first configured one. */
export function useRealm() {
  const realms = useRealms().data ?? []
  const preferred = useSession().data?.account?.preferred_realm ?? null
  const id = useSyncExternalStore(subscribe, () => stored)
  const realm = realms.find((r) => r.id === id) ?? realms.find((r) => r.id === preferred) ?? realms[0]
  return { realm, realms }
}

/**
 * A short label for a tight place (the status chips in the header): the realm name without the site name in front of it,
 * "BurningRO HR" → "HR". A name that does not start with the site name stays as it is; at most 12 characters.
 */
export function shortRealmName(name: string, siteName: string | undefined | null): string {
  const site = (siteName ?? '').trim()
  let short = name.trim()
  if (site && short.length > site.length && short.toLowerCase().startsWith(site.toLowerCase())) {
    short = short.slice(site.length).replace(/^[\s:·–—-]+/, '')
  }
  return short.length > 12 ? `${short.slice(0, 11)}…` : short || name
}
