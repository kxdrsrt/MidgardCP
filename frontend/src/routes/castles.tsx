import { createFileRoute } from '@tanstack/react-router'
import { Swords } from 'lucide-react'
import { useTranslation } from 'react-i18next'
import { FormError, Page } from '@/components/form'
import { Loading } from '@/components/loading'
import { td, th } from '@/components/public/pager'
import { Card, CardContent } from '@/components/ui/card'
import { useFormat, usePaged } from '@/lib/public'
import { useRealm } from '@/lib/realm'
import type { Schemas } from '@/lib/session'
import { GuildEmblem } from '@/components/guild-emblem'

export const Route = createFileRoute('/castles')({ component: Castles })

function Castles() {
  const { t } = useTranslation()
  const realm = useRealm().realm
  const f = useFormat()
  const q = usePaged<Schemas['CastlesPage']>(['castles', realm?.id], realm ? `/realms/${realm.id}/castles` : null)
  const data = q.data
  return (
    <Page title={realm ? `${t('castles.title')} · ${realm.name}` : t('castles.title')}>
      {data?.woe && <Schedule woe={data.woe} castles={data.entries} />}
      <Card className="overflow-hidden py-0">
        <CardContent className="p-0">
          {q.isError ? (
            <div className="p-6"><FormError error={q.error} /></div>
          ) : !data ? (
            <Loading />
          ) : data.entries.length === 0 ? (
            <p className="p-6 text-sm text-muted-foreground">{t('castles.none')}</p>
          ) : (
            <table className="w-full text-sm">
              <thead className="text-muted-foreground">
                <tr className="border-b">
                  <th className={th}>{t('castles.castle')}</th>
                  <th className={`${th} hidden sm:table-cell`}>{t('castles.map')}</th>
                  <th className={th}>{t('castles.owner')}</th>
                  <th className={`${th} hidden text-right sm:table-cell`}>{t('castles.since')}</th>
                </tr>
              </thead>
              <tbody>
                {data.entries.map((c) => (
                  <tr key={c.castle_id} className="border-b last:border-0 [&>td]:align-middle">
                    <td className={`${td} font-medium`}>{c.name}</td>
                    <td className={`${td} hidden font-mono text-xs text-muted-foreground sm:table-cell`}>{c.map ?? '–'}</td>
                    <td className={td}>
                      {c.guild_name ? (
                        <span className="inline-flex items-center gap-2">
                          <GuildEmblem realm={realm!.id} guildId={c.guild_id} emblemId={c.emblem_id} />
                          {c.guild_name}
                        </span>
                      ) : (
                        <span className="text-muted-foreground">{t('castles.unowned')}</span>
                      )}
                    </td>
                    <td className={`${td} hidden text-right whitespace-nowrap text-muted-foreground tabular-nums sm:table-cell`}>
                      {c.guild_id > 0 && c.since ? (
                        <span title={new Date(c.since).toLocaleString()}>
                          {c.since_exact ? '' : '≥ '}
                          {f.since(c.since)}
                        </span>
                      ) : (
                        '–'
                      )}
                    </td>
                  </tr>
                ))}
              </tbody>
            </table>
          )}
        </CardContent>
      </Card>
      {realm && <History realm={realm.id} />}
    </Page>
  )
}

function History({ realm }: { realm: string }) {
  const { t } = useTranslation()
  const f = useFormat()
  const q = usePaged<Schemas['CastleChange'][]>(['castle-history', realm], `/realms/${realm}/castles/history?limit=30`)
  return (
    <section className="grid gap-3" aria-labelledby="castle-history">
      <h2 id="castle-history" className="text-lg font-semibold tracking-tight">{t('castles.history')}</h2>
      <Card className="overflow-hidden py-0">
        <CardContent className="p-0">
          {q.isError ? (
            <div className="p-6"><FormError error={q.error} /></div>
          ) : !q.data ? (
            <Loading rows={3} />
          ) : q.data.length === 0 ? (
            <p className="p-6 text-sm text-muted-foreground">{t('castles.noHistory')}</p>
          ) : (
            <ul className="divide-y text-sm">
              {q.data.map((h, i) => (
                <li key={i} className="flex flex-wrap items-baseline justify-between gap-x-4 gap-y-1 px-4 py-3">
                  <span>
                    {h.guild_id > 0 ? (
                      <>
                        <span className="font-medium">{h.guild_name ?? `#${h.guild_id}`}</span> {t('castles.took')} <span className="font-medium">{h.name}</span>
                      </>
                    ) : (
                      t('castles.abandoned', { castle: h.name })
                    )}
                  </span>
                  <time dateTime={h.at} title={new Date(h.at).toLocaleString()} className="text-xs text-muted-foreground tabular-nums">
                    {f.ago(h.at)}
                  </time>
                </li>
              ))}
            </ul>
          )}
        </CardContent>
      </Card>
      <p className="text-xs text-muted-foreground">{t('castles.historyNote')}</p>
    </section>
  )
}

function Schedule({ woe, castles }: { woe: Schemas['WoeView']; castles: Schemas['CastleView'][] }) {
  const { t, i18n } = useTranslation()
  const f = useFormat()
  const day = new Intl.DateTimeFormat(i18n.language, { weekday: 'long' })
  const time = new Intl.DateTimeFormat(i18n.language, { hour: '2-digit', minute: '2-digit' })
  const name = (id: number) => castles.find((c) => c.castle_id === id)?.name ?? `#${id}`
  return (
    <section className="grid gap-3" aria-labelledby="woe-schedule">
      <h2 id="woe-schedule" className="flex items-center gap-2 text-lg font-semibold tracking-tight">
        <Swords aria-hidden className="size-5" />
        {t('castles.schedule')}
      </h2>
      {woe.sessions.length === 0 ? (
        <p className="text-sm text-muted-foreground">{t('castles.noSessions')}</p>
      ) : (
        <ul className="grid gap-3 sm:grid-cols-2">
          {woe.sessions.map((s, i) => {
            const start = new Date(s.next_start)
            const end = new Date(s.next_end)
            return (
              <li key={i}>
                <Card className={s.live ? 'ring-2 ring-accent-ink/60' : i === 0 ? 'ring-1 ring-input' : undefined}>
                  <CardContent className="grid gap-1.5">
                    <div className="flex flex-wrap items-baseline justify-between gap-x-3">
                      <span className="font-semibold">{day.format(start)}</span>
                      <span className="tabular-nums">
                        {time.format(start)} – {time.format(end)}
                      </span>
                    </div>
                    <p className={`text-sm ${s.live ? 'font-medium text-accent-ink' : 'text-muted-foreground'}`}>
                      {s.live ? t('castles.liveUntil', { when: f.ago(s.next_end) }) : t('castles.startsIn', { when: f.ago(s.next_start) })}
                    </p>
                    <p className="text-xs text-muted-foreground" title={s.castle_ids.map(name).join(', ')}>
                      {t('castles.sessionCastles', { count: s.castle_ids.length })}
                    </p>
                  </CardContent>
                </Card>
              </li>
            )
          })}
        </ul>
      )}
      <p className="text-xs text-muted-foreground">{t('castles.scheduleNote', { tz: woe.timezone })}</p>
    </section>
  )
}
