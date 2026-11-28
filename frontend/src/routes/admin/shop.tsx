import { useQuery, useQueryClient } from '@tanstack/react-query'
import { Link, createFileRoute } from '@tanstack/react-router'
import { Pencil, Plus, Save, Trash2, Undo2 } from 'lucide-react'
import { useId, useState } from 'react'
import { useTranslation } from 'react-i18next'
import { FormError } from '@/components/form'
import { ItemPreview } from '@/components/admin/reward-fields'
import { selectClass } from '@/components/database/toolbar'
import { ItemIcon } from '@/components/item-icon'
import { Loading } from '@/components/loading'
import { OrderList } from '@/components/shop/order-list'
import { Badge } from '@/components/ui/badge'
import { Button } from '@/components/ui/button'
import { Card, CardContent, CardHeader, CardTitle } from '@/components/ui/card'
import { Input } from '@/components/ui/input'
import { Label } from '@/components/ui/label'
import { Segmented } from '@/components/ui/segmented'
import { Switch } from '@/components/ui/switch'
import { api, del, post } from '@/lib/api'
import { useFormat } from '@/lib/public'
import { fromLocalInput, toLocalInput } from '@/lib/seasons'
import type { Schemas } from '@/lib/session'
import type { Order } from '@/lib/shop'
import { useSite } from '@/lib/site'

export const Route = createFileRoute('/admin/shop')({ component: AdminShop })

type View = Schemas['AdminShopView']
type ProductView = Schemas['AdminProductView']
type Body = Schemas['ProductBody']

const blank: Body = {
  name: '',
  description: '',
  category: '',
  items: [{ nameid: 0, amount: 1 }],
  currency: 'credits',
  price: 100,
  per_account: null,
  available_from: null,
  available_until: null,
  active: true,
  sort: 0,
}

function bodyOf(p: ProductView): Body {
  const { id: _id, names: _names, sold: _sold, on_sale: _on, blocked: _blocked, ...body } = p
  return body
}

