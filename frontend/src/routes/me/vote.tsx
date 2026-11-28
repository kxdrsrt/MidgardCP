import { useQuery } from '@tanstack/react-query'
import { createFileRoute } from '@tanstack/react-router'
import { Check, Coins, ExternalLink, Hourglass } from 'lucide-react'
import { useEffect, useState } from 'react'
import type { TFunction } from 'i18next'
import { useTranslation } from 'react-i18next'
import { FormError, Page } from '@/components/form'
import { ItemIcon } from '@/components/item-icon'
import { Loading } from '@/components/loading'
import { Button } from '@/components/ui/button'
import { Card, CardContent } from '@/components/ui/card'
import { api } from '@/lib/api'
import type { Schemas } from '@/lib/session'

export const Route = createFileRoute('/me/vote')({ component: Vote })

type Site = Schemas['VoteSiteView']

/** How long the page keeps asking after a vote; toplists confirm within seconds to a few minutes (TopG retries after 5 and 10). */
const WATCH_MS = 3 * 60_000

function Vote() {
  const { t, i18n } = useTranslation()
  const [watching, setWatching] = useState<Record<string, number>>({})
  const [now, setNow] = useState(() => Date.now())
  const busy = Object.values(watching).some((until) => until > now)
  const q = useQuery({
    queryKey: ['vote'],
    queryFn: () => api<Schemas['VoteView']>('/me/vote'),
    refetchInterval: busy ? 10_000 : 60_000,
  })
  const wallet = useQuery({ queryKey: ['wallet'], queryFn: () => api<Schemas['WalletView']>('/me/wallet'), refetchInterval: busy ? 10_000 : false })
  const num = new Intl.NumberFormat(i18n.language)
  useEffect(() => {
    const id = setInterval(() => setNow(Date.now()), busy ? 1_000 : 30_000)
    return () => clearInterval(id)
  }, [busy])

  const balances = wallet.data?.balances ?? []
  return (
    <Page title={t('vote.title')}>
      <p className="-mt-3 max-w-2xl text-sm text-muted-foreground">{t('vote.lead')}</p>
      {balances.length > 0 && (
        <dl className="flex gap-6 text-sm" aria-label={t('attendance.balance')}>
          {balances.map((b) => (
            <div key={b.currency} className="grid">
              <dt className="text-muted-foreground">{t(`currency.${b.currency}`)}</dt>
              <dd className="text-lg font-semibold tabular-nums">{num.format(b.balance)}</dd>
            </div>
          ))}
        </dl>
      )}
      {q.isPending && <Loading rows={3} />}
      {q.isError && <FormError error={q.error} />}
      {q.isSuccess && q.data.sites.length === 0 && <p className="text-sm text-muted-foreground">{t('vote.none')}</p>}
      <ul className="grid gap-3 sm:grid-cols-2">
        {q.data?.sites.map((s) => (
          <SiteCard key={s.id} site={s} now={now} watching={(watching[s.id] ?? 0) > now}
            onVote={() => setWatching((w) => ({ ...w, [s.id]: Date.now() + WATCH_MS }))} />
        ))}
      </ul>
    </Page>
  )
}

function SiteCard({ site, now, watching, onVote }: { site: Site; now: number; watching: boolean; onVote: () => void }) {
  const { t, i18n } = useTranslation()
  const num = new Intl.NumberFormat(i18n.language)
  const next = site.next_at ? new Date(site.next_at).getTime() : null
  const waiting = next !== null && next > now
  const r = site.reward
  const reward = r.kind === 'points'
    ? `+${num.format(r.amount)} ${t(`currency.${r.currency}`)}`
    : `${r.amount > 1 ? `${num.format(r.amount)} × ` : ''}${r.name ?? `#${r.nameid}`}`
  return (
    <li>
      <Card className="h-full">
        <CardContent className="flex h-full items-center gap-4">
          <span className="grid size-12 shrink-0 place-items-center rounded-xl bg-muted">
            {r.kind === 'item' && r.nameid ? <ItemIcon id={r.nameid} scale={2} /> : <Coins className="size-6 text-primary" aria-hidden />}
          </span>
          <div className="grid min-w-0 flex-1">
            <span className="truncate font-semibold">{site.name}</span>
            <span className="truncate text-sm text-muted-foreground">{reward}</span>
            <span className="text-xs text-muted-foreground" aria-live="polite">
              {waiting && watching ? (
                <span className="inline-flex items-center gap-1 text-primary"><Check className="size-3.5" aria-hidden /> {t('vote.counted')}</span>
              ) : waiting ? (
                t('vote.again', { time: until(next!, now, t) })
              ) : watching ? (
                <span className="inline-flex items-center gap-1"><Hourglass className="size-3.5 motion-safe:animate-pulse" aria-hidden /> {t('vote.waiting')}</span>
              ) : (
                t('vote.every', { count: site.cooldown_hours })
              )}
            </span>
          </div>
          {waiting ? (
            <Button variant="outline" disabled className="shrink-0">
              <Check /> {t('vote.done')}
            </Button>
          ) : (
            <Button asChild className="shrink-0">
              <a href={site.vote_url} target="_blank" rel="noopener noreferrer" onClick={onVote}>
                <ExternalLink /> {t('vote.vote')}
              </a>
            </Button>
          )}
        </CardContent>
      </Card>
    </li>
  )
}

function until(at: number, now: number, t: TFunction) {
  const min = Math.max(1, Math.ceil((at - now) / 60_000))
  const h = Math.floor(min / 60)
  return h > 0 ? t('attendance.hm', { h, m: min % 60 }) : t('attendance.m', { m: min })
}
