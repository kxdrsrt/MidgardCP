import { useMutation, useQuery, useQueryClient } from '@tanstack/react-query'
import { Link, createFileRoute } from '@tanstack/react-router'
import { Bitcoin, Check, Coins, CreditCard } from 'lucide-react'
import { useEffect, useState } from 'react'
import { useTranslation } from 'react-i18next'
import { PaymentList, type Payment } from '@/components/donations/payment-list'
import { PayPalMark } from '@/components/donations/paypal-mark'
import { FormError, Notice, Page } from '@/components/form'
import { Loading } from '@/components/loading'
import { ProviderIcon } from '@/components/provider-buttons'
import { Button } from '@/components/ui/button'
import { Card, CardContent, CardHeader, CardTitle } from '@/components/ui/card'
import { api, post } from '@/lib/api'
import { packageBonus, packageIcon, roleColor, tierStanding } from '@/lib/donate'
import { useMoney } from '@/lib/money'
import { useFormat } from '@/lib/public'
import { type Schemas, useSession } from '@/lib/session'
import { cn } from '@/lib/utils'

const RETURNING = ['paypal', 'btcpay', 'nowpayments']

export const Route = createFileRoute('/donate')({
  // Stripe returns with `session_id`; PayPal, BTCPay and NOWPayments with `provider=…&token=…`.
  validateSearch: (s: Record<string, unknown>): { session_id?: string; token?: string; provider?: string; cancelled?: boolean } => ({
    session_id: typeof s.session_id === 'string' ? s.session_id : undefined,
    token: typeof s.token === 'string' ? s.token : undefined,
    provider: typeof s.provider === 'string' && RETURNING.includes(s.provider) ? s.provider : undefined,
    cancelled: s.cancelled === 1 || s.cancelled === '1' ? true : undefined,
  }),
  component: Donate,
})

