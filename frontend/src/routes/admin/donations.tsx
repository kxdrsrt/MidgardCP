import { useQuery, useQueryClient } from '@tanstack/react-query'
import { Link, createFileRoute } from '@tanstack/react-router'
import { Check, Copy, Plus, RefreshCw, Save, Trash2, X } from 'lucide-react'
import { useEffect, useId, useState } from 'react'
import { useTranslation } from 'react-i18next'
import { PaymentList, type Payment } from '@/components/donations/payment-list'
import { FormError, Notice } from '@/components/form'
import { Loading } from '@/components/loading'
import { Button } from '@/components/ui/button'
import { Card, CardContent, CardHeader, CardTitle } from '@/components/ui/card'
import { Input } from '@/components/ui/input'
import { Label } from '@/components/ui/label'
import { Segmented } from '@/components/ui/segmented'
import { selectClass } from '@/components/database/toolbar'
import { api, post } from '@/lib/api'
import { ICONS, roleColor } from '@/lib/donate'
import { currencyDigits } from '@/lib/money'
import type { Schemas } from '@/lib/session'
import { useSite } from '@/lib/site'

export const Route = createFileRoute('/admin/donations')({ component: AdminDonations })

type View = Schemas['AdminDonationsView']
type Settings = Schemas['DonationSettings']
type Discord = Schemas['DonorDiscordView']
type Tier = Schemas['DonorTier']

const EVENTS: Record<string, string[]> = {
  stripe: [
    'checkout.session.completed',
    'checkout.session.async_payment_succeeded',
    'checkout.session.async_payment_failed',
    'checkout.session.expired',
    'charge.refunded',
    'charge.dispute.created',
    'charge.dispute.updated',
    'charge.dispute.closed',
  ],
  paypal: [
    'CHECKOUT.ORDER.APPROVED',
    'PAYMENT.CAPTURE.COMPLETED',
    'PAYMENT.CAPTURE.DENIED',
    'PAYMENT.CAPTURE.REFUNDED',
    'PAYMENT.CAPTURE.REVERSED',
    'CUSTOMER.DISPUTE.CREATED',
    'CUSTOMER.DISPUTE.UPDATED',
    'CUSTOMER.DISPUTE.RESOLVED',
  ],
  btcpay: ['InvoiceProcessing', 'InvoiceSettled', 'InvoiceExpired', 'InvoiceInvalid'],
  // NOWPayments gets its callback address with every invoice: nothing to choose.
  nowpayments: [],
}
const NAMES: Record<string, string> = { stripe: 'Stripe', paypal: 'PayPal', btcpay: 'BTCPay Server', nowpayments: 'NOWPayments' }

function AdminDonations() {
  const { t } = useTranslation()
  const on = useSite().data?.features?.donations
  const q = useQuery({ queryKey: ['admin-donations'], queryFn: () => api<View>('/admin/donations') })
  const discord = useQuery({ queryKey: ['admin-donations-discord'], queryFn: () => api<Discord>('/admin/donations/discord') })
  const [flagged, setFlagged] = useState(false)
  const payments = useQuery({
    queryKey: ['admin-donation-payments', flagged],
    queryFn: () => api<Payment[]>(`/admin/donations/payments?flagged=${flagged}`),
  })

  return (
    <div className="grid gap-6">
      <div className="grid gap-1">
        <h1 className="text-2xl font-semibold tracking-tight">{t('donate.title')}</h1>
        <p className="text-sm text-muted-foreground">{t('donate.adminLead')}</p>
      </div>
      {on === false && (
        <p className="rounded-lg bg-muted px-4 py-3 text-sm">
          {t('donate.moduleOff')}{' '}
          <Link to="/admin/modules" className="underline underline-offset-4">{t('modules.title')}</Link>
        </p>
      )}
      <FormError error={q.error} />
      {q.isPending && <Loading rows={3} />}
      {q.data?.providers.map((p) => <ProviderCard key={p.id} provider={p} />)}
      {discord.data && <DiscordCard view={discord.data} />}
      {q.data && <SettingsForm initial={q.data.settings} discord={discord.data} />}
      <Card>
        <CardHeader className="flex flex-row flex-wrap items-center justify-between gap-3">
          <CardTitle className="text-base">{t('donate.payments')}</CardTitle>
          <Segmented
            label={t('donate.payments')}
            value={flagged ? 'flagged' : 'all'}
            options={[{ value: 'all', label: t('donate.all') }, { value: 'flagged', label: t('donate.flagged') }] as const}
            onChange={(v) => setFlagged(v === 'flagged')}
          />
        </CardHeader>
        <CardContent>
          <FormError error={payments.error} />
          {payments.data?.length === 0 && <p className="text-sm text-muted-foreground">{t('donate.noPayments')}</p>}
          {payments.data && (
            <PaymentList payments={payments.data} extra={(p) => p.account_id && (
              <Link to="/admin/accounts/$id" params={{ id: p.account_id }} className="w-28 truncate text-sm hover:underline">{p.display_name}</Link>
            )} />
          )}
        </CardContent>
      </Card>
    </div>
  )
}

