import { Link } from '@tanstack/react-router'
import { useTranslation } from 'react-i18next'
import { Card, CardContent, CardHeader, CardTitle } from '@/components/ui/card'
import { type RealmStatus, useFormat, useHistory } from '@/lib/public'
import { selectRealm } from '@/lib/realm'
import { type RealmFacts, useRate } from '@/lib/site'
import { cn } from '@/lib/utils'

const dot: Record<string, string> = {
  online: 'bg-success',
  degraded: 'bg-warning',
  offline: 'bg-destructive',
  unknown: 'bg-muted-foreground',
}

export function StateBadge({ state }: { state: string }) {
  const { t } = useTranslation()
  return (
    <span className="inline-flex items-center gap-2 text-sm">
      <span className={cn('size-2.5 rounded-full', dot[state] ?? dot.unknown, state === 'online' && 'animate-pulse')} aria-hidden />
      {t(`status.state.${state}`)}
    </span>
  )
}

/** Players over the last 24 h (highest value per 5 minutes). */
function Sparkline({ realm }: { realm: string }) {
  const { t } = useTranslation()
  const points = useHistory(realm).data ?? []
  if (points.length < 2) return null
  const w = 240
  const h = 48
  const max = Math.max(1, ...points.map((p) => p.players ?? 0))
  const t0 = Date.parse(points[0].at)
  const span = Math.max(1, Date.parse(points[points.length - 1].at) - t0)
  const xy = (p: (typeof points)[number], v: number) => `${((Date.parse(p.at) - t0) / span) * w},${h - (v / max) * (h - 4) - 2}`
  const line = points.map((p) => xy(p, p.players ?? 0)).join(' ')
  return (
    <svg viewBox={`0 0 ${w} ${h}`} className="h-12 w-full text-accent-ink" preserveAspectRatio="none" role="img" aria-label={t('status.chart')}>
      <polyline points={line} fill="none" stroke="currentColor" strokeWidth="1.5" vectorEffect="non-scaling-stroke" />
    </svg>
  )
}

/** Base/job experience and drop rates of a realm, as players know them ("1,000x"). */
export function RateLine({ facts }: { facts: RealmFacts }) {
  const { t } = useTranslation()
  const rate = useRate()
  const r = facts.rates
  if (!r) return null
  const items: [string, number][] = [
    [t('site.rate.base'), r.base_exp],
    [t('site.rate.job'), r.job_exp],
    [t('site.rate.drop'), r.drop_common],
    [t('site.rate.card'), r.drop_card],
  ]
  return (
    <dl className="flex flex-wrap gap-x-4 gap-y-1 text-sm">
      {items.map(([label, v]) => (
        <div key={label} className="flex items-baseline gap-1.5">
          <dt className="text-muted-foreground">{label}</dt>
          <dd className="font-semibold tabular-nums text-accent-ink">{rate(v)}</dd>
        </div>
      ))}
    </dl>
  )
}

export function StatusCard({ status, facts }: { status: RealmStatus; facts?: RealmFacts }) {
  const { t } = useTranslation()
  const f = useFormat()
  return (
    <Card className="relative transition-colors hover:border-accent-ink/50">
      <CardHeader className="flex flex-row items-start justify-between gap-4">
        <div className="grid gap-1">
          {/* The whole card is the link (the overlay), so a click anywhere opens the list of players of this realm. */}
          <CardTitle className="text-lg">
            <Link
              to="/online"
              onClick={() => selectRealm(status.id)}
              className="outline-none after:absolute after:inset-0 after:rounded-xl focus-visible:after:ring-[3px] focus-visible:after:ring-ring/50"
            >
              {status.name}
            </Link>
          </CardTitle>
          {facts?.mode && <span className="text-xs text-muted-foreground">{t(`site.mode.${facts.mode}`)}</span>}
        </div>
        <StateBadge state={status.state} />
      </CardHeader>
      <CardContent className="grid gap-4">
        {facts && <RateLine facts={facts} />}
        <div className="flex items-baseline gap-3">
          <span className="text-4xl font-semibold tabular-nums">{f.num(status.players)}</span>
          <span className="text-sm text-muted-foreground">
            {t('status.players')} · {t('status.vendors', { count: status.autotraders ?? 0 })}
          </span>
        </div>
        <Sparkline realm={status.id} />
        <dl className="grid grid-cols-3 gap-2 text-sm">
          <div>
            <dt className="text-muted-foreground">{t('status.peak24h')}</dt>
            <dd className="tabular-nums">{f.num(status.peak_24h)}</dd>
          </div>
          <div>
            <dt className="text-muted-foreground">{t('status.record')}</dt>
            <dd className="tabular-nums" title={status.peak_at ?? undefined}>{f.num(status.peak)}</dd>
          </div>
          <div>
            <dt className="text-muted-foreground">{t('status.uptime')}</dt>
            <dd className="tabular-nums">{f.since(status.online_since)}</dd>
          </div>
        </dl>
        {status.servers.length > 0 && (
          <ul className="flex flex-wrap gap-3 text-xs text-muted-foreground">
            {status.servers.map((s) => (
              <li key={s.server} className="inline-flex items-center gap-1.5">
                <span className={cn('size-1.5 rounded-full', s.up ? 'bg-success' : 'bg-destructive')} aria-hidden />
                {s.server} {s.up ? t('status.up') : t('status.down')}
              </li>
            ))}
          </ul>
        )}
        <p className="text-xs text-muted-foreground">{t('status.checked', { when: f.ago(status.checked_at) })}</p>
      </CardContent>
    </Card>
  )
}
