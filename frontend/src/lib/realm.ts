import { useSyncExternalStore } from 'react'
import { useRealms } from './session'

// The realm the player looks at, shared by every page and remembered in the browser.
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

/** Selected realm; falls back to the first configured one when the stored id no longer exists. */
export function useRealm() {
  const realms = useRealms().data ?? []
  const id = useSyncExternalStore(subscribe, () => stored)
  const realm = realms.find((r) => r.id === id) ?? realms[0]
  return { realm, realms }
}
