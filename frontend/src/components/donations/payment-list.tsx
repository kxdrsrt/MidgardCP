import type { ReactNode } from 'react'
import { useTranslation } from 'react-i18next'
import { Badge } from '@/components/ui/badge'
import { useMoney } from '@/lib/money'
import { useFormat } from '@/lib/public'
import { useDateTime } from '@/lib/seasons'
import type { Schemas } from '@/lib/session'

export type Payment = Schemas['PaymentView']

/** Donations, newest first: when, amount, credits and what happened since (refund, chargeback, shortfall). */
export function PaymentList({ payments, extra }: { payments: Payment[]; extra?: (p: Payment) => ReactNode }) {
  const { t } = useTranslation()
  const money = useMoney()
  const f = useFormat()
  const when = useDateTime()
  return (
    <ul className="grid divide-y divide-border">
      {payments.map((p) => (
        <li key={p.id} className="flex flex-wrap items-center gap-x-4 gap-y-1 py-3">
          <div className="grid min-w-0 flex-1 gap-0.5">
            <span className="font-medium tabular-nums">{money(p.amount, p.currency)} · {t('donate.credits', { count: p.credits, n: f.num(p.credits) })}</span>
            <span className="text-xs text-muted-foreground">
              {when(p.created_at)}
              {p.refunded_amount > 0 && ` · ${t('donate.refundedAmount', { amount: money(p.refunded_amount, p.currency) })}`}
              {p.dispute && ` · ${t('donate.dispute', { status: p.dispute })}`}
              {p.reversed > 0 && ` · ${t('donate.reversed', { n: f.num(p.reversed) })}`}
              {p.shortfall > 0 && ` · ${t('donate.shortfall', { n: f.num(p.shortfall) })}`}
            </span>
          </div>
          {extra?.(p)}
          <Badge variant={p.state === 'paid' ? 'outline' : 'secondary'}>{t(`donate.state.${p.state}`)}</Badge>
        </li>
      ))}
    </ul>
  )
}
