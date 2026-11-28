import { useQuery } from '@tanstack/react-query'
import { api } from './api'
import type { Schemas } from './session'

/** The signed-in account's roles and permissions (empty for players). */
export function usePermissions(enabled = true) {
  return useQuery({
    queryKey: ['permissions'],
    queryFn: () => api<Schemas['StaffMe']>('/me/permissions'),
    staleTime: 60_000,
    enabled,
  })
}

export function can(me: Schemas['StaffMe'] | undefined, p: string) {
  return !!me?.permissions.some((x) => x === '*' || x === p)
}
