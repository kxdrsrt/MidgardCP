import { Link, createFileRoute, useNavigate } from '@tanstack/react-router'
import { MapPin } from 'lucide-react'
import { useDeferredValue } from 'react'
import { useTranslation } from 'react-i18next'
import { FormError, Page } from '@/components/form'
import { ItemIcon } from '@/components/item-icon'
import { Loading } from '@/components/loading'
import { PAGE, Pager, td, th } from '@/components/public/pager'
import { SearchField } from '@/components/search-field'
import { Card, CardContent } from '@/components/ui/card'
import { Segmented } from '@/components/ui/segmented'
import { useFormat, usePaged } from '@/lib/public'
import { useRealm } from '@/lib/realm'
import type { Schemas } from '@/lib/session'

type Side = 'sell' | 'buy'

interface Search {
  side?: Side
  q?: string
  offset?: number
}

export const Route = createFileRoute('/market')({
  validateSearch: (s: Record<string, unknown>): Search => ({
    side: s.side === 'buy' ? 'buy' : undefined,
    q: typeof s.q === 'string' && s.q ? s.q.slice(0, 100) : undefined,
    offset: typeof s.offset === 'number' && s.offset > 0 ? s.offset : undefined,
  }),
  component: Market,
})

function Market() {
  const { t } = useTranslation()
  const f = useFormat()
  const realm = useRealm().realm
  const search = Route.useSearch()
  const navigate = useNavigate({ from: '/market' })
  const set = (s: Search) => navigate({ search: (old) => ({ ...old, offset: undefined, ...s }), replace: true })
  const side = search.side ?? 'sell'
  const q = useDeferredValue(search.q ?? '')
  const offset = search.offset ?? 0
  const params = new URLSearchParams({ side, q, offset: String(offset), limit: String(PAGE) })
  const res = usePaged<Schemas['MarketPage']>(['market', realm?.id, params.toString()], realm ? `/realms/${realm.id}/market?${params}` : null)
  const data = res.data

  return (
    <Page title={realm ? `${t('market.title')} · ${realm.name}` : t('market.title')}>
      <div className="grid gap-3">
        <Segmented
          className="w-fit max-w-full"
          label={t('market.title')}
          value={side}
          onChange={(s) => set({ side: s === 'sell' ? undefined : s })}
          options={[
            { value: 'sell', label: t('market.selling') },
            { value: 'buy', label: t('market.buying') },
          ]}
        />
        <SearchField value={search.q ?? ''} onChange={(v) => set({ q: v || undefined })} label={t('market.search')} placeholder={t('market.searchPlaceholder')} />
      </div>
      <Card className="overflow-hidden py-0">
        <CardContent className="p-0">
          {res.isError ? (
            <div className="p-6"><FormError error={res.error} /></div>
          ) : !data ? (
            <Loading rows={8} />
          ) : data.entries.length === 0 ? (
            <p className="p-6 text-sm text-muted-foreground">{t(data.shops === 0 ? `market.noShops_${side}` : 'market.noMatch')}</p>
          ) : (
            <table className="w-full text-sm">
              <thead className="text-muted-foreground">
                <tr className="border-b">
                  <th className={th}>{t('market.item')}</th>
                  <th className={`${th} text-right`}>{t('market.price')}</th>
                  <th className={`${th} hidden text-right sm:table-cell`}>{t('market.amount')}</th>
                  <th className={`${th} hidden md:table-cell`}>{t('market.shop')}</th>
                </tr>
              </thead>
              <tbody>
                {data.entries.map((e, i) => (
                  <tr key={i} className="border-b last:border-0 [&>td]:align-middle">
                    <td className="p-0">
                      <Link
                        to="/database/items/$id"
                        params={{ id: String(e.item_id) }}
                        className="flex min-h-11 items-center gap-3 px-4 py-2 outline-none hover:text-accent-ink focus-visible:bg-muted"
                      >
                        <ItemIcon id={e.item_id} />
                        <span className="grid min-w-0">
                          <span className="font-medium">
                            {e.refine > 0 && `+${e.refine} `}
                            {e.name}
                            {e.slots > 0 && <span className="text-muted-foreground"> [{e.slots}]</span>}
                          </span>
                          {e.cards.length > 0 && <span className="truncate text-xs text-muted-foreground">{e.cards.map((c) => c.name).join(', ')}</span>}
                          <span className="text-xs text-muted-foreground sm:hidden">
                            {f.num(e.amount)} × · {e.owner}
                          </span>
                        </span>
                      </Link>
                    </td>
                    <td className={`${td} text-right font-medium whitespace-nowrap tabular-nums`}>{f.num(e.price)} z</td>
                    <td className={`${td} hidden text-right tabular-nums sm:table-cell`}>{f.num(e.amount)}</td>
                    <td className={`${td} hidden md:table-cell`}>
                      <span className="grid">
                        <span className="truncate">{e.shop_title}</span>
                        <span className="inline-flex items-center gap-1 text-xs text-muted-foreground">
                          {e.owner} · <MapPin aria-hidden className="size-3" />
                          <span className="font-mono">
                            {e.map} {e.x},{e.y}
                          </span>
                        </span>
                      </span>
                    </td>
                  </tr>
                ))}
              </tbody>
            </table>
          )}
        </CardContent>
      </Card>
      {data && (
        <>
          <Pager offset={offset} total={data.total} onChange={(o) => navigate({ search: (old) => ({ ...old, offset: o || undefined }) })} />
          <p className="text-xs text-muted-foreground">{t('market.updated', { when: f.ago(data.computed_at), shops: data.shops })}</p>
        </>
      )}
    </Page>
  )
}