function ProviderCard({ provider: p }: { provider: Schemas['ProviderStatus'] }) {
  const { t } = useTranslation()
  const [copied, setCopied] = useState(false)
  return (
    <Card>
      <CardHeader><CardTitle className="flex items-center gap-2 text-base">
        {NAMES[p.id] ?? p.id}
        {p.configured
          ? <span className="flex items-center gap-1 text-sm font-normal text-accent-ink"><Check className="size-4" aria-hidden="true" /> {t('donate.configured')}</span>
          : <span className="flex items-center gap-1 text-sm font-normal text-muted-foreground"><X className="size-4" aria-hidden="true" /> {t('donate.notConfigured')}</span>}
      </CardTitle></CardHeader>
      <CardContent className="grid gap-3 text-sm">
        {!p.configured && <p className="text-muted-foreground">{t(`donate.howConfigure.${p.id}`)}</p>}
        <div className="grid gap-1.5">
          <span className="text-muted-foreground">{t(`donate.webhookUrl.${p.id}`)}</span>
          <div className="flex items-center gap-2">
            <code className="min-w-0 flex-1 truncate rounded bg-muted px-2 py-1.5">{p.webhook_url}</code>
            <Button variant="outline" size="sm" onClick={() => void navigator.clipboard.writeText(p.webhook_url).then(() => setCopied(true))}>
              {copied ? <Check /> : <Copy />} {copied ? t('donate.copied') : t('donate.copy')}
            </Button>
          </div>
        </div>
        {(EVENTS[p.id] ?? []).length > 0 && (
          <details>
            <summary className="cursor-pointer text-muted-foreground">{t('donate.events')}</summary>
            <ul className="mt-2 grid gap-0.5 font-mono text-xs">{EVENTS[p.id].map((e) => <li key={e}>{e}</li>)}</ul>
          </details>
        )}
      </CardContent>
    </Card>
  )
}

function DiscordCard({ view: v }: { view: Discord }) {
  const { t } = useTranslation()
  const [busy, setBusy] = useState(false)
  const [error, setError] = useState<unknown>(null)
  const [report, setReport] = useState<Schemas['DonorSyncReport'] | null>(null)
  async function sync() {
    setBusy(true)
    setError(null)
    try {
      setReport(await post<Schemas['DonorSyncReport']>('/admin/donations/discord/sync'))
    } catch (e) {
      setError(e)
    } finally {
      setBusy(false)
    }
  }
  const ok = v.configured && !v.error && v.can_manage_roles
  return (
    <Card>
      <CardHeader><CardTitle className="flex items-center gap-2 text-base">
        {t('donate.discordTitle')}
        {ok
          ? <span className="flex items-center gap-1 text-sm font-normal text-accent-ink"><Check className="size-4" aria-hidden="true" /> {t('donate.configured')}</span>
          : <span className="flex items-center gap-1 text-sm font-normal text-muted-foreground"><X className="size-4" aria-hidden="true" /> {t('donate.notConfigured')}</span>}
      </CardTitle></CardHeader>
      <CardContent className="grid gap-3 text-sm">
        <p className="text-muted-foreground">{t('donate.discordLead')}</p>
        {!v.configured && <p>{t('donate.discordOff')}</p>}
        {v.configured && v.error && <p role="alert">{t(`donate.discordError.${v.error.replace('discord_', '')}`, { defaultValue: v.error })}</p>}
        {v.bot && (
          <p>
            {t('donate.discordBot', { name: v.bot })}
            {' · '}{t('donate.discordGiven', { count: v.given })}
          </p>
        )}
        {v.configured && !v.error && !v.can_manage_roles && <p role="alert">{t('donate.discordNoManage')}</p>}
        <FormError error={error} />
        {report && (
          <Notice>
            {t('donate.syncReport', { given: report.given, taken: report.taken, missing: report.not_in_server })}
            {report.error && <> {t(`donate.discordError.${report.error.replace('discord_', '')}`, { defaultValue: report.error })}</>}
          </Notice>
        )}
        {v.configured && (
          <Button variant="outline" size="sm" className="justify-self-start" disabled={busy} onClick={() => void sync()}>
            <RefreshCw className={busy ? 'animate-spin motion-reduce:animate-none' : undefined} /> {t('donate.syncNow')}
          </Button>
        )}
      </CardContent>
    </Card>
  )
}

