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
