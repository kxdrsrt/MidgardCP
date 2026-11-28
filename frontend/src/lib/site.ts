import { useQuery } from '@tanstack/react-query'
import { useTranslation } from 'react-i18next'
import { api } from './api'
import type { Schemas } from './session'

export type Site = Schemas['SiteView']
export type RealmFacts = Schemas['RealmFacts']

export function useSite() {
  return useQuery({ queryKey: ['site'], queryFn: () => api<Site>('/site'), staleTime: 5 * 60_000 })
}

/** The server's name, or "MidgardCP" until the owner sets one. */
export function useSiteName() {
  return useSite().data?.name || 'MidgardCP'
}

/** rAthena rate units (100 = 1x) → "1,000x", "2.5x". */
export function useRate() {
  const { i18n } = useTranslation()
  const f = new Intl.NumberFormat(i18n.language, { maximumFractionDigits: 2 })
  return (v: number) => `${f.format(v / 100)}x`
}
