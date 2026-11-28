import { createFileRoute, useNavigate } from '@tanstack/react-router'
import { useTranslation } from 'react-i18next'
import { FormError, Page } from '@/components/form'
import { Loading } from '@/components/loading'
import { NewsList } from '@/components/news/news-list'
import { Pager } from '@/components/public/pager'
import { useNews } from '@/lib/news'
import { useRealm } from '@/lib/realm'

const SIZE = 10

export const Route = createFileRoute('/news/')({
  validateSearch: (s: Record<string, unknown>): { offset?: number } => ({
    offset: typeof s.offset === 'number' && s.offset > 0 ? s.offset : undefined,
  }),
  component: NewsPage,
})

function NewsPage() {
  const { t } = useTranslation()
  const realm = useRealm().realm
  const offset = Route.useSearch().offset ?? 0
  const navigate = useNavigate({ from: '/news/' })
  const q = useNews(realm?.id, offset, SIZE)
  return (
    <Page title={t('news.title')}>
      {q.isPending && <Loading rows={4} />}
      <FormError error={q.error} />
      {q.data && q.data.total === 0 && <p className="text-muted-foreground">{t('news.empty')}</p>}
      {q.data && <NewsList items={q.data.items} />}
      {q.data && <Pager offset={offset} total={q.data.total} size={SIZE} onChange={(o) => navigate({ search: { offset: o || undefined } })} />}
    </Page>
  )
}
