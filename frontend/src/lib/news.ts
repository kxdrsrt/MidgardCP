import { keepPreviousData, useQuery } from '@tanstack/react-query'
import { useTranslation } from 'react-i18next'
import { api } from './api'
import type { Schemas } from './session'

export type News = Schemas['NewsView']

/** Published news for a realm (plus news for every realm), pinned first. */
export function useNews(realm: string | undefined, offset = 0, limit = 10) {
  const q = new URLSearchParams({ offset: String(offset), limit: String(limit) })
  if (realm) q.set('realm', realm)
  return useQuery({
    queryKey: ['news', realm, offset, limit],
    queryFn: () => api<Schemas['NewsPage']>(`/news?${q}`),
    placeholderData: keepPreviousData,
    staleTime: 60_000,
  })
}

export function useArticle(id: number) {
  return useQuery({ queryKey: ['news', 'article', id], queryFn: () => api<News>(`/news/${id}`) })
}

export function useDate() {
  const { i18n } = useTranslation()
  const f = new Intl.DateTimeFormat(i18n.language, { dateStyle: 'long' })
  return (iso: string | null | undefined) => (iso ? f.format(new Date(iso)) : '')
}