function AdminShop() {
  const { t } = useTranslation()
  const qc = useQueryClient()
  const on = useSite().data?.features?.shop
  const q = useQuery({ queryKey: ['admin-shop'], queryFn: () => api<View>('/admin/shop') })
  const orders = useQuery({ queryKey: ['admin-shop-orders'], queryFn: () => api<Order[]>('/admin/shop/orders') })
  const [editing, setEditing] = useState<string | 'new' | null>(null)
  const [error, setError] = useState<unknown>(null)
  const refresh = () => Promise.all([
    qc.invalidateQueries({ queryKey: ['admin-shop'] }),
    qc.invalidateQueries({ queryKey: ['admin-shop-orders'] }),
    qc.invalidateQueries({ queryKey: ['shop'] }),
  ])

  async function setPolicy(policy: string) {
    setError(null)
    try {
      qc.setQueryData(['admin-shop'], await api<View>('/admin/shop/settings', { method: 'PUT', body: { policy } }))
      await qc.invalidateQueries({ queryKey: ['shop'] })
    } catch (e) {
      setError(e)
    }
  }

  async function save(id: string | 'new', b: Body) {
    if (id === 'new') await post('/admin/shop/products', b)
    else await api(`/admin/shop/products/${id}`, { method: 'PUT', body: b })
    await refresh()
    setEditing(null)
  }

  return (
    <div className="grid gap-6">
      <div className="flex flex-wrap items-center gap-4">
        <div className="grid flex-1 gap-1">
          <h1 className="text-2xl font-semibold tracking-tight">{t('shop.title')}</h1>
          <p className="text-sm text-muted-foreground">{t('shop.adminLead')}</p>
        </div>
        {editing !== 'new' && q.data?.items_deliverable && (
          <Button onClick={() => setEditing('new')}><Plus /> {t('shop.newProduct')}</Button>
        )}
      </div>
      {on === false && (
        <p className="rounded-lg bg-muted px-4 py-3 text-sm">
          {t('shop.moduleOff')}{' '}
          <Link to="/admin/modules" className="underline underline-offset-4">{t('modules.title')}</Link>
        </p>
      )}
      {q.data && !q.data.items_deliverable && (
        <p className="rounded-lg bg-muted px-4 py-3 text-sm">{t('shop.noDelivery')}</p>
      )}
      <FormError error={q.error ?? error} />
      {q.isPending && <Loading rows={3} />}
      {q.data && (
        <Card>
          <CardHeader><CardTitle className="text-base">{t('shop.policy')}</CardTitle></CardHeader>
          <CardContent className="grid gap-2">
            <Segmented
              label={t('shop.policy')}
              value={q.data.settings.policy === 'any' ? 'any' : 'cosmetic'}
              options={[{ value: 'cosmetic', label: t('shop.policyCosmetic') }, { value: 'any', label: t('shop.policyAny') }] as const}
              onChange={(v) => void setPolicy(v)}
            />
            <p className="text-xs text-muted-foreground">{t(q.data.settings.policy === 'any' ? 'shop.policyAnyHint' : 'shop.policyCosmeticHint')}</p>
          </CardContent>
        </Card>
      )}
      {editing === 'new' && q.data && (
        <Card>
          <CardHeader><CardTitle className="text-base">{t('shop.newProduct')}</CardTitle></CardHeader>
          <CardContent>
            <ProductForm initial={blank} currencies={q.data.currencies} onSave={(b) => save('new', b)} onCancel={() => setEditing(null)} />
          </CardContent>
        </Card>
      )}
      {q.data && q.data.products.length === 0 && editing !== 'new' && <p className="text-sm text-muted-foreground">{t('shop.noProducts')}</p>}
      <ul className="grid gap-2">
        {q.data?.products.map((p) => (
          <li key={p.id} className="rounded-lg bg-card ring-1 ring-border">
            {editing === p.id ? (
              <div className="p-4">
                <ProductForm initial={bodyOf(p)} currencies={q.data.currencies} sold={p.sold}
                  onSave={(b) => save(p.id, b)} onCancel={() => setEditing(null)}
                  onDelete={async () => { await del(`/admin/shop/products/${p.id}`); await refresh(); setEditing(null) }} />
              </div>
            ) : (
              <ProductRow product={p} onEdit={() => setEditing(p.id)} />
            )}
          </li>
        ))}
      </ul>
      <Card>
        <CardHeader><CardTitle className="text-base">{t('shop.orders')}</CardTitle></CardHeader>
        <CardContent>
          {orders.isError && <FormError error={orders.error} />}
          {orders.data?.length === 0 && <p className="text-sm text-muted-foreground">{t('shop.noOrders')}</p>}
          {orders.data && (
            <OrderList orders={orders.data} extra={(o) => <OrderStaff order={o} onDone={refresh} />} />
          )}
        </CardContent>
      </Card>
    </div>
  )
}

