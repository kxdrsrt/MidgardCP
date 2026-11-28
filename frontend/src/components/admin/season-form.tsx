import { Plus, Save, Trash2 } from 'lucide-react'
import { useId, useState } from 'react'
import { useTranslation } from 'react-i18next'
import { FormError } from '@/components/form'
import { RewardFields } from '@/components/admin/reward-fields'
import { selectClass } from '@/components/database/toolbar'
import { Button } from '@/components/ui/button'
import { Input } from '@/components/ui/input'
import { Label } from '@/components/ui/label'
import { fromLocalInput, toLocalInput } from '@/lib/seasons'
import { type Schemas, useRealms } from '@/lib/session'
import { cn } from '@/lib/utils'

type Body = Schemas['SeasonBody']
type Range = Schemas['RewardRangeBody']

export const METRICS = ['base', 'mvp', 'pvp'] as const

/** A new season starts in an hour and runs 30 days; the top three get something. */
export function newSeason(realm: string): Body {
  const start = new Date(Date.now() + 3600_000)
  start.setMinutes(0, 0, 0)
  const end = new Date(start.getTime() + 30 * 86400_000)
  const points = (amount: number) => ({ kind: 'points', nameid: null, amount, currency: 'event_points' })
  return {
    realm,
    name: '',
    metric: 'base',
    starts_at: start.toISOString(),
    ends_at: end.toISOString(),
    rewards: [
      { from: 1, to: 1, reward: points(500) },
      { from: 2, to: 3, reward: points(200) },
      { from: 4, to: 10, reward: points(50) },
    ],
  }
}

/** The season form; `onSave` sends it (create or update) and shows the server's error codes. */
export function SeasonForm({ initial, submitLabel, onSave, onCancel }: {
  initial: Body
  submitLabel: string
  onSave: (b: Body) => Promise<void>
  onCancel?: () => void
}) {
  const { t } = useTranslation()
  const id = useId()
  const realms = useRealms().data ?? []
  const [b, setB] = useState<Body>(initial)
  const [busy, setBusy] = useState(false)
  const [error, setError] = useState<unknown>(null)
  const ranges = b.rewards ?? []
  const setRange = (i: number, r: Range) => setB({ ...b, rewards: ranges.map((x, j) => (j === i ? r : x)) })
  const num = (v: string) => Math.max(1, Math.min(1000, Number(v) || 1))

  async function submit(e: React.FormEvent) {
    e.preventDefault()
    setBusy(true)
    setError(null)
    try {
      await onSave(b)
    } catch (err) {
      setError(err)
    } finally {
      setBusy(false)
    }
  }

  return (
    <form onSubmit={submit} className="grid gap-5">
      <div className="grid gap-4 sm:grid-cols-2">
        <div className="grid gap-1.5">
          <Label htmlFor={`${id}-name`}>{t('seasons.name')}</Label>
          <Input id={`${id}-name`} required maxLength={60} value={b.name} onChange={(e) => setB({ ...b, name: e.target.value })} placeholder={t('seasons.namePlaceholder')} />
        </div>
        <div className="grid gap-1.5">
          <Label htmlFor={`${id}-realm`}>{t('seasons.realm')}</Label>
          <select id={`${id}-realm`} className={selectClass} value={b.realm} onChange={(e) => setB({ ...b, realm: e.target.value })}>
            {realms.map((r) => <option key={r.id} value={r.id}>{r.name}</option>)}
          </select>
        </div>
        <div className="grid gap-1.5 sm:col-span-2">
          <Label htmlFor={`${id}-metric`}>{t('seasons.metricLabel')}</Label>
          <select id={`${id}-metric`} className={selectClass} value={b.metric} onChange={(e) => setB({ ...b, metric: e.target.value })} aria-describedby={`${id}-metric-hint`}>
            {METRICS.map((m) => <option key={m} value={m}>{t(`seasons.metric.${m}`)}</option>)}
          </select>
          <p id={`${id}-metric-hint`} className="text-xs text-muted-foreground">{t(`seasons.how.${b.metric}`)}</p>
        </div>
        <div className="grid gap-1.5">
          <Label htmlFor={`${id}-start`}>{t('seasons.starts')}</Label>
          <Input id={`${id}-start`} type="datetime-local" required value={toLocalInput(b.starts_at)}
            onChange={(e) => { const v = fromLocalInput(e.target.value); if (v) setB({ ...b, starts_at: v }) }} />
        </div>
        <div className="grid gap-1.5">
          <Label htmlFor={`${id}-end`}>{t('seasons.ends')}</Label>
          <Input id={`${id}-end`} type="datetime-local" required value={toLocalInput(b.ends_at)}
            onChange={(e) => { const v = fromLocalInput(e.target.value); if (v) setB({ ...b, ends_at: v }) }} />
        </div>
      </div>

      <fieldset className="grid gap-2">
        <legend className="mb-2 text-sm font-medium">{t('seasons.rewards')}</legend>
        <p className="text-xs text-muted-foreground">{t('seasons.rewardsHint')}</p>
        {ranges.map((r, i) => (
          <div key={i} className="flex flex-wrap items-center gap-3">
            <span className="flex items-center gap-1.5 text-sm">
              <Input aria-label={t('seasons.fromRank')} type="number" min={1} max={1000} className="w-20" value={r.from}
                onChange={(e) => setRange(i, { ...r, from: num(e.target.value) })} />
              <span className="text-muted-foreground">–</span>
              <Input aria-label={t('seasons.toRank')} type="number" min={1} max={1000} className="w-20" value={r.to}
                onChange={(e) => setRange(i, { ...r, to: num(e.target.value) })} />
            </span>
            <RewardFields value={r.reward} onChange={(reward) => setRange(i, { ...r, reward })} />
            <Button type="button" variant="ghost" size="icon" aria-label={t('seasons.removeRange')}
              onClick={() => setB({ ...b, rewards: ranges.filter((_, j) => j !== i) })}>
              <Trash2 />
            </Button>
          </div>
        ))}
        {ranges.length < 20 && (
          <Button type="button" variant="outline" size="sm" className="justify-self-start"
            onClick={() => {
              const next = ranges.reduce((m, r) => Math.max(m, r.to), 0) + 1
              setB({ ...b, rewards: [...ranges, { from: next, to: next, reward: { kind: 'points', nameid: null, amount: 10, currency: 'event_points' } }] })
            }}>
            <Plus /> {t('seasons.addRange')}
          </Button>
        )}
      </fieldset>

      <FormError error={error} />
      <div className={cn('flex flex-wrap gap-2')}>
        <Button type="submit" disabled={busy}><Save /> {submitLabel}</Button>
        {onCancel && <Button type="button" variant="ghost" onClick={onCancel}>{t('common.cancel')}</Button>}
      </div>
    </form>
  )
}