function Donate() {
  const { t } = useTranslation()
  const money = useMoney()
  const f = useFormat()
  const qc = useQueryClient()
  const { session_id, token, provider, cancelled } = Route.useSearch()
  const returned = provider ? token : session_id
  const session = useSession().data
  const signedIn = !!session?.authenticated && !!session.account
  const q = useQuery({ queryKey: ['donations'], queryFn: () => api<Schemas['DonationsView']>('/donations') })
  const mine = useQuery({ queryKey: ['my-donations'], queryFn: () => api<Payment[]>('/me/donations'), enabled: signedIn })
  const wallet = useQuery({ queryKey: ['wallet'], queryFn: () => api<Schemas['WalletView']>('/me/wallet'), enabled: signedIn })
  const credits = wallet.data?.balances.find((b) => b.currency === 'credits')?.balance ?? 0
  const [busy, setBusy] = useState<string | null>(null)
  const [error, setError] = useState<unknown>(null)

  // Back from the payment page: book now if it is paid (the webhook may still be on its way).
  const back = useMutation({
    mutationFn: (id: string) => post<Payment>('/me/donations/return', { session_id: id, provider: provider ?? 'stripe' }),
    onSuccess: () => Promise.all([
      qc.invalidateQueries({ queryKey: ['my-donations'] }),
      qc.invalidateQueries({ queryKey: ['wallet'] }),
      qc.invalidateQueries({ queryKey: ['my-shop'] }),
    ]),
  })
  const { mutate } = back
  useEffect(() => {
    if (returned && signedIn) mutate(returned)
  }, [returned, signedIn, mutate])

  async function pay(pkg: string, via: string) {
    setBusy(`${pkg}:${via}`)
    setError(null)
    try {
      const r = await post<Schemas['CheckoutView']>('/me/donations/checkout', { package: pkg, provider: via })
      window.location.assign(r.url)
    } catch (e) {
      setError(e)
      setBusy(null)
    }
  }

  const providers = q.data?.providers ?? []
  const ready = providers.length > 0
  return (
    <Page title={t('donate.title')}>
      <div className="-mt-3 grid gap-2">
        <p className="text-sm text-muted-foreground">{t('donate.lead')}</p>
        {signedIn && wallet.data && (
          <p className="text-sm"><span className="text-muted-foreground">{t('currency.credits')}:</span> <span className="font-medium tabular-nums">{f.num(credits)}</span></p>
        )}
      </div>
      {cancelled && <Notice>{t('donate.cancelled')}</Notice>}
      {back.isPending && <Notice>{t('donate.checking')}</Notice>}
      {back.data && (
        <Notice>
          {back.data.state === 'paid'
            ? t('donate.thanks', { n: f.num(back.data.credits) })
            : back.data.state === 'created'
              ? t(provider === 'btcpay' || provider === 'nowpayments' ? 'donate.pendingCrypto' : 'donate.pending')
              : t('donate.notCompleted')}
          {back.data.state === 'paid' && (
            <>
              {' '}
              <Link to="/shop" className="font-medium underline underline-offset-4">{t('donate.toShop')}</Link>
            </>
          )}
        </Notice>
      )}
      <FormError error={back.error ?? q.error ?? error} />
      {q.isPending && <Loading rows={2} />}
      {q.data?.notice && <p className="rounded-lg bg-muted px-4 py-3 text-sm whitespace-pre-line">{q.data.notice}</p>}
      {q.data && !ready && <p className="text-sm text-muted-foreground">{t('donate.unavailable')}</p>}
      {q.data && (
        <ul className="grid gap-x-4 gap-y-6 pt-3 sm:grid-cols-2 lg:grid-cols-3">
          {q.data.packages.map((p) => {
            const bonus = packageBonus(q.data.packages, p)
            return (
            <li key={p.id} className={cn(
              'group relative flex flex-col items-center gap-2 rounded-xl bg-card px-4 pt-6 pb-4 text-center ring-1 ring-border',
              'transition-[transform,box-shadow] duration-200 ease-out hover:-translate-y-0.5 hover:shadow-lg motion-reduce:transition-none motion-reduce:hover:translate-y-0',
              p.highlight && 'ring-2 ring-primary',
            )}>
              {p.highlight && (
                <span className="absolute -top-3 rounded-full bg-primary px-3 py-0.5 text-xs font-semibold text-primary-foreground shadow-sm">{t('donate.popular')}</span>
              )}
              <div className="relative grid size-28 place-items-center">
                <div aria-hidden="true" className="absolute inset-3 rounded-full bg-primary/25 blur-2xl" />
                <img src={`/donate/${packageIcon(q.data.packages, p)}.webp`} alt="" width={96} height={96} draggable={false}
                  className="relative size-24 drop-shadow-md transition-transform duration-200 ease-out group-hover:scale-105 motion-reduce:transition-none" />
              </div>
              <span className="text-xl font-semibold tabular-nums">{t('donate.credits', { count: p.credits, n: f.num(p.credits) })}</span>
              <span className="flex min-h-6 items-center gap-2 text-sm text-muted-foreground">
                {money(p.amount, q.data.currency)}
                {bonus > 0 && <span className="rounded-full bg-primary/15 px-2 py-0.5 text-xs font-semibold text-accent-ink">{t('donate.bonus', { pct: bonus })}</span>}
              </span>
              <div className="mt-auto grid w-full gap-2 pt-2">
                {!signedIn ? (
                  <Button variant="outline" className="w-full" asChild><Link to="/login">{t('donate.signIn')}</Link></Button>
                ) : (
                  providers.map((via, i) => {
                    const amount = money(p.amount, q.data.currency)
                    const label = busy === `${p.id}:${via}`
                      ? t('donate.redirecting')
                      : via === 'paypal' || providers.length > 1 ? t(`donate.payWith.${via}`, { amount }) : t('donate.pay', { amount })
                    // PayPal's own button colours (gold, dark text) so players recognise it at a glance.
                    return via === 'paypal' ? (
                      <Button key={via} className="w-full bg-[#FFC439] font-semibold text-[#111] hover:bg-[#F2BA36]" disabled={busy !== null}
                        onClick={() => void pay(p.id, via)}>
                        <PayPalMark /> {label}
                      </Button>
                    ) : (
                      <Button key={via} className="w-full" variant={i === 0 ? 'default' : 'outline'} disabled={busy !== null}
                        onClick={() => void pay(p.id, via)}>
                        {via === 'btcpay' ? <Bitcoin /> : via === 'nowpayments' ? <Coins /> : <CreditCard />} {label}
                      </Button>
                    )
                  })
                )}
              </div>
            </li>
            )
          })}
        </ul>
      )}
      {ready && <p className="text-xs text-muted-foreground">{t('donate.via')}</p>}
      {q.data && q.data.donor_roles.length > 0 && (
        <DiscordTiers tiers={q.data.donor_roles} currency={q.data.currency} signedIn={signedIn} />
      )}
      {signedIn && mine.data && mine.data.length > 0 && (
        <Card>
          <CardHeader><CardTitle className="text-base">{t('donate.mine')}</CardTitle></CardHeader>
          <CardContent><PaymentList payments={mine.data} /></CardContent>
        </Card>
      )}
    </Page>
  )
}

