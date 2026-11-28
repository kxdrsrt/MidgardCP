import { Link, createFileRoute } from '@tanstack/react-router'
import { ChevronLeft, Crown } from 'lucide-react'
import { useTranslation } from 'react-i18next'
import { Respawn } from '@/components/database/respawn'
import { FormError } from '@/components/form'
import { MapPicture, MobPicture } from '@/components/item-icon'
import { Loading } from '@/components/loading'
import { td, th } from '@/components/public/pager'
import { Card, CardContent } from '@/components/ui/card'
import { useDb, useDbFormat } from '@/lib/database'
import { useRealm } from '@/lib/realm'
import type { Schemas } from '@/lib/session'

export const Route = createFileRoute('/database/maps/$map')({ component: MapPage })

function MapPage() {
  const { t } = useTranslation()
  const f = useDbFormat()
  const realm = useRealm().realm
  const { map } = Route.useParams()
  const res = useDb<Schemas['MapDetail']>(['map', realm?.id, map], realm ? `/realms/${realm.id}/maps/${encodeURIComponent(map)}` : null)
  const m = res.data
  return (
    <article className="mx-auto grid w-full max-w-4xl gap-6">
      <Link to="/database/maps" className="inline-flex min-h-11 w-fit items-center gap-1 text-sm text-muted-foreground hover:text-foreground">
        <ChevronLeft className="size-4" aria-hidden /> {t('db.maps')}
      </Link>
      {res.isPending && <Loading rows={6} />}
      <FormError error={res.error} />
      {m && (
        <>
          <header className="grid gap-4 sm:grid-cols-[minmax(0,16rem)_1fr] sm:items-end">
            <MapPicture name={m.name} className="w-full max-w-64" />
            <div className="grid gap-1">
              <h1 className="font-mono text-2xl font-semibold tracking-tight">{m.name}</h1>
              <p className="text-sm text-muted-foreground">
                {m.monsters > 0 ? t('db.mapMonsters', { count: m.monsters, kinds: m.spawns.length, n: f.num(m.monsters) }) : t('db.noMonstersHere')}
              </p>
            </div>
          </header>
          {m.spawns.length > 0 && (
            <section className="grid gap-3" aria-labelledby="map-spawns">
              <h2 id="map-spawns" className="text-lg font-semibold tracking-tight">{t('db.monsters')}</h2>
              <Card className="overflow-hidden py-0">
                <CardContent className="p-0">
                  <table className="w-full text-sm">
                    <thead className="text-muted-foreground">
                      <tr className="border-b">
                        <th className={th}>{t('db.monster')}</th>
                        <th className={`${th} text-right`}>{t('db.amount')}</th>
                        <th className={`${th} text-right`}>{t('db.respawn')}</th>
                      </tr>
                    </thead>
                    <tbody>
                      {m.spawns.map((s, i) => (
                        <tr key={i} className="border-b last:border-0 [&>td]:align-middle">
                          <td className="p-0">
                            <Link
                              to="/database/monsters/$id"
                              params={{ id: String(s.mob_id) }}
                              className="flex min-h-11 items-center gap-3 px-4 py-2 font-medium outline-none hover:text-accent-ink focus-visible:bg-muted"
                            >
                              <MobPicture id={s.mob_id} />
                              {s.name}
                              <span className="text-xs font-normal text-muted-foreground tabular-nums">{t('db.levelN', { n: s.level })}</span>
                              {s.mvp && <Crown aria-label="MVP" className="size-4 shrink-0 text-rank-gold" />}
                            </Link>
                          </td>
                          <td className={`${td} text-right tabular-nums`}>{f.num(s.amount)}</td>
                          <td className={`${td} text-right whitespace-nowrap tabular-nums`}>
                            <Respawn delay={s.delay_ms} variance={s.variance_ms} />
                          </td>
                        </tr>
                      ))}
                    </tbody>
                  </table>
                </CardContent>
              </Card>
            </section>
          )}
        </>
      )}
    </article>
  )
}
