import { Link } from '@tanstack/react-router'
import { useMemo } from 'react'
import { Pin } from 'lucide-react'
import { useTranslation } from 'react-i18next'
import { Badge } from '@/components/ui/badge'
import { type News, useDate } from '@/lib/news'
import { useRealm } from '@/lib/realm'

/** One article as a teaser: date, title, the first lines; the whole row opens the article. */
export function NewsTeaser({ n }: { n: News }) {
  const { t } = useTranslation()
  const date = useDate()
  const realms = useRealm().realms
  const realmName = n.realm ? (realms.find((r) => r.id === n.realm)?.name ?? n.realm) : null
  const excerpt = useMemo(() => plainText(n.html), [n.html])
  return (
    <article className="group relative grid gap-1.5 py-5 first:pt-0 last:pb-0">
      <div className="flex flex-wrap items-center gap-2 text-xs text-muted-foreground">
        {n.pinned && (
          <span className="inline-flex items-center gap-1 font-medium text-accent-ink">
            <Pin className="size-3.5" aria-hidden /> {t('news.pinned')}
          </span>
        )}
        <time dateTime={n.published_at ?? undefined}>{date(n.published_at)}</time>
        {realmName && <Badge variant="outline">{realmName}</Badge>}
      </div>
      <h3 className="text-lg font-semibold">
        <Link to="/news/$id" params={{ id: String(n.id) }} className="outline-none after:absolute after:inset-0 after:content-[''] focus-visible:underline group-hover:underline underline-offset-4">
          {n.title}
        </Link>
      </h3>
      <p className="line-clamp-3 text-sm text-muted-foreground">{excerpt}</p>
    </article>
  )
}

/** The article's text without markup, for teasers (block elements would defeat line clamping). */
function plainText(html: string) {
  const doc = new DOMParser().parseFromString(html, 'text/html')
  doc.querySelectorAll('h1, h2, h3, h4, li, p, th, td').forEach((el) => el.append(' '))
  return (doc.body.textContent ?? '').replace(/\s+/g, ' ').trim()
}

export function NewsList({ items }: { items: News[] }) {
  return (
    <div className="divide-y">
      {items.map((n) => (
        <NewsTeaser key={n.id} n={n} />
      ))}
    </div>
  )
}
