import { useQuery, useQueryClient } from '@tanstack/react-query'
import { Link, createFileRoute } from '@tanstack/react-router'
import { Check, Shirt, ShieldCheck, ShoppingBag } from 'lucide-react'
import { useEffect, useState } from 'react'
import { useTranslation } from 'react-i18next'
import { FormError, Notice, Page } from '@/components/form'
import { ItemIcon } from '@/components/item-icon'
import { Loading } from '@/components/loading'
import { OrderList } from '@/components/shop/order-list'
import { FittingRoom } from '@/components/shop/fitting-room'
import { Button } from '@/components/ui/button'
import { Card, CardContent, CardHeader, CardTitle } from '@/components/ui/card'
import { api, post } from '@/lib/api'
import { useFormat } from '@/lib/public'
import { useDateTime } from '@/lib/seasons'
import { type Schemas, useSession } from '@/lib/session'
import { newKey, putOn } from '@/lib/shop'
import { useSite } from '@/lib/site'

export const Route = createFileRoute('/shop')({ component: Shop })

type Product = Schemas['ProductView']
type Mine = Schemas['MyShopView']

const OUTFIT = 'midgard.outfit'

function Shop() {
  const { t } = useTranslation()
  const f = useFormat()
  const session = useSession().data
  const signedIn = !!session?.authenticated && !!session.account
  const q = useQuery({ queryKey: ['shop'], queryFn: () => api<Schemas['ShopView']>('/shop') })
  const mine = useQuery({ queryKey: ['my-shop'], queryFn: () => api<Mine>('/me/shop'), enabled: signedIn })
  const [bought, setBought] = useState<string | null>(null)
  const pictures = !!useSite().data?.character_pictures
  const room = pictures && !!q.data?.products.some((p) => p.wearable)

  // The outfit outlives a reload but not the tab; pieces no longer on sale drop out on their own.
  const [outfit, setOutfit] = useState<string[]>(() => {
    try {
      const v: unknown = JSON.parse(sessionStorage.getItem(OUTFIT) ?? '[]')
      return Array.isArray(v) ? v.filter((x): x is string => typeof x === 'string') : []
    } catch {
      return []
    }
  })
  useEffect(() => sessionStorage.setItem(OUTFIT, JSON.stringify(outfit)), [outfit])
  const [note, setNote] = useState<string | null>(null)
  const byId = new Map(q.data?.products.filter((p) => p.wearable).map((p) => [p.id, p]))
  const worn = outfit.flatMap((id) => byId.get(id) ?? [])

  function wear(p: Product) {
    if (worn.some((w) => w.id === p.id)) {
      setOutfit(worn.filter((w) => w.id !== p.id).map((w) => w.id))
      setNote(null)
      return
    }
    const next = putOn(worn, p)
    const off = worn.filter((w) => !next.includes(w))
    setOutfit(next.map((w) => w.id))
    setNote(off.length > 0 ? t('shop.replaced', { name: p.name, off: off.map((w) => w.name).join(', ') }) : null)
  }

  const categories = [...new Set(q.data?.products.map((p) => p.category) ?? [])]
  const list = categories.map((c) => (
    <section key={c || '-'} className="grid gap-3" aria-label={c || t('shop.title')}>
      {c && <h2 className="text-sm font-medium text-muted-foreground">{c}</h2>}
      <ul className="grid gap-3 sm:grid-cols-2">
        {q.data?.products.filter((p) => p.category === c).map((p) => (
          <ProductCard key={p.id} product={p} signedIn={signedIn} mine={mine.data}
            onBought={() => setBought(p.name)}
            wearing={room && p.wearable ? worn.some((w) => w.id === p.id) : null} onWear={() => wear(p)} />
        ))}
      </ul>
    </section>
  ))
  return (
    <Page title={t('shop.title')} wide={room}>
      <div className="-mt-3 grid gap-3">
        <p className="text-sm text-muted-foreground">{t('shop.lead')}</p>
        {q.data?.policy === 'cosmetic' && (
          <p className="flex items-center gap-2 text-sm">
            <ShieldCheck className="size-4 shrink-0 text-accent-ink" aria-hidden="true" />
            {t('shop.cosmeticOnly')}
          </p>
        )}
        {signedIn && mine.data && (
          <p className="flex flex-wrap gap-x-4 gap-y-1 text-sm" aria-label={t('shop.balances')}>
            {(mine.data.balances.length > 0 ? mine.data.balances : [{ currency: 'credits', balance: 0 }]).map((b) => (
              <span key={b.currency}>
                <span className="text-muted-foreground">{t(`currency.${b.currency}`, { defaultValue: b.currency })}:</span>{' '}
                <span className="font-medium tabular-nums">{f.num(b.balance)}</span>
              </span>
            ))}
          </p>
        )}
      </div>
      {bought && (
        <Notice>
          <span>{t('shop.bought', { name: bought })}</span>{' '}
          <Link to="/me/inbox" className="font-medium underline underline-offset-4">{t('shop.toInbox')}</Link>
        </Notice>
      )}
      {q.isError && <FormError error={q.error} />}
      {q.isPending && <Loading rows={3} />}
      {q.isSuccess && q.data.products.length === 0 && <p className="text-sm text-muted-foreground">{t('shop.empty')}</p>}
      {room ? (
        <div className="grid items-start gap-6 lg:grid-cols-[minmax(0,1fr)_21rem]">
          <FittingRoom
            className="lg:sticky lg:top-20 lg:order-last lg:max-h-[calc(100dvh-6rem)] lg:overflow-y-auto"
            worn={worn} note={note} mine={mine.data} signedIn={signedIn}
            onTakeOff={(id) => { setOutfit(outfit.filter((o) => o !== id)); setNote(null) }}
            onClear={() => { setOutfit([]); setNote(null) }}
            onBought={(names) => setBought(names.join(', '))}
          />
          <div className="grid gap-6">{list}</div>
        </div>
      ) : list}
      {signedIn && mine.data && mine.data.orders.length > 0 && (
        <Card>
          <CardHeader><CardTitle className="text-base">{t('shop.myOrders')}</CardTitle></CardHeader>
          <CardContent><OrderList orders={mine.data.orders} /></CardContent>
        </Card>
      )}
    </Page>
  )
}

