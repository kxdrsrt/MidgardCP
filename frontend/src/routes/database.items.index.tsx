import { Link, createFileRoute, useNavigate } from '@tanstack/react-router'
import { useDeferredValue } from 'react'
import { useTranslation } from 'react-i18next'
import { DbToolbar, selectClass } from '@/components/database/toolbar'
import { FormError, Page } from '@/components/form'
import { ItemIcon } from '@/components/item-icon'
import { Loading } from '@/components/loading'
import { PAGE, Pager, td, th } from '@/components/public/pager'
import { Card, CardContent } from '@/components/ui/card'
import { ITEM_TYPES, itemTypeKey, useDb, useDbFormat } from '@/lib/database'
import { useRealm } from '@/lib/realm'
import type { Schemas } from '@/lib/session'

interface Search {
  q?: string
  type?: string
  offset?: number
}

export const Route = createFileRoute('/database/items/')({
  validateSearch: (s: Record<string, unknown>): Search => ({
    q: typeof s.q === 'string' && s.q ? s.q.slice(0, 100) : undefined,
    type: ITEM_TYPES.includes(s.type as (typeof ITEM_TYPES)[number]) ? (s.type as string) : undefined,
    offset: typeof s.offset === 'number' && s.offset > 0 ? s.offset : undefined,
  }),
  component: Items,
})

function Items() {
  const { t } = useTranslation()
  const f = useDbFormat()
  const realm = useRealm().realm
  const search = Route.useSearch()
  const navigate = useNavigate({ from: '/database/items/' })
  const set = (s: Search) => navigate({ search: (old) => ({ ...old, offset: undefined, ...s }), replace: true })
  const q = useDeferredValue(search.q ?? '')
  const offset = search.offset ?? 0
  const params = new URLSearchParams({ q, offset: String(offset), limit: String(PAGE) })
  if (search.type) params.set('type', search.type)
  const res = useDb<Schemas['ItemPage']>(['items', realm?.id, q, search.type, offset], realm ? `/realms/${realm.id}/items?${params}` : null)
  const data = res.data

  return (
    <Page title={realm ? `${t('db.title')} · ${realm.name}` : t('db.title')}>
      <DbToolbar section="items" q={search.q ?? ''} onQuery={(v) => set({ q: v || undefined })}>
        <select aria-label={t('db.type')} className={`${selectClass} w-full sm:w-48`} value={search.type ?? ''} onChange={(e) => set({ type: e.target.value || undefined })}>
          <option value="">{t('db.allTypes')}</option>
          {ITEM_TYPES.map((k) => (
            <option key={k} value={k}>
              {t(`db.itemType.${k}`)}
            </option>
          ))}
        </select>
      </DbToolbar>
      <Card className="overflow-hidden py-0">
        <CardContent className="p-0">
          {res.isError ? (
            <div className="p-6"><FormError error={res.error} /></div>
          ) : !data ? (
            <Loading rows={8} />
          ) : data.entries.length === 0 ? (
            <p className="p-6 text-sm text-muted-foreground">{t('db.noItems')}</p>
          ) : (
            <table className="w-full text-sm">
              <thead className="text-muted-foreground">
                <tr className="border-b">
                  <th className={th}>{t('db.name')}</th>
                  <th className={`${th} hidden sm:table-cell`}>{t('db.type')}</th>
                  <th className={`${th} hidden text-right md:table-cell`}>{t('db.weight')}</th>
                  <th className={`${th} text-right`}>{t('db.id')}</th>
                </tr>
              </thead>
              <tbody>
                {data.entries.map((i) => (
                  <tr key={i.id} className="border-b last:border-0 [&>td]:align-middle">
                    <td className="p-0">
                      <Link
                        to="/database/items/$id"
                        params={{ id: String(i.id) }}
                        className="flex min-h-11 items-center gap-3 px-4 py-2 font-medium outline-none hover:text-accent-ink focus-visible:bg-muted"
                      >
                        <ItemIcon id={i.id} />
                        <span className="min-w-0">
                          {i.name}
                          {i.slots > 0 && <span className="text-muted-foreground"> [{i.slots}]</span>}
                        </span>
                      </Link>
                    </td>
                    <td className={`${td} hidden text-muted-foreground sm:table-cell`}>{t(`db.itemType.${itemTypeKey(i.type)}`, { defaultValue: i.type })}</td>
                    <td className={`${td} hidden text-right tabular-nums md:table-cell`}>{f.weight(i.weight)}</td>
                    <td className={`${td} text-right font-mono text-xs text-muted-foreground tabular-nums`}>{i.id}</td>
                  </tr>
                ))}
              </tbody>
            </table>
          )}
        </CardContent>
      </Card>
      {data && <Pager offset={offset} total={data.total} onChange={(o) => navigate({ search: (old) => ({ ...old, offset: o || undefined }) })} />}
    </Page>
  )
}
