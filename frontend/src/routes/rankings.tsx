import { Link, createFileRoute, useNavigate } from '@tanstack/react-router'
import { useTranslation } from 'react-i18next'
import { FormError, Page } from '@/components/form'
import { Loading } from '@/components/loading'
import { PAGE, Pager, Rank, td, th } from '@/components/public/pager'
import { Segmented } from '@/components/ui/segmented'
import { Card, CardContent } from '@/components/ui/card'
import { useClasses, useFormat, usePaged } from '@/lib/public'
import { useRealm } from '@/lib/realm'
import type { Schemas } from '@/lib/session'
import { GuildEmblem } from '@/components/guild-emblem'
import { WoePanel } from '@/components/public/woe-panel'

const KINDS = ['base', 'job', 'zeny', 'pvp', 'mvp', 'guilds', 'woe'] as const
type Kind = (typeof KINDS)[number]

interface Search {
  kind?: Kind
  class?: number
  offset?: number
}

export const Route = createFileRoute('/rankings')({
  validateSearch: (s: Record<string, unknown>): Search => ({
    kind: KINDS.includes(s.kind as Kind) ? (s.kind as Kind) : undefined,
    class: typeof s.class === 'number' ? s.class : undefined,
    offset: typeof s.offset === 'number' && s.offset > 0 ? s.offset : undefined,
  }),
  component: Rankings,
})

function Rankings() {
  const { t } = useTranslation()
  const realm = useRealm().realm
  const search = Route.useSearch()
  const navigate = useNavigate({ from: '/rankings' })
  const kind = search.kind ?? 'base'
  const offset = search.offset ?? 0
  const set = (s: Search) => navigate({ search: (old) => ({ ...old, offset: undefined, ...s }) })
  const classes = useClasses().data ?? []

  return (
    <Page title={realm ? `${t('rankings.title')} · ${realm.name}` : t('rankings.title')}>
      <div className="flex flex-wrap items-center gap-3">
        <Segmented
          label={t('rankings.title')}
          value={kind}
          onChange={(k) => set({ kind: k })}
          options={KINDS.map((k) => ({ value: k, label: t(`rankings.kind.${k}`) }))}
        />
        {kind !== 'guilds' && kind !== 'woe' && (
          <select
            aria-label={t('rankings.class')}
            className="h-9 w-full rounded-md border border-input bg-transparent px-2.5 text-sm outline-none focus-visible:ring-[3px] focus-visible:ring-ring/50 sm:ml-auto sm:w-56"
            value={search.class ?? ''}
            onChange={(e) => set({ class: e.target.value === '' ? undefined : Number(e.target.value) })}
          >
            <option value="">{t('rankings.allClasses')}</option>
            {classes.map((c) => (
              <option key={c.id} value={c.id}>
                {c.name}
              </option>
            ))}
          </select>
        )}
      </div>
      {kind === 'woe' ? (
        <WoePanel />
      ) : (
        realm && (kind === 'guilds' ? <Guilds realm={realm.id} offset={offset} /> : <Chars realm={realm.id} kind={kind} cls={search.class} offset={offset} />)
      )}
    </Page>
  )
}

function Footer({ total, offset, computedAt }: { total: number; offset: number; computedAt: string }) {
  const { t } = useTranslation()
  const f = useFormat()
  const navigate = useNavigate({ from: '/rankings' })
  return (
    <>
      <Pager offset={offset} total={total} onChange={(o) => navigate({ search: (old) => ({ ...old, offset: o || undefined }) })} />
      <p className="text-xs text-muted-foreground">{t('rankings.updated', { when: f.ago(computedAt) })}</p>
    </>
  )
}

