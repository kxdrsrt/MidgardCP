import { Link, createFileRoute, useNavigate } from '@tanstack/react-router'
import { Crown } from 'lucide-react'
import { useDeferredValue } from 'react'
import { useTranslation } from 'react-i18next'
import { DbToolbar, selectClass } from '@/components/database/toolbar'
import { FormError, Page } from '@/components/form'
import { MobPicture } from '@/components/item-icon'
import { Loading } from '@/components/loading'
import { PAGE, Pager, td, th } from '@/components/public/pager'
import { Card, CardContent } from '@/components/ui/card'
import { Switch } from '@/components/ui/switch'
import { ELEMENTS, RACES, SIZES, useDb, useDbFormat } from '@/lib/database'
import { useRealm } from '@/lib/realm'
import type { Schemas } from '@/lib/session'

interface Search {
  q?: string
  mvp?: boolean
  race?: string
  element?: string
  size?: string
  offset?: number
}

const pick = (list: readonly string[], v: unknown) => (list.includes(v as string) ? (v as string) : undefined)

export const Route = createFileRoute('/database/monsters/')({
  validateSearch: (s: Record<string, unknown>): Search => ({
    q: typeof s.q === 'string' && s.q ? s.q.slice(0, 100) : undefined,
    mvp: s.mvp === true ? true : undefined,
    race: pick(RACES, s.race),
    element: pick(ELEMENTS, s.element),
    size: pick(SIZES, s.size),
    offset: typeof s.offset === 'number' && s.offset > 0 ? s.offset : undefined,
  }),
  component: Monsters,
})

function Monsters() {
  const { t } = useTranslation()
  const f = useDbFormat()
  const realm = useRealm().realm
  const search = Route.useSearch()
  const navigate = useNavigate({ from: '/database/monsters/' })
  const set = (s: Search) => navigate({ search: (old) => ({ ...old, offset: undefined, ...s }), replace: true })
  const q = useDeferredValue(search.q ?? '')
  const offset = search.offset ?? 0
  const params = new URLSearchParams({ q, offset: String(offset), limit: String(PAGE) })
  if (search.mvp) params.set('mvp', 'true')
  for (const k of ['race', 'element', 'size'] as const) if (search[k]) params.set(k, search[k]!)
  const res = useDb<Schemas['MonsterPage']>(['monsters', realm?.id, params.toString()], realm ? `/realms/${realm.id}/monsters?${params}` : null)
  const data = res.data

  // Nothing chosen shows the field's name ("Race"), short enough for three pickers side by side on a phone.
  const filter = (key: 'race' | 'element' | 'size', list: readonly string[]) => (
    <select aria-label={t(`db.${key}`)} className={`${selectClass} w-full min-w-0 sm:w-36`} value={search[key] ?? ''} onChange={(e) => set({ [key]: e.target.value || undefined })}>
      <option value="">{t(`db.${key}`)}</option>
      {list.map((v) => (
        <option key={v} value={v}>
          {t(`db.${key}s.${v}`)}
        </option>
      ))}
    </select>
  )

  return (
    <Page title={realm ? `${t('db.title')} · ${realm.name}` : t('db.title')}>
      <DbToolbar section="monsters" q={search.q ?? ''} onQuery={(v) => set({ q: v || undefined })}>
        <div className="grid w-full grid-cols-3 items-center gap-2 sm:flex sm:w-auto sm:gap-3">
          {filter('race', RACES)}
          {filter('element', ELEMENTS)}
          {filter('size', SIZES)}
          <div className="col-span-3 inline-flex min-h-11 items-center gap-2 text-sm">
            <Switch checked={!!search.mvp} onChange={(v) => set({ mvp: v || undefined })} labelledBy="mvp-only" />
            <span id="mvp-only" onClick={() => set({ mvp: !search.mvp || undefined })}>
              {t('db.mvpOnly')}
            </span>
          </div>
        </div>
      </DbToolbar>
      <Card className="overflow-hidden py-0">
        <CardContent className="p-0">
          {res.isError ? (
            <div className="p-6"><FormError error={res.error} /></div>
          ) : !data ? (
            <Loading rows={8} />
          ) : data.entries.length === 0 ? (
            <p className="p-6 text-sm text-muted-foreground">{t('db.noMonsters')}</p>
          ) : (
            <table className="w-full text-sm">
              <thead className="text-muted-foreground">
                <tr className="border-b">
                  <th className={th}>{t('db.name')}</th>
                  <th className={`${th} text-right`}>{t('db.level')}</th>
                  <th className={`${th} hidden text-right sm:table-cell`}>{t('db.hp')}</th>
                  <th className={`${th} hidden md:table-cell`}>{t('db.properties')}</th>
                  <th className={`${th} hidden text-right lg:table-cell`}>{t('db.exp')}</th>
                </tr>
              </thead>
              <tbody>
                {data.entries.map((m) => (
                  <tr key={m.id} className="border-b last:border-0 [&>td]:align-middle">
                    <td className="p-0">
                      <Link
                        to="/database/monsters/$id"
                        params={{ id: String(m.id) }}
                        className="flex min-h-11 items-center gap-3 px-4 py-2 font-medium outline-none hover:text-accent-ink focus-visible:bg-muted"
                      >
                        <MobPicture id={m.id} />
                        {m.name}
                        {m.mvp && <Crown aria-label="MVP" className="size-4 shrink-0 text-rank-gold" />}
                      </Link>
                    </td>
                    <td className={`${td} text-right tabular-nums`}>{m.level}</td>
                    <td className={`${td} hidden text-right tabular-nums sm:table-cell`}>{f.num(m.hp)}</td>
                    <td className={`${td} hidden text-muted-foreground md:table-cell`}>
                      {t(`db.races.${m.race}`, { defaultValue: m.race })} · {t(`db.elements.${m.element}`, { defaultValue: m.element })} {m.element_level} · {t(`db.sizes.${m.size}`, { defaultValue: m.size })}
                    </td>
                    <td className={`${td} hidden text-right tabular-nums lg:table-cell`}>
                      {f.num(m.base_exp)} / {f.num(m.job_exp)}
                    </td>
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
