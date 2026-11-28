import { useTranslation } from 'react-i18next'
import { ItemIcon } from '@/components/item-icon'
import { Badge } from '@/components/ui/badge'
import { useFormat } from '@/lib/public'
import { useDateTime } from '@/lib/seasons'
import { type Order, orderState } from '@/lib/shop'
import type { ReactNode } from 'react'

/** Orders, newest first: when, what, price and where the items are; `extra` adds a staff column (buyer, refund). */
export function OrderList({ orders, extra }: { orders: Order[]; extra?: (o: Order) => ReactNode }) {
  const { t } = useTranslation()
  const f = useFormat()
  const when = useDateTime()
  return (
    <ul className="grid divide-y divide-border">
      {orders.map((o) => {
        const state = orderState(o)
        return (
          <li key={o.id} className="flex flex-wrap items-center gap-x-4 gap-y-2 py-3">
            <ItemIcon id={o.items[0]?.nameid ?? 0} />
            <div className="grid min-w-0 flex-1 gap-0.5">
              <span className="truncate font-medium">{o.name}</span>
              <span className="truncate text-xs text-muted-foreground">
                {when(o.created_at)} · {o.items.map((i) => `${i.amount}× ${i.name ?? `#${i.nameid}`}`).join(', ')}
              </span>
              {o.refund_reason && <span className="text-xs text-muted-foreground">{t('shop.refundReason', { reason: o.refund_reason })}</span>}
            </div>
            <span className="text-sm tabular-nums">{f.num(o.price)} {t(`currency.${o.currency}`, { defaultValue: o.currency })}</span>
            <Badge variant={state === 'refunded' || state === 'needs_review' ? 'secondary' : 'outline'}>
              {state === 'refunded' ? t('shop.refunded') : t(`inbox.state.${state}`)}
            </Badge>
            {extra?.(o)}
          </li>
        )
      })}
    </ul>
  )
}