function ProductCard({ product: p, signedIn, mine, onBought, wearing, onWear }: {
  product: Product
  signedIn: boolean
  mine: Mine | undefined
  onBought: () => void
  /** `null` when it cannot be tried on. */
  wearing: boolean | null
  onWear: () => void
}) {
  const { t } = useTranslation()
  const f = useFormat()
  const when = useDateTime()
  const qc = useQueryClient()
  // Set when the player opens the confirmation; kept for retries so a lost answer never buys twice.
  const [key, setKey] = useState<string | null>(null)
  const [busy, setBusy] = useState(false)
  const [error, setError] = useState<unknown>(null)
  const count = mine?.bought.find((b) => b.product_id === p.id)?.count ?? 0
  const balance = mine?.balances.find((b) => b.currency === p.currency)?.balance ?? 0
  const atLimit = p.per_account != null && count >= p.per_account
  const price = `${f.num(p.price)} ${t(`currency.${p.currency}`, { defaultValue: p.currency })}`

  async function buy() {
    if (!key) return
    setBusy(true)
    setError(null)
    try {
      await post('/me/shop/buy', { product_id: p.id, key })
      setKey(null)
      onBought()
      await Promise.all([
        qc.invalidateQueries({ queryKey: ['my-shop'] }),
        qc.invalidateQueries({ queryKey: ['inbox'] }),
      ])
    } catch (e) {
      setError(e)
    } finally {
      setBusy(false)
    }
  }

  return (
    <li className="flex flex-col gap-3 rounded-lg bg-card p-4 ring-1 ring-border">
      <div className="flex items-start gap-3">
        <ItemIcon id={p.items[0]?.nameid ?? 0} scale={2} />
        <div className="grid min-w-0 flex-1 gap-0.5">
          <span className="font-medium">{p.name}</span>
          <span className="text-sm font-semibold tabular-nums text-accent-ink">{price}</span>
        </div>
      </div>
      {p.description && <p className="text-sm whitespace-pre-line text-muted-foreground">{p.description}</p>}
      <ul className="grid gap-1 text-sm">
        {p.items.map((i) => (
          <li key={i.nameid} className="flex items-center gap-2">
            <ItemIcon id={i.nameid} />
            <Link to="/database/items/$id" params={{ id: String(i.nameid) }} className="truncate hover:underline">
              {i.amount}× {i.name ?? `#${i.nameid}`}
            </Link>
          </li>
        ))}
      </ul>
      {wearing != null && (
        <Button variant={wearing ? 'secondary' : 'outline'} size="sm" className="justify-self-start" aria-pressed={wearing} onClick={onWear}>
          {wearing ? <Check /> : <Shirt />} {wearing ? t('shop.wearing') : t('shop.wear')}
        </Button>
      )}
      {(p.per_account != null || p.available_until) && (
        <p className="text-xs text-muted-foreground">
          {p.per_account != null && t('shop.limit', { count: p.per_account, bought: count })}
          {p.per_account != null && p.available_until && ' · '}
          {p.available_until && t('shop.until', { when: when(p.available_until) })}
        </p>
      )}
      <div className="mt-auto grid gap-2">
        <FormError error={error} />
        {!signedIn ? (
          <Button variant="outline" asChild><Link to="/login">{t('shop.signInToBuy')}</Link></Button>
        ) : atLimit ? (
          <Button variant="outline" disabled><Check /> {t('shop.limitReached')}</Button>
        ) : key ? (
          <div className="flex flex-wrap gap-2">
            <Button onClick={buy} disabled={busy} aria-describedby={`balance-${p.id}`}>{t('shop.confirm', { price })}</Button>
            <Button variant="ghost" onClick={() => { setKey(null); setError(null) }} disabled={busy}>{t('common.cancel')}</Button>
            <span id={`balance-${p.id}`} className="basis-full text-xs text-muted-foreground">
              {t('shop.after', { balance: f.num(balance - p.price) })}
            </span>
          </div>
        ) : (
          <Button onClick={() => setKey(newKey())} disabled={balance < p.price}>
            <ShoppingBag /> {balance < p.price ? t('shop.notEnough') : t('shop.buy')}
          </Button>
        )}
      </div>
    </li>
  )
}
