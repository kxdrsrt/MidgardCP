import { useQuery, useQueryClient } from '@tanstack/react-query'
import { Link } from '@tanstack/react-router'
import { Shirt, ShoppingBag, X } from 'lucide-react'
import { useEffect, useId, useRef, useState } from 'react'
import { useTranslation } from 'react-i18next'
import { selectClass } from '@/components/database/toolbar'
import { TurnControls, TurnSurface, usePreloadTurns, useTurntable, withPose } from '@/components/turntable'
import { FormError } from '@/components/form'
import { ItemIcon } from '@/components/item-icon'
import { Button } from '@/components/ui/button'
import { api, post } from '@/lib/api'
import { useFormat } from '@/lib/public'
import { useRealm } from '@/lib/realm'
import type { Schemas } from '@/lib/session'
import { newKey, totals } from '@/lib/shop'
import { cn } from '@/lib/utils'

type Product = Schemas['ProductView']
type Mine = Schemas['MyShopView']

/**
 * Everything the player put on, drawn together on one of their characters (or a Novice), with the sum and one button to buy it all.
 * Sticky beside the products on wide screens; above them on phones, with a button to jump back to it.
 */
export function FittingRoom({ worn, note, mine, signedIn, onTakeOff, onClear, onBought, className }: {
  worn: Product[]
  /** Says what the last piece replaced. */
  note: string | null
  mine: Mine | undefined
  signedIn: boolean
  onTakeOff: (id: string) => void
  onClear: () => void
  onBought: (names: string[]) => void
  className?: string
}) {
  const { t } = useTranslation()
  const f = useFormat()
  const id = useId()
  const qc = useQueryClient()
  const realm = useRealm().realm
  const chars = useQuery({
    queryKey: ['characters', realm?.id],
    queryFn: () => api<Schemas['CharView'][]>(`/me/realms/${realm!.id}/characters`),
    enabled: signedIn && !!realm,
  })
  const own = chars.data ?? []
  const [picked, setPicked] = useState<string | null>(null)
  const valid = picked === 'm' || picked === 'f' || own.some((c) => String(c.char_id) === picked)
  const who = valid && picked ? picked : own[0] ? String(own[0].char_id) : 'm'

  const products = worn.map((p) => p.id).join(',')
  const { dir, motion, setMotion, setDir } = useTurntable()
  const base = !products
    ? null
    : /^\d+$/.test(who) && realm
      ? `/api/v1/me/shop/preview?products=${products}&realm=${encodeURIComponent(realm.id)}&char=${who}`
      : `/api/v1/shop/preview?products=${products}&gender=${who === 'f' ? 'f' : 'm'}`
  const src = base && withPose(base, dir, motion)
  usePreloadTurns(base, dir, motion)
  // The last picture stays (dimmed) while the next one loads, so changing the outfit never flashes empty.
  // Only a new outfit or character dims the old picture; turning just swaps it.
  const [shown, setShown] = useState<string | null>(null)
  const [shownBase, setShownBase] = useState<string | null>(null)
  const [failed, setFailed] = useState<string | null>(null)
  useEffect(() => {
    if (!src) return
    let live = true
    const img = new Image()
    img.onload = () => { if (live) { setShown(src); setShownBase(base) } }
    img.onerror = () => { if (live) setFailed(src) }
    img.src = src
    return () => { live = false }
  }, [src, base])

  const sums = totals(worn)
  const balance = (currency: string) => mine?.balances.find((b) => b.currency === currency)?.balance ?? 0
  const short = sums.some((s) => balance(s.currency) < s.price)
  const limited = worn.some((p) => p.per_account != null && (mine?.bought.find((b) => b.product_id === p.id)?.count ?? 0) >= p.per_account)
  const priceText = (s: { currency: string; price: number }) => `${f.num(s.price)} ${t(`currency.${s.currency}`, { defaultValue: s.currency })}`

  // One key per piece, made when the player opens the confirmation and kept for retries, so a lost answer never buys twice.
  const [keys, setKeys] = useState<{ outfit: string; byProduct: Record<string, string> } | null>(null)
  const confirming = keys?.outfit === products ? keys.byProduct : null
  const [busy, setBusy] = useState(false)
  const [error, setError] = useState<{ error: unknown; name: string } | null>(null)

  async function buyAll() {
    if (!confirming) return
    setBusy(true)
    setError(null)
    const left = { ...confirming }
    const done: string[] = []
    let current = ''
    try {
      for (const p of worn) {
        const key = left[p.id]
        if (!key) continue
        current = p.name
        await post('/me/shop/buy', { product_id: p.id, key })
        delete left[p.id]
        done.push(p.name)
      }
      setKeys(null)
    } catch (e) {
      setError({ error: e, name: current })
      setKeys({ outfit: products, byProduct: left })
    } finally {
      if (done.length > 0) {
        onBought(done)
        await Promise.all([
          qc.invalidateQueries({ queryKey: ['my-shop'] }),
          qc.invalidateQueries({ queryKey: ['inbox'] }),
        ])
      }
      setBusy(false)
    }
  }

  const panel = useRef<HTMLElement>(null)
  const [inView, setInView] = useState(true)
  useEffect(() => {
    const el = panel.current
    if (!el) return
    const io = new IntersectionObserver(([e]) => setInView(e.isIntersecting))
    io.observe(el)
    return () => io.disconnect()
  }, [])

  return (
    <>
      <aside
        ref={panel}
        id="fitting-room"
        aria-labelledby={`${id}-title`}
        className={cn('grid scroll-mt-24 grid-cols-[minmax(0,1fr)] gap-3 rounded-lg bg-card p-4 ring-1 ring-border', className)}
      >
        <h2 id={`${id}-title`} className="flex items-center gap-2 font-medium">
          <Shirt className="size-4 text-accent-ink" aria-hidden="true" /> {t('shop.fittingRoom')}
        </h2>
        {!src ? (
          <>
            {/* Keeps the place of the picture on wide screens, so the panel does not jump when the first piece goes on. */}
            <div className="hidden aspect-[5/6] w-full place-items-center rounded-md bg-muted/40 lg:grid">
              <Shirt className="size-10 text-muted-foreground/40" aria-hidden="true" />
            </div>
            <p className="text-sm text-muted-foreground">{t('shop.fittingRoomEmpty')}</p>
          </>
        ) : (
          <TurnSurface dir={dir} onDir={setDir} label={t('look.turnOutfit')} className="grid aspect-[5/6] w-full place-items-center rounded-md bg-muted/40">
          <div className="contents" aria-live="polite" aria-busy={shown !== src}>
            {failed === src ? (
              <p className="px-4 text-center text-xs text-muted-foreground">{t('shop.tryOnFailed')}</p>
            ) : shown ? (
              // Pixel art at twice its size: whole-number scaling keeps it sharp.
              <img
                src={shown}
                alt={t('shop.tryOnAlt', { name: worn.map((p) => p.name).join(', ') })}
                width={300}
                height={360}
                draggable={false}
                className={cn(
                  'w-[300px] max-w-full object-contain transition-opacity duration-150 ease-out [image-rendering:pixelated] motion-reduce:transition-none',
                  shown === src || shownBase === base ? 'opacity-100' : 'opacity-50',
                )}
              />
            ) : (
              <span className="size-6 animate-pulse rounded-full bg-muted-foreground/20 motion-reduce:animate-none" />
            )}
          </div>
          </TurnSurface>
        )}
        {src && <TurnControls dir={dir} motion={motion} onDir={setDir} onMotion={setMotion} />}
        <label htmlFor={`${id}-who`} className="sr-only">{t('shop.tryOnAs')}</label>
        <select id={`${id}-who`} className={cn(selectClass, 'w-full')} value={who} onChange={(e) => setPicked(e.target.value)}>
          {own.length > 0 && (
            <optgroup label={t('shop.tryOnMine')}>
              {own.map((c) => <option key={c.char_id} value={String(c.char_id)}>{c.name} · {c.class_name}</option>)}
            </optgroup>
          )}
          <optgroup label={t('shop.tryOnNovice')}>
            <option value="m">{t('shop.noviceM')}</option>
            <option value="f">{t('shop.noviceF')}</option>
          </optgroup>
        </select>

        {worn.length > 0 && (
          <>
            <ul className="grid gap-1.5 text-sm" aria-label={t('shop.worn')}>
              {worn.map((p) => (
                <li key={p.id} className="flex items-center gap-2">
                  <ItemIcon id={p.items[0]?.nameid ?? 0} />
                  <span className="grid min-w-0 flex-1">
                    <span className="truncate">{p.name}</span>
                    <span className="text-xs text-muted-foreground">
                      {p.slots.map((s) => t(`shop.slot.${s}`, { defaultValue: s })).join(' · ')} · {priceText(p)}
                    </span>
                  </span>
                  <Button variant="ghost" size="icon" className="size-8 shrink-0" aria-label={t('shop.takeOff', { name: p.name })}
                    onClick={() => onTakeOff(p.id)} disabled={busy}>
                    <X />
                  </Button>
                </li>
              ))}
            </ul>
            {note && <p className="text-xs text-muted-foreground" role="status">{note}</p>}
            <dl className="flex flex-wrap items-baseline justify-between gap-x-3 border-t border-border pt-3 text-sm">
              <dt className="text-muted-foreground">{t('shop.total')}</dt>
              <dd className="font-semibold tabular-nums text-accent-ink">{sums.map(priceText).join(' + ')}</dd>
            </dl>
            {error && (
              <div className="grid gap-1">
                <p className="text-sm">{t('shop.buyAllStopped', { name: error.name })}</p>
                <FormError error={error.error} />
              </div>
            )}
            {!signedIn ? (
              <Button variant="outline" asChild><Link to="/login">{t('shop.signInToBuy')}</Link></Button>
            ) : confirming ? (
              <div className="grid gap-2">
                <Button onClick={buyAll} disabled={busy}>
                  {t('shop.buyAllConfirm', { price: totals(worn.filter((p) => confirming[p.id])).map(priceText).join(' + ') })}
                </Button>
                <Button variant="ghost" onClick={() => { setKeys(null); setError(null) }} disabled={busy}>{t('common.cancel')}</Button>
              </div>
            ) : (
              <Button
                onClick={() => setKeys({ outfit: products, byProduct: Object.fromEntries(worn.map((p) => [p.id, newKey()])) })}
                disabled={short || limited}
              >
                <ShoppingBag /> {short ? t('shop.notEnough') : limited ? t('shop.limitReached') : t('shop.buyAll', { count: worn.length })}
              </Button>
            )}
            <Button variant="ghost" size="sm" className="justify-self-center" onClick={onClear} disabled={busy}>
              {t('shop.takeOffAll')}
            </Button>
          </>
        )}
      </aside>
      {/* On phones the panel sits above the products; this brings it back once it scrolled away. */}
      {worn.length > 0 && !inView && (
        <Button
          className="fixed inset-x-0 bottom-[calc(1rem+env(safe-area-inset-bottom))] z-10 mx-auto w-fit shadow-lg lg:hidden"
          onClick={() => panel.current?.scrollIntoView({
            behavior: matchMedia('(prefers-reduced-motion: reduce)').matches ? 'auto' : 'smooth',
            block: 'start',
          })}
        >
          <Shirt /> {t('shop.toFittingRoom', { count: worn.length })}
        </Button>
      )}
    </>
  )
}
