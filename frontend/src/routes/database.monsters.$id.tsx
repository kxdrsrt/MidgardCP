import { Link, createFileRoute } from '@tanstack/react-router'
import { ChevronLeft, Crown, ShieldOff } from 'lucide-react'
import { useTranslation } from 'react-i18next'
import { Facts } from '@/components/database/facts'
import { Respawn } from '@/components/database/respawn'
import { FormError } from '@/components/form'
import { ItemIcon, MapPicture, MobPicture } from '@/components/item-icon'
import { Loading } from '@/components/loading'
import { td, th } from '@/components/public/pager'
import { Badge } from '@/components/ui/badge'
import { Card, CardContent } from '@/components/ui/card'
import { useDb, useDbFormat } from '@/lib/database'
import { useRealm } from '@/lib/realm'
import type { Schemas } from '@/lib/session'

export const Route = createFileRoute('/database/monsters/$id')({ component: MonsterPage })

function MonsterPage() {
  const { t } = useTranslation()
  const f = useDbFormat()
  const realm = useRealm().realm
  const { id } = Route.useParams()
  const res = useDb<Schemas['MonsterDetail']>(['monster', realm?.id, id], realm ? `/realms/${realm.id}/monsters/${id}` : null)
  const m = res.data
  const pre = m?.mode === 'pre-renewal'
  return (
    <article className="mx-auto grid w-full max-w-4xl gap-6">
      <Link to="/database/monsters" className="inline-flex min-h-11 w-fit items-center gap-1 text-sm text-muted-foreground hover:text-foreground">
        <ChevronLeft className="size-4" aria-hidden /> {t('db.monsters')}
      </Link>
      {res.isPending && <Loading rows={6} />}
      <FormError error={res.error} />
      {m && (
        <>
          <header className="flex items-end gap-5">
            <MobPicture id={m.id} box={160} className="rounded-xl bg-muted/60 p-2 ring-1 ring-inset ring-border/60" />
            <div className="grid min-w-0 gap-2">
            <h1 className="flex flex-wrap items-center gap-2 text-2xl font-semibold tracking-tight">
              {m.name}
              {m.mvp && <Crown aria-label="MVP" className="size-6 text-rank-gold" />}
            </h1>
            <p className="font-mono text-xs text-muted-foreground">
              #{m.id} · {m.aegis_name}
            </p>
            <div className="flex flex-wrap gap-1.5">
              <Badge variant="secondary">{t('db.levelN', { n: m.level })}</Badge>
              <Badge variant="outline">{t(`db.races.${m.race}`, { defaultValue: m.race })}</Badge>
              <Badge variant="outline">
                {t(`db.elements.${m.element}`, { defaultValue: m.element })} {m.element_level}
              </Badge>
              <Badge variant="outline">{t(`db.sizes.${m.size}`, { defaultValue: m.size })}</Badge>
              {m.boss && !m.mvp && <Badge variant="outline">{t('db.boss')}</Badge>}
            </div>
            </div>
          </header>

          <Card>
            <CardContent>
              <Facts
                rows={[
                  [t('db.hp'), f.num(m.hp)],
                  [t('db.sp'), f.num(m.sp)],
                  [t('db.baseExp'), f.num(m.base_exp)],
                  [t('db.jobExp'), f.num(m.job_exp)],
                  [t('db.mvpExp'), m.mvp_exp > 0 && f.num(m.mvp_exp)],
                  [pre ? t('db.attack') : t('db.atk'), pre ? `${f.num(m.attack)}–${f.num(m.attack2)}` : f.num(m.attack)],
                  [t('db.matk'), !pre && f.num(m.attack2)],
                  [t('db.defMdef'), `${m.defense} / ${m.magic_defense}`],
                  [t('db.stats'), ['STR', 'AGI', 'VIT', 'INT', 'DEX', 'LUK'].map((s, i) => `${s} ${m.stats[i]}`).join(' · ')],
                  [t('db.attackRange'), m.attack_range],
                  [t('db.walkSpeed'), t('db.ms', { n: m.walk_speed })],
                  [t('db.attackDelay'), t('db.ms', { n: m.attack_delay })],
                  [t('db.modes'), m.modes.length > 0 && m.modes.join(', ')],
                ]}
              />
            </CardContent>
          </Card>

          {m.spawns.length > 0 && <Spawns spawns={m.spawns} />}

          <Drops title={t('db.drops')} drops={m.drops} />
          {m.mvp_drops.length > 0 && <Drops title={t('db.mvpRewards')} drops={m.mvp_drops} icon />}
          <p className="-mt-3 text-xs text-muted-foreground">{t('db.rateNote')}</p>
        </>
      )}
    </article>
  )
}