function ProductRow({ product: p, onEdit }: { product: ProductView; onEdit: () => void }) {
  const { t } = useTranslation()
  const f = useFormat()
  const state = p.blocked ? 'blocked' : p.on_sale ? 'onSale' : p.active ? 'scheduled' : 'off'
  return (
    <div className="flex flex-wrap items-center gap-3 px-4 py-3">
      <ItemIcon id={p.items[0]?.nameid ?? 0} />
      <div className="grid min-w-0 flex-1 gap-0.5">
        <span className="flex items-center gap-2">
          <span className="truncate font-medium">{p.name}</span>
          <Badge variant={state === 'onSale' ? 'outline' : 'secondary'}>{t(`shop.state.${state}`)}</Badge>
        </span>
        <span className="truncate text-xs text-muted-foreground">
          {p.items.map((i, n) => `${i.amount}× ${p.names[n] ?? `#${i.nameid}`}`).join(', ')}
          {p.category && ` · ${p.category}`}
        </span>
      </div>
      <span className="text-sm tabular-nums">{f.num(p.price)} {t(`currency.${p.currency}`, { defaultValue: p.currency })}</span>
      <span className="w-24 text-right text-xs text-muted-foreground">{t('shop.sold', { count: p.sold })}</span>
      <Button variant="ghost" size="icon" aria-label={t('shop.edit', { name: p.name })} onClick={onEdit}><Pencil /></Button>
    </div>
  )
}

function ProductForm({ initial, currencies, sold = 0, onSave, onCancel, onDelete }: {
  initial: Body
  currencies: string[]
  sold?: number
  onSave: (b: Body) => Promise<void>
  onCancel: () => void
  onDelete?: () => Promise<void>
}) {
  const { t } = useTranslation()
  const id = useId()
  const [b, setB] = useState<Body>(initial)
  const [busy, setBusy] = useState(false)
  const [error, setError] = useState<unknown>(null)
  const setItem = (i: number, v: Body['items'][number]) => setB({ ...b, items: b.items.map((x, j) => (j === i ? v : x)) })

  async function run(f: () => Promise<void>) {
    setBusy(true)
    setError(null)
    try {
      await f()
    } catch (e) {
      setError(e)
    } finally {
      setBusy(false)
    }
  }

  return (
    <form onSubmit={(e) => { e.preventDefault(); void run(() => onSave(b)) }} className="grid gap-5">
      <div className="grid gap-4 sm:grid-cols-2">
        <div className="grid gap-1.5">
          <Label htmlFor={`${id}-name`}>{t('shop.name')}</Label>
          <Input id={`${id}-name`} required maxLength={80} value={b.name} onChange={(e) => setB({ ...b, name: e.target.value })} />
        </div>
        <div className="grid gap-1.5">
          <Label htmlFor={`${id}-cat`}>{t('shop.category')}</Label>
          <Input id={`${id}-cat`} maxLength={40} value={b.category ?? ''} placeholder={t('shop.categoryPlaceholder')}
            onChange={(e) => setB({ ...b, category: e.target.value })} />
        </div>
        <div className="grid gap-1.5 sm:col-span-2">
          <Label htmlFor={`${id}-desc`}>{t('shop.description')}</Label>
          <textarea id={`${id}-desc`} maxLength={2000} rows={3} value={b.description ?? ''}
            className="rounded-md border border-input bg-transparent px-3 py-2 text-sm shadow-xs outline-none focus-visible:border-ring focus-visible:ring-[3px] focus-visible:ring-ring/50"
            onChange={(e) => setB({ ...b, description: e.target.value })} />
        </div>
      </div>

      <fieldset className="grid gap-2">
        <legend className="mb-2 text-sm font-medium">{t('shop.items')}</legend>
        {b.items.map((s, i) => (
          <div key={i} className="flex flex-wrap items-center gap-3">
            <Input aria-label={t('admin.giftItem')} inputMode="numeric" className="w-24" value={s.nameid || ''}
              onChange={(e) => setItem(i, { ...s, nameid: /^\d{1,10}$/.test(e.target.value) ? Number(e.target.value) : 0 })} />
            <ItemPreview nameid={s.nameid > 0 ? s.nameid : null} />
            <Input aria-label={t('admin.giftAmount')} type="number" min={1} max={30000} className="w-24" value={s.amount}
              onChange={(e) => setItem(i, { ...s, amount: Math.max(1, Number(e.target.value) || 1) })} />
            {b.items.length > 1 && (
              <Button type="button" variant="ghost" size="icon" aria-label={t('shop.removeItem')}
                onClick={() => setB({ ...b, items: b.items.filter((_, j) => j !== i) })}><Trash2 /></Button>
            )}
          </div>
        ))}
        {b.items.length < 10 && (
          <Button type="button" variant="outline" size="sm" className="justify-self-start"
            onClick={() => setB({ ...b, items: [...b.items, { nameid: 0, amount: 1 }] })}>
            <Plus /> {t('shop.addItem')}
          </Button>
        )}
      </fieldset>

      <div className="grid gap-4 sm:grid-cols-3">
        <div className="grid gap-1.5">
          <Label htmlFor={`${id}-price`}>{t('shop.price')}</Label>
          <Input id={`${id}-price`} type="number" min={1} required value={b.price}
            onChange={(e) => setB({ ...b, price: Math.max(1, Number(e.target.value) || 1) })} />
        </div>
        <div className="grid gap-1.5">
          <Label htmlFor={`${id}-cur`}>{t('attendance.currency')}</Label>
          <select id={`${id}-cur`} className={selectClass} value={b.currency} onChange={(e) => setB({ ...b, currency: e.target.value })}>
            {currencies.map((c) => <option key={c} value={c}>{t(`currency.${c}`, { defaultValue: c })}</option>)}
          </select>
        </div>
        <div className="grid gap-1.5">
          <Label htmlFor={`${id}-limit`}>{t('shop.perAccount')}</Label>
          <Input id={`${id}-limit`} type="number" min={1} max={1000} placeholder={t('shop.noLimit')} value={b.per_account ?? ''}
            onChange={(e) => setB({ ...b, per_account: e.target.value === '' ? null : Math.max(1, Number(e.target.value) || 1) })} />
        </div>
        <div className="grid gap-1.5">
          <Label htmlFor={`${id}-from`}>{t('shop.from')}</Label>
          <Input id={`${id}-from`} type="datetime-local" value={b.available_from ? toLocalInput(b.available_from) : ''}
            onChange={(e) => setB({ ...b, available_from: e.target.value ? fromLocalInput(e.target.value) : null })} />
        </div>
        <div className="grid gap-1.5">
          <Label htmlFor={`${id}-until`}>{t('shop.untilLabel')}</Label>
          <Input id={`${id}-until`} type="datetime-local" value={b.available_until ? toLocalInput(b.available_until) : ''}
            onChange={(e) => setB({ ...b, available_until: e.target.value ? fromLocalInput(e.target.value) : null })} />
        </div>
        <div className="grid gap-1.5">
          <Label htmlFor={`${id}-sort`}>{t('shop.sort')}</Label>
          <Input id={`${id}-sort`} type="number" value={b.sort ?? 0} onChange={(e) => setB({ ...b, sort: Number(e.target.value) || 0 })} />
        </div>
      </div>
      <div className="flex items-center gap-3">
        <Switch checked={b.active ?? true} onChange={(v) => setB({ ...b, active: v })} labelledBy={`${id}-active`} />
        <span id={`${id}-active`} className="text-sm">{t('shop.active')}</span>
      </div>

      <FormError error={error} />
      <div className="flex flex-wrap gap-2">
        <Button type="submit" disabled={busy}><Save /> {t('common.save')}</Button>
        <Button type="button" variant="ghost" onClick={onCancel}>{t('common.cancel')}</Button>
        {onDelete && sold === 0 && (
          <Button type="button" variant="ghost" className="ml-auto text-destructive" disabled={busy} onClick={() => void run(onDelete)}>
            <Trash2 /> {t('shop.delete')}
          </Button>
        )}
      </div>
    </form>
  )
}

function OrderStaff({ order: o, onDone }: { order: Order; onDone: () => Promise<unknown> }) {
  const { t } = useTranslation()
  const [open, setOpen] = useState(false)
  const [reason, setReason] = useState('')
  const [error, setError] = useState<unknown>(null)
  const [busy, setBusy] = useState(false)
  async function refund(e: React.FormEvent) {
    e.preventDefault()
    setBusy(true)
    setError(null)
    try {
      await post(`/admin/shop/orders/${o.id}/refund`, { reason })
      setOpen(false)
      await onDone()
    } catch (err) {
      setError(err)
    } finally {
      setBusy(false)
    }
  }
  return (
    <>
      {o.account_id && (
        <Link to="/admin/accounts/$id" params={{ id: o.account_id }} className="w-28 truncate text-sm hover:underline">{o.display_name}</Link>
      )}
      {o.refundable && !open && (
        <Button variant="ghost" size="sm" onClick={() => setOpen(true)}><Undo2 /> {t('shop.refund')}</Button>
      )}
      {open && (
        <form onSubmit={refund} className="flex basis-full flex-wrap items-center gap-2">
          <Input aria-label={t('shop.refundReasonLabel')} placeholder={t('shop.refundReasonLabel')} required minLength={3} maxLength={500}
            className="min-w-48 flex-1" value={reason} onChange={(e) => setReason(e.target.value)} />
          <Button type="submit" size="sm" disabled={busy}>{t('shop.refundConfirm')}</Button>
          <Button type="button" size="sm" variant="ghost" onClick={() => setOpen(false)}>{t('common.cancel')}</Button>
          <div className="basis-full"><FormError error={error} /></div>
        </form>
      )}
    </>
  )
}