/** Discord tiers: a role of the server (picked from those the bot may give) from a donated total on. */
function DonorTiers({ tiers, roles, currency, onChange }: {
  tiers: Tier[]
  roles: Schemas['GuildRole'][]
  currency: string
  onChange: (tiers: Tier[]) => void
}) {
  const { t } = useTranslation()
  const digits = currencyDigits(currency)
  const set = (i: number, tier: Tier) => onChange(tiers.map((x, j) => (j === i ? tier : x)))
  const free = roles.filter((r) => r.assignable && !tiers.some((x) => x.role_id === r.id))
  return (
    <fieldset className="grid gap-2">
      <legend className="mb-1 text-sm font-medium">{t('donate.discordTitle')}</legend>
      {tiers.map((tier, i) => (
        <div key={i} className="flex flex-wrap items-center gap-3">
          <span aria-hidden="true" className="size-3 shrink-0 rounded-full bg-muted-foreground/40" style={{ backgroundColor: roleColor(tier.color ?? 0) }} />
          <select aria-label={t('donate.tierRole')} className={selectClass} value={tier.role_id}
            onChange={(e) => {
              const r = roles.find((x) => x.id === e.target.value)
              if (r) set(i, { ...tier, role_id: r.id, name: r.name, color: r.color })
            }}>
            {!roles.some((r) => r.id === tier.role_id) && <option value={tier.role_id}>{tier.name}</option>}
            {roles.map((r) => (
              <option key={r.id} value={r.id} disabled={!r.assignable || (r.id !== tier.role_id && tiers.some((x) => x.role_id === r.id))}>
                {r.name}{r.assignable ? '' : ` ${t('donate.tierNotAssignable')}`}
              </option>
            ))}
          </select>
          <span className="text-sm text-muted-foreground">{t('donate.tierFrom')}</span>
          <PriceInput label={t('donate.tierMin', { currency: currency.toUpperCase() })} minor={tier.min_total} digits={digits}
            onChange={(min_total) => set(i, { ...tier, min_total })} />
          <span className="text-sm text-muted-foreground">{currency.toUpperCase()}</span>
          <Button type="button" variant="ghost" size="icon" aria-label={t('donate.removeTier')}
            onClick={() => onChange(tiers.filter((_, j) => j !== i))}><Trash2 /></Button>
        </div>
      ))}
      {tiers.length < 5 && free.length > 0 && (
        <Button type="button" variant="outline" size="sm" className="justify-self-start"
          onClick={() => {
            const r = free[free.length - 1]
            const top = Math.max(0, ...tiers.map((x) => x.min_total))
            onChange([...tiers, { role_id: r.id, name: r.name, color: r.color, min_total: top > 0 ? top * 2 : 10 ** digits * 10 }])
          }}>
          <Plus /> {t('donate.addTier')}
        </Button>
      )}
    </fieldset>
  )
}

