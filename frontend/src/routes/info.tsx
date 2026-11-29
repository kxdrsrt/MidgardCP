import { Link, createFileRoute } from '@tanstack/react-router'
import { Coins, Gauge, Layers, Palette, Skull, Sparkles, Tag, Terminal, Users, Sword, type LucideIcon } from 'lucide-react'
import { type ReactNode, useMemo } from 'react'
import { useTranslation } from 'react-i18next'
import { Page } from '@/components/form'
import { StateBadge } from '@/components/public/status-card'
import { Button } from '@/components/ui/button'
import { Card, CardContent, CardHeader, CardTitle } from '@/components/ui/card'
import { useLocalizedPage } from '@/lib/content'
import { useStatus } from '@/lib/public'
import { selectRealm, shortRealmName, useRealm } from '@/lib/realm'
import { useRate, useSite, useSiteName } from '@/lib/site'

export const Route = createFileRoute('/info')({ component: ServerInfo })

/** An icon for a section by its heading (English or German); the page text itself has no icons. */
function iconFor(title: string): LucideIcon {
  const t = title.toLowerCase()
  if (/command|befehl/.test(t)) return Terminal
  if (/quality|komfort/.test(t)) return Sparkles
  if (/party|guild|gilde|social/.test(t)) return Users
  if (/look|aussehen/.test(t)) return Palette
  if (/bio lab|dungeon/.test(t)) return Skull
  if (/gold/.test(t)) return Coins
  if (/price|preis/.test(t)) return Tag
  if (/rate|raten/.test(t)) return Gauge
  return Layers
}

type Section = { title: string | null; html: string }

/** Cuts a page's HTML at its `<h3>` headings: the text before the first one, then one section per heading. */
function sections(html: string): Section[] {
  const body = new DOMParser().parseFromString(html, 'text/html').body
  const out: Section[] = [{ title: null, html: '' }]
  for (const node of Array.from(body.childNodes)) {
    if (node instanceof HTMLElement && node.tagName === 'H3') out.push({ title: node.textContent ?? '', html: '' })
    else out[out.length - 1].html += node instanceof HTMLElement ? node.outerHTML : (node.textContent ?? '')
  }
  return out.filter((s) => s.title !== null || s.html.trim() !== '')
}

/** The text of an owner-written page (Staff → Pages: `info-<realm id>` for one realm, `info-common` for both). */
function Text({ slug }: { slug: string }) {
  const { t } = useTranslation()
  const q = useLocalizedPage(slug)
  const parts = useMemo(() => (q.data ? sections(q.data.html) : []), [q.data])
  if (q.isPending) return <p className="text-sm text-muted-foreground">{t('common.loading')}</p>
  if (!q.data) return <p className="text-sm text-muted-foreground">{t('info.empty')}</p>
  return (
    <div className="grid gap-5">
      {parts.map((s, i) => {
        const Icon = s.title ? iconFor(s.title) : null
        return (
          <section key={i} className="info-section grid gap-2.5">
            {s.title && Icon && (
              <h3 className="flex items-center gap-2 text-base font-semibold">
                <span className="inline-flex size-7 items-center justify-center rounded-md bg-accent text-accent-ink">
                  <Icon className="size-4" aria-hidden />
                </span>
                {s.title}
              </h3>
            )}
            <div className="article text-sm" dangerouslySetInnerHTML={{ __html: s.html }} />
          </section>
        )
      })}
    </div>
  )
}

function RealmCard({ id, name }: { id: string; name: string }) {
  const { t } = useTranslation()
  const status = (useStatus().data ?? []).find((s) => s.id === id)
  return (
    <Card className="h-fit">
      <CardHeader className="flex flex-row items-start justify-between gap-3">
        <div className="grid gap-1">
          <CardTitle className="flex items-center gap-2 text-lg">
            <Sword className="size-5 text-accent-ink" aria-hidden />
            {name}
          </CardTitle>
          <p className="text-xs tracking-wide text-muted-foreground uppercase">{t('info.only')}</p>
        </div>
        {status && <StateBadge state={status.state} />}
      </CardHeader>
      <CardContent className="grid gap-4">
        <Text slug={`info-${id}`} />
        <Button asChild variant="outline" size="sm" className="w-fit">
          <Link to="/online" onClick={() => selectRealm(id)}>
            {t('info.details')}
          </Link>
        </Button>
      </CardContent>
    </Card>
  )
}

/** The rates of the realms next to each other. */
function RatesTable({ realms }: { realms: { id: string; name: string }[] }) {
  const { t } = useTranslation()
  const rate = useRate()
  const facts = useSite().data?.realms ?? []
  const rows: [string, (r: NonNullable<(typeof facts)[number]['rates']>) => number][] = [
    [t('site.rate.base'), (r) => r.base_exp],
    [t('site.rate.job'), (r) => r.job_exp],
    [t('site.rate.drop'), (r) => r.drop_common],
    [t('site.rate.card'), (r) => r.drop_card],
  ]
  if (realms.length === 0 || !facts.some((f) => f.rates)) return null
  return (
    <Card>
      <CardHeader>
        <CardTitle className="flex items-center gap-2 text-lg">
          <Gauge className="size-5 text-accent-ink" aria-hidden />
          {t('info.rates')}
        </CardTitle>
      </CardHeader>
      <CardContent>
        <div className="article info-section">
          <table>
            <thead>
              <tr>
                <th />
                {realms.map((r) => (
                  <th key={r.id}>{r.name}</th>
                ))}
              </tr>
            </thead>
            <tbody>
              {rows.map(([label, get]) => (
                <tr key={label}>
                  <th>{label}</th>
                  {realms.map((r) => {
                    const rates = facts.find((f) => f.id === r.id)?.rates
                    return <td key={r.id} className="font-semibold tabular-nums text-accent-ink">{rates ? rate(get(rates)) : '–'}</td>
                  })}
                </tr>
              ))}
            </tbody>
          </table>
        </div>
      </CardContent>
    </Card>
  )
}

function Column({ children }: { children: ReactNode }) {
  return <div className="grid content-start gap-4">{children}</div>
}

function ServerInfo() {
  const { t } = useTranslation()
  const { realms } = useRealm()
  const siteName = useSiteName()
  const named = realms.map((r) => ({ id: r.id, name: shortRealmName(r.name, siteName) }))
  const [left, right] = named
  // The first realm on the left, the second on the right, what both have in the middle (first on small screens)
  return (
    <Page title={t('info.title')} wide>
      <p className="max-w-2xl text-muted-foreground">{t('info.lead')}</p>
      <RatesTable realms={named} />
      <div className="grid items-start gap-4 lg:grid-cols-[1fr_1.35fr_1fr]">
        {left && (
          <div className="lg:order-1">
            <Column>
              <RealmCard id={left.id} name={left.name} />
            </Column>
          </div>
        )}
        <Card className="h-fit lg:order-2 max-lg:order-first">
          <CardHeader>
            <CardTitle className="flex items-center gap-2 text-lg">
              <Layers className="size-5 text-accent-ink" aria-hidden />
              {t('info.both')}
            </CardTitle>
          </CardHeader>
          <CardContent>
            <Text slug="info-common" />
          </CardContent>
        </Card>
        {right && (
          <div className="lg:order-3">
            <Column>
              <RealmCard id={right.id} name={right.name} />
            </Column>
          </div>
        )}
      </div>
    </Page>
  )
}
