import { useQuery, useQueryClient } from '@tanstack/react-query'
import { Link, createFileRoute } from '@tanstack/react-router'
import { Check, Coins, Flame, Gift } from 'lucide-react'
import { useEffect, useState } from 'react'
import type { TFunction } from 'i18next'
import { useTranslation } from 'react-i18next'
import { FormError, Notice, Page } from '@/components/form'
import { ItemIcon } from '@/components/item-icon'
import { Loading } from '@/components/loading'
import { Button } from '@/components/ui/button'
import { Card, CardContent } from '@/components/ui/card'
import { api, post } from '@/lib/api'
import { useRewardLabel } from '@/lib/reward'
import { type Schemas, useSession } from '@/lib/session'
import { cn } from '@/lib/utils'

export const Route = createFileRoute('/me/attendance')({ component: Attendance })

type View = Schemas['AttendanceView']
type Claim = Schemas['ClaimView']

/** Re-renders every minute so a countdown stays current. */
function useMinuteTick() {
  const [now, setNow] = useState(() => Date.now())
  useEffect(() => {
    const id = setInterval(() => setNow(Date.now()), 60_000)
    return () => clearInterval(id)
  }, [])
  return now
}

function Attendance() {
  const { t, i18n } = useTranslation()
  const qc = useQueryClient()
  const verified = useSession().data?.account?.email_verified ?? false
  const q = useQuery({ queryKey: ['attendance'], queryFn: () => api<View>('/me/attendance') })
  const balances = useQuery({ queryKey: ['wallet'], queryFn: () => api<Schemas['WalletView']>('/me/wallet') }).data?.balances ?? []
  const num = new Intl.NumberFormat(i18n.language)
  const label = useRewardLabel()
  const [busy, setBusy] = useState(false)
  const [paid, setPaid] = useState<Claim | null>(null)
  const [error, setError] = useState<unknown>(null)
  const now = useMinuteTick()
  const next = q.data ? new Date(q.data.next_day_at).getTime() : null

  // A new day: show the new state without a reload.
  useEffect(() => {
    if (next !== null && now >= next) {
      setPaid(null)
      void qc.invalidateQueries({ queryKey: ['attendance'] })
    }
  }, [now, next, qc])

  async function claim() {
    setBusy(true)
    setError(null)
    try {
      const r = await post<Claim>('/me/attendance/claim')
      setPaid(r)
      await Promise.all([
        qc.invalidateQueries({ queryKey: ['attendance'] }),
        qc.invalidateQueries({ queryKey: ['inbox'] }),
        qc.invalidateQueries({ queryKey: ['wallet'] }),
      ])
    } catch (e) {
      setError(e)
    } finally {
      setBusy(false)
    }
  }

  const v = q.data
  return (
    <Page title={t('attendance.title')}>
      <p className="-mt-3 max-w-2xl text-sm text-muted-foreground">{t('attendance.lead')}</p>
      {q.isPending && <Loading rows={3} />}
      {q.isError && <FormError error={q.error} />}
      {v && (
        <>
          <Card>
            <CardContent className="flex flex-wrap items-center gap-x-6 gap-y-4">
              <div className="flex items-center gap-3">
                <Flame className={cn('size-8 shrink-0', v.streak > 0 ? 'text-primary' : 'text-muted-foreground')} aria-hidden />
                <div className="grid">
                  <span className="text-lg font-semibold tabular-nums">{t('attendance.streak', { count: v.streak })}</span>
                  <span className="text-sm text-muted-foreground">
                    {v.claimed_today
                      ? t('attendance.nextIn', { time: until(next ?? now, now, t) })
                      : t('attendance.readyToday')}
                  </span>
                </div>
              </div>
              {balances.length > 0 && (
                <dl className="ml-auto flex gap-5 text-sm" aria-label={t('attendance.balance')}>
                  {balances.map((b) => (
                    <div key={b.currency} className="grid">
                      <dt className="text-muted-foreground">{t(`currency.${b.currency}`)}</dt>
                      <dd className="font-semibold tabular-nums">{num.format(b.balance)}</dd>
                    </div>
                  ))}
                </dl>
              )}
              {!v.claimed_today && (
                <Button className={balances.length > 0 ? undefined : 'ml-auto'} size="lg" disabled={busy || !verified} onClick={claim}>
                  <Gift /> {t('attendance.claim')}
                </Button>
              )}
            </CardContent>
          </Card>
          {!verified && !v.claimed_today && <Notice>{t('attendance.verifyFirst')}</Notice>}
          {paid && (
            <Notice>
              {t('attendance.paid', { day: paid.day, reward: label(paid.reward) })}{' '}
              {paid.reward.kind === 'item' && (
                <Link to="/me/inbox" className="underline underline-offset-4">{t('attendance.toInbox')}</Link>
              )}
            </Notice>
          )}
          <FormError error={error} />
          <ol className="grid grid-cols-[repeat(auto-fill,minmax(6.75rem,1fr))] gap-3" aria-label={t('attendance.calendar')}>
            {v.calendar.map((d, i) => (
              <Day key={i} index={i} day={d} label={label(d.reward)} />
            ))}
          </ol>
          <p className="text-xs text-muted-foreground">
            {v.reset_on_miss ? t('attendance.ruleReset') : t('attendance.ruleKeep')} {t('attendance.zone', { zone: v.timezone })}
          </p>
        </>
      )}
    </Page>
  )
}

function Day({ index, day, label }: { index: number; day: Schemas['DayView']; label: string }) {
  const { t } = useTranslation()
  const claimed = day.state === 'claimed'
  const today = day.state === 'today'
  return (
    <li
      aria-current={today ? 'date' : undefined}
      className={cn(
        'relative grid justify-items-center gap-2 rounded-xl bg-card px-3 pt-3 pb-4 text-center ring-1 ring-border transition-[box-shadow,opacity] duration-200 ease-out',
        today && 'ring-2 ring-primary',
        claimed && 'opacity-60',
      )}
    >
      <span className={cn('text-xs font-medium', today ? 'text-primary' : 'text-muted-foreground')}>
        {today ? t('attendance.today') : t('attendance.day', { n: index + 1 })}
      </span>
      <span className="relative grid size-12 place-items-center">
        {day.reward.kind === 'item' && day.reward.nameid ? (
          <ItemIcon id={day.reward.nameid} scale={2} />
        ) : (
          <Coins className="size-8 text-primary" aria-hidden />
        )}
        {claimed && (
          <span className="absolute -right-1 -bottom-1 grid size-5 place-items-center rounded-full bg-primary text-primary-foreground shadow-sm motion-safe:animate-[stamp-in_220ms_ease-out]">
            <Check className="size-3.5" strokeWidth={3} aria-hidden />
          </span>
        )}
      </span>
      <span className="line-clamp-2 text-sm leading-snug">{label}</span>
      {claimed && <span className="sr-only">{t('attendance.claimed')}</span>}
    </li>
  )
}

function until(at: number, now: number, t: TFunction) {
  const min = Math.max(1, Math.ceil((at - now) / 60_000))
  const h = Math.floor(min / 60)
  const m = min % 60
  return h > 0 ? t('attendance.hm', { h, m }) : t('attendance.m', { m })
}
