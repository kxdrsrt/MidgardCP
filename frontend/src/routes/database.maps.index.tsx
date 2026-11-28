import { Link, createFileRoute, useNavigate } from '@tanstack/react-router'
import { Crown } from 'lucide-react'
import { useDeferredValue } from 'react'
import { useTranslation } from 'react-i18next'
import { DbToolbar } from '@/components/database/toolbar'
import { FormError, Page } from '@/components/form'
import { MapPicture } from '@/components/item-icon'
import { Loading } from '@/components/loading'
import { PAGE, Pager } from '@/components/public/pager'
import { Switch } from '@/components/ui/switch'
import { useDb, useDbFormat } from '@/lib/database'
import { useRealm } from '@/lib/realm'
import type { Schemas } from '@/lib/session'

interface Search {
  q?: string
  /** Show maps without monsters too (towns, inns). */
  all?: boolean
  offset?: number
}

export const Route = createFileRoute('/database/maps/')({
  validateSearch: (s: Record<string, unknown>): Search => ({
    q: typeof s.q === 'string' && s.q ? s.q.slice(0, 100) : undefined,
    all: s.all === true ? true : undefined,
    offset: typeof s.offset === 'number' && s.offset > 0 ? s.offset : undefined,
  }),
  component: Maps,
})

function Maps() {
  const { t } = useTranslation()
  const f = useDbFormat()
  const realm = useRealm().realm
  const search = Route.useSearch()
  const navigate = useNavigate({ from: '/database/maps/' })
  const set = (s: Search) => navigate({ search: (old) => ({ ...old, offset: undefined, ...s }), replace: true })
  const q = useDeferredValue(search.q ?? '')
  const offset = search.offset ?? 0
  const params = new URLSearchParams({ q, offset: String(offset), limit: String(PAGE) })
  if (!search.all) params.set('monsters', 'true')
  const res = useDb<Schemas['MapPage']>(['maps', realm?.id, params.toString()], realm ? `/realms/${realm.id}/maps?${params}` : null)
  const data = res.data

  return (
    <Page title={realm ? `${t('db.title')} · ${realm.name}` : t('db.title')}>
      <DbToolbar section="maps" q={search.q ?? ''} onQuery={(v) => set({ q: v || undefined })}>
        <div className="inline-flex min-h-11 items-center gap-2 text-sm">
          <Switch checked={!!search.all} onChange={(v) => set({ all: v || undefined })} labelledBy="all-maps" />
          <span id="all-maps" onClick={() => set({ all: !search.all || undefined })}>
            {t('db.allMaps')}
          </span>
        </div>
      </DbToolbar>
      {res.isError ? (
        <FormError error={res.error} />
      ) : !data ? (
        <Loading rows={8} />
      ) : data.entries.length === 0 ? (
        <p className="text-sm text-muted-foreground">{t('db.noMaps')}</p>
      ) : (
        <ul className="grid grid-cols-2 gap-3 sm:grid-cols-3 md:grid-cols-4">
          {data.entries.map((m) => (
            <li key={m.name}>
              <Link
                to="/database/maps/$map"
                params={{ map: m.name }}
                className="group grid gap-2 rounded-xl p-1.5 outline-none transition-colors hover:bg-muted/60 focus-visible:ring-[3px] focus-visible:ring-ring/50 active:bg-muted"
              >
                <MapPicture name={m.name} className="w-full" />
                <span className="grid gap-0.5 px-1 pb-1">
                  <span className="flex items-center gap-1.5 font-mono text-sm font-medium group-hover:text-accent-ink">
                    <span className="truncate">{m.name}</span>
                    {m.mvp && <Crown aria-label="MVP" className="size-3.5 shrink-0 text-rank-gold" />}
                  </span>
                  <span className="text-xs text-muted-foreground">
                    {m.monsters > 0 ? t('db.mapMonsters', { count: m.monsters, kinds: m.kinds, n: f.num(m.monsters) }) : t('db.noMonstersHere')}
                  </span>
                </span>
              </Link>
            </li>
          ))}
        </ul>
      )}
      {data && <Pager offset={offset} total={data.total} onChange={(o) => navigate({ search: (old) => ({ ...old, offset: o || undefined }) })} />}
    </Page>
  )
}
