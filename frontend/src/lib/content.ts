import { useQuery } from '@tanstack/react-query'
import { useTranslation } from 'react-i18next'
import { api } from './api'
import type { Schemas } from './session'

export function usePages() {
  return useQuery({ queryKey: ['pages'], queryFn: () => api<Schemas['PageLink'][]>('/pages'), staleTime: 5 * 60_000 })
}

export function usePage(slug: string) {
  return useQuery({ queryKey: ['pages', slug], queryFn: () => api<Schemas['PageView']>(`/pages/${slug}`) })
}

/**
 * A page in the visitor's language: `<slug>-de` for German if the owner wrote one, else `<slug>`. `null` when there is
 * no such page at all (the section that shows it stays out).
 */
export function useLocalizedPage(slug: string) {
  const { i18n } = useTranslation()
  const de = i18n.resolvedLanguage === 'de'
  return useQuery({
    queryKey: ['pages', slug, de ? 'de' : 'en'],
    queryFn: async () => {
      if (de) {
        try {
          return await api<Schemas['PageView']>(`/pages/${slug}-de`)
        } catch {
          // no German version: the base page below
        }
      }
      try {
        return await api<Schemas['PageView']>(`/pages/${slug}`)
      } catch {
        return null
      }
    },
    staleTime: 5 * 60_000,
  })
}

export function useDownloads() {
  return useQuery({ queryKey: ['downloads'], queryFn: () => api<Schemas['DownloadView'][]>('/downloads'), staleTime: 60_000 })
}

/** 3221225472 → "3 GB" (binary units, as file managers on Windows show them). */
export function useBytes() {
  const { i18n } = useTranslation()
  return (n: number | null | undefined) => {
    if (n == null) return ''
    const units = ['B', 'KB', 'MB', 'GB', 'TB']
    let v = n
    let u = 0
    while (v >= 1024 && u < units.length - 1) {
      v /= 1024
      u++
    }
    return `${new Intl.NumberFormat(i18n.language, { maximumFractionDigits: v < 10 && u > 0 ? 1 : 0 }).format(v)} ${units[u]}`
  }
}
