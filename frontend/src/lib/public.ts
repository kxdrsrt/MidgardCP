import { keepPreviousData, useQuery } from '@tanstack/react-query'
import { useTranslation } from 'react-i18next'
import { api } from './api'
import type { Schemas } from './session'

export type RealmStatus = Schemas['RealmStatus']

/** Status of every realm; the server checks every 30 s, the page asks every 15 s. */
export function useStatus() {
  return useQuery({ queryKey: ['status'], queryFn: () => api<RealmStatus[]>('/status'), refetchInterval: 15_000 })
}

export function useHistory(realm: string, range: '24h' | '7d' = '24h') {
  return useQuery({
    queryKey: ['status-history', realm, range],
    queryFn: () => api<Schemas['HistoryPoint'][]>(`/status/${realm}/history?range=${range}`),
    refetchInterval: 60_000,
  })
}

export function useClasses() {
  return useQuery({ queryKey: ['classes'], queryFn: () => api<Schemas['ClassView'][]>('/classes'), staleTime: Infinity })
}

/** Paged list endpoints keep showing the previous page while the next one loads. */
export function usePaged<T>(key: unknown[], path: string | null) {
  return useQuery({
    queryKey: key,
    queryFn: () => api<T>(path!),
    enabled: path !== null,
    placeholderData: keepPreviousData,
    refetchInterval: 60_000,
  })
}

export function useFormat() {
  const { i18n } = useTranslation()
  const num = new Intl.NumberFormat(i18n.language)
  const rel = new Intl.RelativeTimeFormat(i18n.language, { numeric: 'auto' })
  return {
    num: (n: number | null | undefined) => (n == null ? '–' : num.format(n)),
    /** "5 minutes ago" for a past RFC 3339 time. */
    ago: (iso: string | null | undefined) => {
      if (!iso) return '–'
      const s = Math.round((Date.parse(iso) - Date.now()) / 1000)
      const abs = Math.abs(s)
      if (abs < 60) return rel.format(s, 'second')
      if (abs < 3600) return rel.format(Math.round(s / 60), 'minute')
      if (abs < 86400) return rel.format(Math.round(s / 3600), 'hour')
      return rel.format(Math.round(s / 86400), 'day')
    },
    /** "3 d 4 h" since an RFC 3339 time. */
    since: (iso: string | null | undefined) => {
      if (!iso) return '–'
      const m = Math.max(0, Math.floor((Date.now() - Date.parse(iso)) / 60000))
      const d = Math.floor(m / 1440)
      const h = Math.floor((m % 1440) / 60)
      return d > 0 ? `${d} d ${h} h` : h > 0 ? `${h} h ${m % 60} min` : `${m} min`
    },
  }
}
