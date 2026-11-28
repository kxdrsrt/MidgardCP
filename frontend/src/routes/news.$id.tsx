import { Link, createFileRoute } from '@tanstack/react-router'
import { ChevronLeft } from 'lucide-react'
import { useTranslation } from 'react-i18next'
import { FormError } from '@/components/form'
import { Loading } from '@/components/loading'
import { useArticle, useDate } from '@/lib/news'

export const Route = createFileRoute('/news/$id')({ component: Article })

function Article() {
  const { t } = useTranslation()
  const { id } = Route.useParams()
  const q = useArticle(Number(id))
  const date = useDate()
  const n = q.data
  return (
    <article className="mx-auto grid w-full max-w-2xl gap-6">
      <Link to="/news" className="inline-flex w-fit items-center gap-1 text-sm text-muted-foreground hover:text-foreground">
        <ChevronLeft className="size-4" aria-hidden /> {t('news.title')}
      </Link>
      {q.isPending && <Loading rows={6} />}
      <FormError error={q.error} />
      {n && (
        <>
          <header className="grid gap-2">
            <h1 className="text-3xl font-semibold sm:text-4xl">{n.title}</h1>
            <p className="text-sm text-muted-foreground">
              <time dateTime={n.published_at ?? undefined}>{date(n.published_at)}</time>
              {n.author && <> · {n.author}</>}
            </p>
          </header>
          <div className="article" dangerouslySetInnerHTML={{ __html: n.html }} />
        </>
      )}
    </article>
  )
}
