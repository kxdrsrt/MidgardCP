import { useQuery } from '@tanstack/react-query'
import { Link, createFileRoute } from '@tanstack/react-router'
import { Plus } from 'lucide-react'
import { useTranslation } from 'react-i18next'
import { FormError } from '@/components/form'
import { Loading } from '@/components/loading'
import { Badge } from '@/components/ui/badge'
import { Button } from '@/components/ui/button'
import { Card } from '@/components/ui/card'
import { api } from '@/lib/api'
import type { Schemas } from '@/lib/session'

export const Route = createFileRoute('/admin/pages/')({ component: AdminPages })

export function useAdminPages() {
  return useQuery({ queryKey: ['admin-pages'], queryFn: () => api<Schemas['PageEdit'][]>('/admin/pages') })
}

function AdminPages() {
  const { t } = useTranslation()
  const q = useAdminPages()
  return (
    <div className="grid gap-4">
      <div className="flex items-center justify-between gap-4">
        <h1 className="text-2xl font-semibold">{t('pages.title')}</h1>
        <Button asChild>
          <Link to="/admin/pages/$slug" params={{ slug: 'new' }}>
            <Plus /> {t('pages.new')}
          </Link>
        </Button>
      </div>
      <FormError error={q.error} />
      <Card className="overflow-hidden py-0">
        {q.isPending && <Loading rows={3} />}
        {q.data?.length === 0 && <p className="p-6 text-sm text-muted-foreground">{t('pages.none')}</p>}
        <ul className="divide-y">
          {q.data?.map((p) => (
            <li key={p.slug}>
              <Link to="/admin/pages/$slug" params={{ slug: p.slug }} className="flex flex-wrap items-center gap-x-3 gap-y-1 px-4 py-3 outline-none hover:bg-muted/50 focus-visible:bg-muted/50">
                <span className="min-w-0 flex-1 truncate font-medium">{p.title}</span>
                <code className="text-xs text-muted-foreground">/p/{p.slug}</code>
                {p.in_nav && <Badge variant="outline">{t('pages.inNav')}</Badge>}
                {!p.published && <Badge variant="secondary">{t('news.draft')}</Badge>}
              </Link>
            </li>
          ))}
        </ul>
      </Card>
    </div>
  )
}
