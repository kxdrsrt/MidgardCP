import { Link, createFileRoute } from '@tanstack/react-router'
import { Download, ExternalLink, MessagesSquare, UserPlus } from 'lucide-react'
import type { ReactNode } from 'react'
import { useTranslation } from 'react-i18next'
import { NewsList } from '@/components/news/news-list'
import { StatusCard } from '@/components/public/status-card'
import { Button } from '@/components/ui/button'
import { Card, CardContent } from '@/components/ui/card'
import { useDownloads } from '@/lib/content'
import { useNews } from '@/lib/news'
import { useStatus } from '@/lib/public'
import { useRealm } from '@/lib/realm'
import { useSession } from '@/lib/session'
import { useSite } from '@/lib/site'

export const Route = createFileRoute('/')({ component: Home })

function Home() {
  const { t } = useTranslation()
  const status = useStatus()
  const session = useSession().data
  const site = useSite().data
  const realms = status.data ?? []
  const news = useNews(useRealm().realm?.id, 0, 3).data
  const hasDownloads = (useDownloads().data?.length ?? 0) > 0
  const name = site?.name || 'MidgardCP'
  const discord = site?.links.find((l) => /discord\.(gg|com)\//i.test(l.url))
  const others = site?.links.filter((l) => l !== discord) ?? []
  return (
    <div className="mx-auto grid max-w-5xl gap-12">
      <Hero image={site?.hero_url ?? null}>
        <h1 className="text-4xl font-semibold text-balance sm:text-6xl">{site?.name ? name : t('home.title', { name })}</h1>
        <p className={`max-w-2xl text-lg text-balance sm:text-xl ${site?.hero_url ? 'text-foreground/90' : 'text-muted-foreground'}`}>{site?.tagline || t('home.lead')}</p>
        <div className="flex flex-wrap gap-3 pt-2">
          {!session?.authenticated && (
            <Button asChild size="lg">
              <Link to="/register"><UserPlus /> {t('home.cta')}</Link>
            </Button>
          )}
          {hasDownloads && (
            <Button asChild size="lg" variant={session?.authenticated ? 'default' : 'outline'}>
              <Link to="/downloads"><Download /> {t('home.download')}</Link>
            </Button>
          )}
          {discord && (
            <Button asChild size="lg" variant="outline">
              <a href={discord.url} rel="noopener noreferrer nofollow"><MessagesSquare /> {discord.label}</a>
            </Button>
          )}
        </div>
        {others.length > 0 && (
          <ul className="flex flex-wrap gap-x-5 gap-y-1 text-sm">
            {others.map((l) => (
              <li key={l.url}>
                <a href={l.url} rel="noopener noreferrer nofollow" className="inline-flex items-center gap-1 text-muted-foreground underline-offset-4 hover:text-foreground hover:underline">
                  {l.label} <ExternalLink className="size-3.5" aria-hidden />
                </a>
              </li>
            ))}
          </ul>
        )}
      </Hero>

      {site && site.highlights.length > 0 && (
        <section className="grid gap-4 sm:grid-cols-2 lg:grid-cols-3" aria-label={t('site.highlights')}>
          {site.highlights.map((h) => (
            <Card key={h.title} className="gap-2 py-5">
              <CardContent className="grid gap-1.5">
                <h2 className="font-semibold">{h.title}</h2>
                <p className="text-sm text-muted-foreground">{h.text}</p>
              </CardContent>
            </Card>
          ))}
        </section>
      )}

      <section className="grid gap-3" aria-live="polite">
        <h2 className="text-lg font-medium">{t('status.title')}</h2>
        {status.isSuccess && realms.length === 0 && <p className="text-sm text-muted-foreground">{t('home.noRealms')}</p>}
        <div className="grid gap-4 md:grid-cols-2">
          {realms.map((r) => (
            <StatusCard key={r.id} status={r} facts={site?.realms.find((f) => f.id === r.id)} />
          ))}
        </div>
      </section>

      {news && news.total > 0 && (
        <section className="grid gap-4">
          <div className="flex items-baseline justify-between gap-4">
            <h2 className="text-lg font-medium">{t('news.title')}</h2>
            {news.total > news.items.length && (
              <Link to="/news" className="text-sm text-accent-ink underline-offset-4 hover:underline">
                {t('news.all')}
              </Link>
            )}
          </div>
          <NewsList items={news.items} />
        </section>
      )}

      {site?.about_html && (
        <section className="grid gap-3">
          <h2 className="text-lg font-medium">{t('site.about', { name })}</h2>
          <div className="article max-w-3xl" dangerouslySetInnerHTML={{ __html: site.about_html }} />
        </section>
      )}
    </div>
  )
}

/**
 * The opening band: the owner's banner behind the name, with a scrim from the page colour so text keeps its contrast
 * on any artwork. Without a banner, a quiet surface in the theme's colours.
 */
function Hero({ image, children }: { image: string | null; children: ReactNode }) {
  return (
    <section className="relative isolate -mx-4 overflow-hidden px-6 pt-16 pb-12 sm:mx-0 sm:rounded-2xl sm:px-12 sm:pt-24 sm:pb-16">
      {image ? (
        <>
          <img src={image} alt="" className="absolute inset-0 -z-20 size-full object-cover" fetchPriority="high" />
          {/* Two scrims: from the bottom and from the text side, so the copy stays readable on any artwork. */}
          <div className="absolute inset-0 -z-10 bg-gradient-to-t from-background via-background/70 to-background/20" aria-hidden />
          <div className="absolute inset-0 -z-10 bg-gradient-to-r from-background/90 via-background/55 to-transparent" aria-hidden />
        </>
      ) : (
        <div className="absolute inset-0 -z-10 bg-gradient-to-br from-card via-background to-background ring-1 ring-border ring-inset sm:rounded-2xl" aria-hidden />
      )}
      <div className="grid max-w-3xl gap-4">{children}</div>
    </section>
  )
}
