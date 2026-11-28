import { useQuery, useQueryClient } from '@tanstack/react-query'
import { Link, createFileRoute } from '@tanstack/react-router'
import { Plus, Save, Trash2 } from 'lucide-react'
import { useEffect, useId, useState } from 'react'
import { useTranslation } from 'react-i18next'
import { FormError, Notice } from '@/components/form'
import { DiscordSettings } from '@/components/admin/discord-settings'
import { LauncherSettings } from '@/components/admin/launcher-settings'
import { WidgetSettings } from '@/components/admin/widget-settings'
import { RewardFields } from '@/components/admin/reward-fields'
import { VoteSettings } from '@/components/admin/vote-settings'
import { Loading } from '@/components/loading'
import { Button } from '@/components/ui/button'
import { Card, CardContent, CardHeader, CardTitle } from '@/components/ui/card'
import { Input } from '@/components/ui/input'
import { Label } from '@/components/ui/label'
import { Switch } from '@/components/ui/switch'
import { api } from '@/lib/api'
import type { Schemas } from '@/lib/session'

export const Route = createFileRoute('/admin/modules')({ component: Modules })

type Features = Schemas['FeatureSettings']
type Settings = Schemas['AttendanceSettings']
type RewardBody = Schemas['RewardBody']

type Module = keyof Features['current']

function Modules() {
  const { t } = useTranslation()
  const qc = useQueryClient()
  const q = useQuery({ queryKey: ['features'], queryFn: () => api<Features>('/admin/features') })
  const [error, setError] = useState<unknown>(null)

  // Switches take effect at once (HIG); the menu follows via /site.
  async function toggle(module: Module, on: boolean) {
    if (!q.data) return
    setError(null)
    try {
      const r = await api<Features>('/admin/features', { method: 'PUT', body: { ...q.data.current, [module]: on } })
      qc.setQueryData(['features'], r)
      await qc.invalidateQueries({ queryKey: ['site'] })
    } catch (e) {
      setError(e)
    }
  }

  return (
    <div className="grid gap-6">
      <div className="grid gap-1">
        <h1 className="text-2xl font-semibold tracking-tight">{t('modules.title')}</h1>
        <p className="text-sm text-muted-foreground">{t('modules.lead')}</p>
      </div>
      <FormError error={q.error ?? error} />
      <ModuleCard module="attendance" title={t('attendance.title')} text={t('modules.attendance')} features={q.data} onToggle={toggle}>
        <CalendarEditor />
      </ModuleCard>
      <ModuleCard module="tickets" title={t('tickets.title')} text={t('modules.tickets')} features={q.data} onToggle={toggle}>
        <p className="text-sm text-muted-foreground">{t('modules.ticketsHow')}</p>
      </ModuleCard>
      <ModuleCard module="discord" title="Discord" text={t('modules.discord')} features={q.data} onToggle={toggle}>
        <DiscordSettings />
      </ModuleCard>
      <ModuleCard module="vote" title={t('vote.title')} text={t('modules.vote')} features={q.data} onToggle={toggle}>
        <VoteSettings />
      </ModuleCard>
      <ModuleCard module="seasons" title={t('seasons.title')} text={t('modules.seasons')} features={q.data} onToggle={toggle}>
        <p className="text-sm text-muted-foreground">
          {t('modules.seasonsHow')}{' '}
          <Link to="/admin/seasons" className="text-foreground underline underline-offset-4">{t('seasons.title')}</Link>
        </p>
      </ModuleCard>
      <ModuleCard module="shop" title={t('shop.title')} text={t('modules.shop')} features={q.data} onToggle={toggle}>
        <p className="text-sm text-muted-foreground">
          {t('modules.shopHow')}{' '}
          <Link to="/admin/shop" className="text-foreground underline underline-offset-4">{t('shop.title')}</Link>
        </p>
      </ModuleCard>
      <ModuleCard module="donations" title={t('donate.title')} text={t('modules.donations')} features={q.data} onToggle={toggle}>
        <p className="text-sm text-muted-foreground">
          {t('modules.donationsHow')}{' '}
          <Link to="/admin/donations" className="text-foreground underline underline-offset-4">{t('donate.title')}</Link>
        </p>
      </ModuleCard>
      <ModuleCard module="launcher" title={t('modules.launcherTitle')} text={t('modules.launcher')} features={q.data} onToggle={toggle}>
        <LauncherSettings on={!!q.data?.current.launcher} />
      </ModuleCard>
      <ModuleCard module="widgets" title={t('modules.widgetsTitle')} text={t('modules.widgets')} features={q.data} onToggle={toggle}>
        <WidgetSettings on={!!q.data?.current.widgets} />
      </ModuleCard>
      <ModuleCard module="odinguard" title="OdinGuard" text={t('modules.odinguard')} features={q.data} onToggle={toggle}>
        <p className="text-sm text-muted-foreground">
          {t('modules.odinguardHow')}{' '}
          <Link to="/admin/anticheat" className="text-foreground underline underline-offset-4">{t('anticheat.title')}</Link>
        </p>
      </ModuleCard>
    </div>
  )
}

