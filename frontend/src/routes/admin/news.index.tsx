import { useQuery } from '@tanstack/react-query'
import { Link, createFileRoute } from '@tanstack/react-router'
import { Pin, Plus } from 'lucide-react'
import { useTranslation } from 'react-i18next'
import { FormError } from '@/components/form'
import { Loading } from '@/components/loading'
import { Badge } from '@/components/ui/badge'
import { Button } from '@/components/ui/button'
import { Card } from '@/components/ui/card'
import { api } from '@/lib/api'
import { useDate } from '@/lib/news'
import type { Schemas } from '@/lib/session'

export const Route = createFileRoute('/admin/news/')({ component: AdminNews })

export function useAdminNews() {
  return useQuery({ queryKey: ['admin-news'], queryFn: () => api<Schemas['NewsEdit'][]>('/admin/news') })
}

function AdminNews() {
  const { t } = useTranslation()
  const q = useAdminNews()
  const date = useDate()
  return (
    <div className="grid gap-4">
      <div className="flex items-center justify-between gap-4">
        <h1 className="text-2xl font-semibold">{t('news.title')}</h1>
        <Button asChild>
          <Link to="/admin/news/$id" params={{ id: 'new' }}>
            <Plus /> {t('news.new')}
          </Link>
        </Button>
      </div>
      <FormError error={q.error} />
      <Card className="overflow-hidden py-0">
        {q.isPending && <Loading rows={4} />}
        {q.data?.length === 0 && <p className="p-6 text-sm text-muted-foreground">{t('news.emptyStaff')}</p>}
        <ul className="divide-y">
          {q.data?.map((n) => (
            <li key={n.id}>
              <Link to="/admin/news/$id" params={{ id: String(n.id) }} className="flex flex-wrap items-center gap-x-3 gap-y-1 px-4 py-3 hover:bg-muted/50 focus-visible:bg-muted/50 outline-none">
                <span className="min-w-0 flex-1 truncate font-medium">{n.title}</span>
                {n.pinned && <Pin className="size-4 text-accent-ink" aria-label={t('news.pinned')} />}
                {n.realm && <Badge variant="outline">{n.realm}</Badge>}
                {n.published_at ? (
                  <span className="text-sm text-muted-foreground tabular-nums">{date(n.published_at)}</span>
                ) : (
                  <Badge variant="secondary">{t('news.draft')}</Badge>
                )}
              </Link>
            </li>
          ))}
        </ul>
      </Card>
    </div>
  )
}