function SettingsForm({ initial, discord }: { initial: Settings; discord: Discord | undefined }) {
  const { t } = useTranslation()
  const id = useId()
  const qc = useQueryClient()
  const [s, setS] = useState<Settings>(initial)
  const [busy, setBusy] = useState(false)
  const [error, setError] = useState<unknown>(null)
  const [saved, setSaved] = useState(false)
  useEffect(() => setS(initial), [initial])
  const digits = currencyDigits(s.currency)
  const setPkg = (i: number, p: Settings['packages'][number]) => setS({ ...s, packages: s.packages.map((x, j) => (j === i ? p : x)) })

  async function save(e: React.FormEvent) {
    e.preventDefault()
    setBusy(true)
    setError(null)
    setSaved(false)
    try {
      qc.setQueryData(['admin-donations'], await api<View>('/admin/donations', { method: 'PUT', body: s }))
      await qc.invalidateQueries({ queryKey: ['donations'] })
      setSaved(true)
    } catch (err) {
      setError(err)
    } finally {
      setBusy(false)
    }
  }

  return (
    <Card>
      <CardHeader><CardTitle className="text-base">{t('donate.packages')}</CardTitle></CardHeader>
      <CardContent>
        <form onSubmit={save} className="grid gap-5">
          <div className="grid max-w-40 gap-1.5">
            <Label htmlFor={`${id}-cur`}>{t('donate.currency')}</Label>
            <Input id={`${id}-cur`} maxLength={3} value={s.currency} onChange={(e) => setS({ ...s, currency: e.target.value.toLowerCase() })} />
          </div>
          <fieldset className="grid gap-2">
            <legend className="sr-only">{t('donate.packages')}</legend>
            {s.packages.map((p, i) => (
              <div key={i} className="flex flex-wrap items-center gap-3">
                <Input aria-label={t('donate.packageId')} className="w-32" maxLength={20} value={p.id}
                  onChange={(e) => setPkg(i, { ...p, id: e.target.value.toLowerCase() })} />
                <PriceInput label={t('donate.price', { currency: s.currency.toUpperCase() })} minor={p.amount} digits={digits}
                  onChange={(amount) => setPkg(i, { ...p, amount })} />
                <span className="text-sm text-muted-foreground">{s.currency.toUpperCase()} →</span>
                <Input aria-label={t('currency.credits')} type="number" min={1} className="w-28" value={p.credits}
                  onChange={(e) => setPkg(i, { ...p, credits: Math.max(1, Number(e.target.value) || 1) })} />
                <span className="text-sm text-muted-foreground">{t('currency.credits')}</span>
                <img src={`/donate/${p.icon ?? 'coins'}.webp`} alt="" width={32} height={32} className={p.icon ? 'size-8' : 'size-8 opacity-40'} />
                <select aria-label={t('donate.icon')} className={selectClass} value={p.icon ?? ''}
                  onChange={(e) => setPkg(i, { ...p, icon: e.target.value || null })}>
                  <option value="">{t('donate.iconAuto')}</option>
                  {ICONS.map((ic) => <option key={ic} value={ic}>{t(`donate.icons.${ic}`)}</option>)}
                </select>
                <label className="flex items-center gap-1.5 text-sm">
                  <input type="checkbox" checked={!!p.highlight} onChange={(e) => setPkg(i, { ...p, highlight: e.target.checked })} />
                  {t('donate.highlight')}
                </label>
                {s.packages.length > 1 && (
                  <Button type="button" variant="ghost" size="icon" aria-label={t('donate.removePackage')}
                    onClick={() => setS({ ...s, packages: s.packages.filter((_, j) => j !== i) })}><Trash2 /></Button>
                )}
              </div>
            ))}
            {s.packages.length < 10 && (
              <Button type="button" variant="outline" size="sm" className="justify-self-start"
                onClick={() => setS({ ...s, packages: [...s.packages, { id: `p${s.packages.length + 1}`, amount: 1000, credits: 1000, icon: null, highlight: false }] })}>
                <Plus /> {t('donate.addPackage')}
              </Button>
            )}
          </fieldset>
          <div className="grid gap-1.5">
            <Label htmlFor={`${id}-notice`}>{t('donate.notice')}</Label>
            <textarea id={`${id}-notice`} maxLength={2000} rows={3} value={s.notice ?? ''} placeholder={t('donate.noticePlaceholder')}
              className="rounded-md border border-input bg-transparent px-3 py-2 text-sm shadow-xs outline-none focus-visible:border-ring focus-visible:ring-[3px] focus-visible:ring-ring/50"
              onChange={(e) => setS({ ...s, notice: e.target.value })} />
          </div>
          {discord?.configured && !discord.error && (
            <DonorTiers tiers={s.donor_roles ?? []} roles={discord.roles} currency={s.currency}
              onChange={(donor_roles) => setS({ ...s, donor_roles })} />
          )}
          <FormError error={error} />
          {saved && <Notice>{t('donate.saved')}</Notice>}
          <Button type="submit" disabled={busy} className="justify-self-start"><Save /> {t('common.save')}</Button>
        </form>
      </CardContent>
    </Card>
  )
}

/** A price typed in major units (`12,50`) and kept in minor units (1250); the text follows outside changes. */
function PriceInput({ label, minor, digits, onChange }: { label: string; minor: number; digits: number; onChange: (minor: number) => void }) {
  const show = (m: number) => (m / 10 ** digits).toFixed(digits)
  const [text, setText] = useState(show(minor))
  useEffect(() => {
    setText((cur) => (Math.round(Number(cur.replace(',', '.')) * 10 ** digits) === minor ? cur : show(minor)))
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [minor, digits])
  return (
    <Input aria-label={label} inputMode="decimal" className="w-28" value={text}
      onChange={(e) => {
        setText(e.target.value)
        const n = Math.round(Number(e.target.value.replace(',', '.')) * 10 ** digits)
        if (Number.isFinite(n)) onChange(n)
      }} />
  )
}