function ModuleCard({ module, title, text, features, onToggle, children }: {
  module: Module
  title: string
  text: string
  features: Features | undefined
  onToggle: (m: Module, on: boolean) => void
  children: React.ReactNode
}) {
  const { t } = useTranslation()
  const labelId = useId()
  const descId = useId()
  return (
    <Card>
      <CardHeader className="flex flex-row items-start justify-between gap-4">
        <div className="grid gap-1">
          <CardTitle id={labelId} className="text-base">{title}</CardTitle>
          <p id={descId} className="text-sm text-muted-foreground">
            {text}{' '}
            {features && t('modules.configDefault', { state: t(features.config[module] ? 'me.on' : 'me.off') })}
          </p>
        </div>
        {features && (
          <Switch checked={!!features.current[module]} onChange={(v) => onToggle(module, v)} labelledBy={labelId} describedBy={descId} />
        )}
      </CardHeader>
      <CardContent>{children}</CardContent>
    </Card>
  )
}

function CalendarEditor() {
  const { t } = useTranslation()
  const q = useQuery({
    queryKey: ['attendance-settings'],
    queryFn: () => api<Schemas['AttendanceSettingsView']>('/admin/attendance'),
  })
  const [draft, setDraft] = useState<Settings | null>(null)
  const [msg, setMsg] = useState<string | null>(null)
  const [error, setError] = useState<unknown>(null)
  const [busy, setBusy] = useState(false)
  useEffect(() => {
    if (q.data && !draft) setDraft(q.data.settings)
  }, [q.data, draft])

  if (q.isError) return <FormError error={q.error} />
  if (!draft || !q.data) return <Loading rows={4} />
  const days = draft.calendar
  const setDay = (i: number, d: RewardBody) => setDraft({ ...draft, calendar: days.map((x, j) => (j === i ? d : x)) })

  async function save() {
    if (!draft) return
    setBusy(true)
    setError(null)
    setMsg(null)
    try {
      const r = await api<Schemas['AttendanceSettingsView']>('/admin/attendance', { method: 'PUT', body: draft })
      setDraft(r.settings)
      setMsg(t('admin.saved'))
    } catch (e) {
      setError(e)
    } finally {
      setBusy(false)
    }
  }

  const realms = q.data.realms
  const deliverable = realms.some((r) => r.delivery !== 'none')
  return (
    <div className="grid gap-5">
      <p className="text-sm text-muted-foreground">
        {deliverable
          ? t('attendance.deliveryVia', {
              list: realms.map((r) => `${r.name}: ${t(`attendance.delivery.${r.delivery}`)}`).join(' · '),
            })
          : t('attendance.noDelivery')}
      </p>
      <ol className="grid gap-2">
        {days.map((d, i) => (
          <DayRow key={i} index={i} day={d} onChange={(x) => setDay(i, x)}
            onRemove={days.length > 1 ? () => setDraft({ ...draft, calendar: days.filter((_, j) => j !== i) }) : undefined} />
        ))}
      </ol>
      <Button variant="outline" className="justify-self-start" disabled={days.length >= 31}
        onClick={() => setDraft({ ...draft, calendar: [...days, { kind: 'item', nameid: 501, amount: 1, currency: null }] })}>
        <Plus /> {t('attendance.addDay')}
      </Button>
      <div className="flex flex-wrap items-end gap-6">
        <label className="flex items-center gap-3 text-sm">
          <Switch checked={draft.reset_on_miss} onChange={(v) => setDraft({ ...draft, reset_on_miss: v })} />
          {t('attendance.resetOnMiss')}
        </label>
        <div className="grid gap-1.5">
          <Label htmlFor="att-tz">{t('attendance.timezone')}</Label>
          <Input id="att-tz" className="w-56" autoComplete="off" spellCheck={false} value={draft.timezone ?? ''}
            placeholder={q.data.timezone_effective} onChange={(e) => setDraft({ ...draft, timezone: e.target.value || null })} />
        </div>
      </div>
      {msg && <Notice>{msg}</Notice>}
      <FormError error={error} />
      <Button className="justify-self-start" disabled={busy} onClick={save}>
        <Save /> {t('attendance.saveCalendar')}
      </Button>
    </div>
  )
}

function DayRow({ index, day, onChange, onRemove }: { index: number; day: RewardBody; onChange: (d: RewardBody) => void; onRemove?: () => void }) {
  const { t } = useTranslation()
  return (
    <li className="flex flex-wrap items-center gap-3 rounded-lg px-3 py-2 ring-1 ring-border">
      <span className="w-14 text-sm font-medium text-muted-foreground tabular-nums">{t('attendance.day', { n: index + 1 })}</span>
      <RewardFields value={day} onChange={onChange} />
      {onRemove && (
        <Button variant="ghost" size="icon" className="ml-auto" aria-label={t('attendance.removeDay', { n: index + 1 })} onClick={onRemove}>
          <Trash2 />
        </Button>
      )}
    </li>
  )
}