/** The Discord ranks donors get, and how far the player is from the next one. */
function DiscordTiers({ tiers, currency, signedIn }: { tiers: Schemas['PublicTier'][]; currency: string; signedIn: boolean }) {
  const { t } = useTranslation()
  const money = useMoney()
  const standing = useQuery({
    queryKey: ['donation-standing'],
    queryFn: () => api<Schemas['DonorStandingView']>('/me/donations/standing'),
    enabled: signedIn,
  })
  const total = standing.data?.total ?? 0
  const { current, next } = tierStanding(tiers, total)
  const share = next ? Math.min(100, Math.round((total / next.min_total) * 100)) : 100
  return (
    <Card>
      <CardHeader>
        <CardTitle className="flex items-center gap-2 text-base">
          <ProviderIcon provider="discord" className="size-4 text-[#5865F2]" /> {t('donate.tiersTitle')}
        </CardTitle>
      </CardHeader>
      <CardContent className="grid gap-4 text-sm">
        <p className="text-muted-foreground">{t('donate.tiersLead')}</p>
        <ol className="flex flex-wrap gap-2" aria-label={t('donate.tiersTitle')}>
          {[...tiers].sort((a, b) => a.min_total - b.min_total).map((tier) => {
            const mine = current?.name === tier.name && current.min_total === tier.min_total
            return (
              <li key={`${tier.name}-${tier.min_total}`} aria-current={mine ? 'true' : undefined}
                className={cn('flex items-center gap-2 rounded-full px-3 py-1 ring-1 ring-border', mine && 'bg-primary/10 ring-2 ring-primary')}>
                <span aria-hidden="true" className="size-2.5 rounded-full bg-muted-foreground/50" style={{ backgroundColor: roleColor(tier.color) }} />
                <span className="font-medium">{tier.name}</span>
                <span className="text-muted-foreground tabular-nums">{t('donate.tierFromAmount', { amount: money(tier.min_total, currency) })}</span>
                {mine && <Check className="size-3.5 text-accent-ink" aria-label={t('donate.yourTier')} />}
              </li>
            )
          })}
        </ol>
        {signedIn && standing.data && (
          <div className="grid gap-2">
            <p>
              {t('donate.yourTotal', { amount: money(total, currency) })}
              {current && <>{' · '}{t('donate.yourTier')}: <span className="font-semibold" style={{ color: roleColor(current.color) }}>{current.name}</span></>}
            </p>
            {next && (
              <>
                <div className="h-2 overflow-hidden rounded-full bg-muted" role="progressbar" aria-valuemin={0} aria-valuemax={next.min_total}
                  aria-valuenow={total} aria-label={t('donate.toNext', { name: next.name })}>
                  <div className="h-full rounded-full bg-primary transition-[width] duration-500 ease-out motion-reduce:transition-none" style={{ width: `${share}%` }} />
                </div>
                <p className="text-muted-foreground">{t('donate.nextTier', { amount: money(next.min_total - total, currency), name: next.name })}</p>
              </>
            )}
            {!standing.data.discord_linked && (
              <p>
                {t('donate.linkDiscord')}{' '}
                <Link to="/me/security" className="font-medium underline underline-offset-4">{t('donate.linkDiscordAction')}</Link>
              </p>
            )}
          </div>
        )}
      </CardContent>
    </Card>
  )
}