function Drops({ title, drops, icon }: { title: string; drops: Schemas['MonsterDrop'][]; icon?: boolean }) {
  const { t } = useTranslation()
  const f = useDbFormat()
  const id = icon ? 'mvp-drops' : 'drops'
  return (
    <section className="grid gap-3" aria-labelledby={id}>
      <h2 id={id} className="flex items-center gap-2 text-lg font-semibold tracking-tight">
        {icon && <Crown aria-hidden className="size-5 text-rank-gold" />}
        {title}
      </h2>
      <Card className="overflow-hidden py-0">
        <CardContent className="p-0">
          {drops.length === 0 ? (
            <p className="p-6 text-sm text-muted-foreground">{t('db.noDrops')}</p>
          ) : (
            <table className="w-full text-sm">
              <thead className="text-muted-foreground">
                <tr className="border-b">
                  <th className={th}>{t('db.item')}</th>
                  <th className={`${th} text-right`}>{t('db.chance')}</th>
                </tr>
              </thead>
              <tbody>
                {drops.map((d, i) => (
                  <tr key={`${d.item_id}-${i}`} className="border-b last:border-0 [&>td]:align-middle">
                    <td className="p-0">
                      <Link
                        to="/database/items/$id"
                        params={{ id: String(d.item_id) }}
                        className="flex min-h-11 items-center gap-3 px-4 py-2 font-medium outline-none hover:text-accent-ink focus-visible:bg-muted"
                      >
                        <ItemIcon id={d.item_id} />
                        <span className="min-w-0">
                          {d.name}
                          {d.slots > 0 && <span className="text-muted-foreground"> [{d.slots}]</span>}
                        </span>
                        {d.steal_protected && (
                          <span title={t('db.stealProtected')} className="inline-flex">
                            <ShieldOff aria-label={t('db.stealProtected')} className="size-4 shrink-0 text-muted-foreground" />
                          </span>
                        )}
                      </Link>
                    </td>
                    <td className={`${td} text-right font-medium tabular-nums`}>{f.rate(d.rate)}</td>
                  </tr>
                ))}
              </tbody>
            </table>
          )}
        </CardContent>
      </Card>
    </section>
  )
}

function Spawns({ spawns }: { spawns: Schemas['MonsterSpawn'][] }) {
  const { t } = useTranslation()
  const f = useDbFormat()
  return (
    <section className="grid gap-3" aria-labelledby="spawns">
      <h2 id="spawns" className="text-lg font-semibold tracking-tight">{t('db.spawns')}</h2>
      <Card className="overflow-hidden py-0">
        <CardContent className="p-0">
          <table className="w-full text-sm">
            <thead className="text-muted-foreground">
              <tr className="border-b">
                <th className={th}>{t('db.map')}</th>
                <th className={`${th} text-right`}>{t('db.amount')}</th>
                <th className={`${th} text-right`}>{t('db.respawn')}</th>
              </tr>
            </thead>
            <tbody>
              {spawns.map((s, i) => (
                <tr key={i} className="border-b last:border-0 [&>td]:align-middle">
                  <td className="p-0">
                    <Link
                      to="/database/maps/$map"
                      params={{ map: s.map }}
                      className="flex min-h-11 items-center gap-3 px-4 py-2 font-mono font-medium outline-none hover:text-accent-ink focus-visible:bg-muted"
                    >
                      <MapPicture name={s.map} className="size-8" />
                      {s.map}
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
  )
}