function Chars({ realm, kind, cls, offset }: { realm: string; kind: Exclude<Kind, 'guilds' | 'woe'>; cls?: number; offset: number }) {
  const { t } = useTranslation()
  const f = useFormat()
  const q = usePaged<Schemas['CharRankingPage']>(
    ['ranking', realm, kind, cls, offset],
    `/realms/${realm}/rankings/${kind}?offset=${offset}&limit=${PAGE}${cls != null ? `&class=${cls}` : ''}`,
  )
  const data = q.data
  const valueLabel = kind === 'zeny' ? t('rankings.zeny') : kind === 'pvp' ? t('rankings.kills') : kind === 'mvp' ? t('rankings.mvps') : null
  return (
    <>
      <Card className="overflow-hidden py-0">
        <CardContent className="p-0">
          {q.isError ? (
            <div className="p-6"><FormError error={q.error} /></div>
          ) : !data ? (
            <Loading />
          ) : !data.available ? (
            <p className="p-6 text-sm text-muted-foreground">{t(`rankings.unavailable_${kind}`)}</p>
          ) : data.entries.length === 0 ? (
            <p className="p-6 text-sm text-muted-foreground">{t(kind === 'pvp' ? 'rankings.emptyPvp' : 'rankings.empty')}</p>
          ) : (
            <table className="w-full text-sm">
              <thead className="text-muted-foreground">
                <tr className="border-b">
                  <th className={`${th} w-12`}>#</th>
                  <th className={th}>{t('rankings.name')}</th>
                  <th className={`${th} hidden sm:table-cell`}>{t('rankings.class')}</th>
                  <th className={`${th} text-right`}>{t('rankings.level')}</th>
                  {valueLabel && <th className={`${th} text-right`}>{valueLabel}</th>}
                  {kind === 'pvp' && <th className={`${th} hidden text-right sm:table-cell`}>{t('rankings.deaths')}</th>}
                  <th className={`${th} hidden md:table-cell`}>{t('rankings.guild')}</th>
                </tr>
              </thead>
              <tbody>
                {data.entries.map((c) => (
                  <tr key={c.rank} className="border-b last:border-0">
                    <td className={td}><Rank rank={c.rank} /></td>
                    <td className={`${td} font-medium`}>
                      {c.profile ? (
                        <Link to="/c/$realm/$name" params={{ realm, name: c.name }} className="underline-offset-4 hover:text-accent-ink hover:underline">
                          {c.name}
                        </Link>
                      ) : (
                        c.name
                      )}
                    </td>
                    <td className={`${td} hidden sm:table-cell`}>{c.class_name}</td>
                    <td className={`${td} text-right tabular-nums`}>{c.base_level} / {c.job_level}</td>
                    {valueLabel && <td className={`${td} text-right tabular-nums`}>{f.num(c.value)}</td>}
                    {kind === 'pvp' && <td className={`${td} hidden text-right tabular-nums sm:table-cell`}>{f.num(c.deaths)}</td>}
                    <td className={`${td} hidden text-muted-foreground md:table-cell`}>{c.guild ?? '–'}</td>
                  </tr>
                ))}
              </tbody>
            </table>
          )}
        </CardContent>
      </Card>
      {data && <Footer total={data.total} offset={offset} computedAt={data.computed_at} />}
    </>
  )
}

function Guilds({ realm, offset }: { realm: string; offset: number }) {
  const { t } = useTranslation()
  const f = useFormat()
  const q = usePaged<Schemas['GuildRankingPage']>(['guild-ranking', realm, offset], `/realms/${realm}/guilds/ranking?offset=${offset}&limit=${PAGE}`)
  const data = q.data
  return (
    <>
      <Card className="overflow-hidden py-0">
        <CardContent className="p-0">
          {q.isError ? (
            <div className="p-6"><FormError error={q.error} /></div>
          ) : !data ? (
            <Loading />
          ) : data.entries.length === 0 ? (
            <p className="p-6 text-sm text-muted-foreground">{t('rankings.empty')}</p>
          ) : (
            <table className="w-full text-sm">
              <thead className="text-muted-foreground">
                <tr className="border-b">
                  <th className={`${th} w-12`}>#</th>
                  <th className={th}>{t('rankings.guild')}</th>
                  <th className={`${th} text-right`}>{t('rankings.level')}</th>
                  <th className={`${th} text-right`}>{t('rankings.members')}</th>
                  <th className={`${th} text-right`}>{t('rankings.castles')}</th>
                  <th className={`${th} hidden text-right sm:table-cell`}>{t('rankings.avgLevel')}</th>
                  <th className={`${th} hidden md:table-cell`}>{t('rankings.master')}</th>
                </tr>
              </thead>
              <tbody>
                {data.entries.map((g) => (
                  <tr key={g.guild_id} className="border-b last:border-0 [&>td]:align-middle">
                    <td className={td}><Rank rank={g.rank} /></td>
                    <td className={`${td} font-medium`}>
                      <span className="inline-flex items-center gap-2">
                        <GuildEmblem realm={realm} guildId={g.guild_id} emblemId={g.emblem_id} />
                        {g.name}
                      </span>
                    </td>
                    <td className={`${td} text-right tabular-nums`}>{g.level}</td>
                    <td className={`${td} text-right tabular-nums`}>{g.members}</td>
                    <td className={`${td} text-right tabular-nums`}>{g.castles}</td>
                    <td className={`${td} hidden text-right tabular-nums sm:table-cell`}>{f.num(g.average_level)}</td>
                    <td className={`${td} hidden text-muted-foreground md:table-cell`}>{g.master}</td>
                  </tr>
                ))}
              </tbody>
            </table>
          )}
        </CardContent>
      </Card>
      {data && <Footer total={data.total} offset={offset} computedAt={data.computed_at} />}
    </>
  )
}
