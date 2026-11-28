import { useQuery, useQueryClient } from '@tanstack/react-query'
import { api, setCsrfToken } from './api'
import type { components } from './api.gen'

export type Schemas = components['schemas']
export type AccountView = Schemas['AccountView']
export type SessionView = Schemas['SessionView']

export const sessionKey = ['session'] as const

export function useSession() {
  return useQuery({ queryKey: sessionKey, queryFn: () => api<SessionView>('/auth/session'), staleTime: 60_000 })
}

/** Put a session returned by login/register/setup into the cache. */
export function useSetSession() {
  const qc = useQueryClient()
  return (s: SessionView) => {
    setCsrfToken(s.csrf_token)
    qc.setQueryData(sessionKey, s)
  }
}

export type Realm = Schemas['RealmView']

export function useRealms() {
  return useQuery({ queryKey: ['realms'], queryFn: () => api<Realm[]>('/realms'), staleTime: 300_000 })
}
