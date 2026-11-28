import { Link, createFileRoute } from '@tanstack/react-router'
import { ChevronLeft, Crown } from 'lucide-react'
import { useTranslation } from 'react-i18next'
import { ClientText } from '@/components/database/client-text'
import { FoundIn, GroupContents } from '@/components/database/group-contents'
import { Facts } from '@/components/database/facts'
import { FormError } from '@/components/form'
import { ItemPicture, MobPicture } from '@/components/item-icon'
import { Loading } from '@/components/loading'
import { td, th } from '@/components/public/pager'
import { Badge } from '@/components/ui/badge'
import { Card, CardContent } from '@/components/ui/card'
import { itemTypeKey, useDb, useDbFormat } from '@/lib/database'
import { useRealm } from '@/lib/realm'
import type { Schemas } from '@/lib/session'

export const Route = createFileRoute('/database/items/$id')({ component: ItemPage })

function jobsText(jobs: Record<string, boolean>, all: string, except: string) {
  const on = Object.entries(jobs).filter(([, v]) => v).map(([k]) => k)
  const off = Object.entries(jobs).filter(([, v]) => !v).map(([k]) => k)
  if (jobs.All) return off.length ? `${all} ${except} ${off.join(', ')}` : all
  return on.join(', ')
}

function ItemPage() {
  const { t } = useTranslation()
  const f = useDbFormat()
  const realm = useRealm().realm
  const { id } = Route.useParams()
  const res = useDb<Schemas['ItemDetail']>(['item', realm?.id, id], realm ? `/realms/${realm.id}/items/${id}` : null)
  const i = res.data
  return (
    <article className="mx-auto grid w-full max-w-4xl gap-6">
      <Link to="/database/items" className="inline-flex min-h-11 w-fit items-center gap-1 text-sm text-muted-foreground hover:text-foreground">
        <ChevronLeft className="size-4" aria-hidden /> {t('db.items')}
      </Link>
      {res.isPending && <Loading rows={6} />}
      <FormError error={res.error} />
      {i && (
        <>
          <header className="flex items-start gap-5">
            <div className="rounded-xl bg-muted/60 p-2 ring-1 ring-inset ring-border/60">
              <ItemPicture id={i.id} />
            </div>
            <div className="grid min-w-0 gap-2 pt-1">
              <h1 className="text-2xl font-semibold tracking-tight [overflow-wrap:anywhere]">
                {i.name}
                {i.slots > 0 && <span className="text-muted-foreground"> [{i.slots}]</span>}
              </h1>
              <p className="font-mono text-xs text-muted-foreground">
                #{i.id} · {i.aegis_name}
              </p>
              <div className="flex flex-wrap gap-1.5">
                <Badge variant="secondary">{t(`db.itemType.${itemTypeKey(i.type)}`, { defaultValue: i.type })}</Badge>
                {i.sub_type && <Badge variant="outline">{i.sub_type}</Badge>}
                {i.refineable && <Badge variant="outline">{t('db.refineable')}</Badge>}
              </div>
            </div>
          </header>

          {i.description.length > 0 && (
            <Card>
              <CardContent>
                <ClientText lines={i.description} />
              </CardContent>
            </Card>
          )}

          <Card>
            <CardContent>
              <Facts
                rows={[
                  [t('db.weight'), f.weight(i.weight)],
                  [t('db.buy'), i.buy > 0 && `${f.num(i.buy)} z`],
                  [t('db.sell'), i.sell > 0 && `${f.num(i.sell)} z`],
                  [t('db.attack'), i.attack],
                  [t('db.magicAttack'), i.magic_attack],
                  [t('db.defense'), i.defense],
                  [t('db.range'), i.range],
                  [t('db.weaponLevel'), i.weapon_level],
                  [t('db.armorLevel'), i.armor_level],
                  [t('db.equipLevel'), i.equip_level_min != null && (i.equip_level_max ? `${i.equip_level_min}–${i.equip_level_max}` : i.equip_level_min)],
                  [t('db.locations'), i.locations.map((l) => l.replaceAll('_', ' ')).join(', ')],
                  [t('db.jobs'), jobsText(i.jobs, t('db.allJobs'), t('db.except'))],
                  [t('db.gender'), i.gender && i.gender !== 'Both' && i.gender],
                ]}
              />
            </CardContent>
          </Card>

          {i.contents.some((g) => g.subgroups.length > 0) && <GroupContents groups={i.contents} />}

          <section className="grid gap-3" aria-labelledby="dropped-by">
            <h2 id="dropped-by" className="text-lg font-semibold tracking-tight">{t('db.droppedBy')}</h2>
            <Card className="overflow-hidden py-0">
              <CardContent className="p-0">
                {i.dropped_by.length === 0 ? (
                  <p className="p-6 text-sm text-muted-foreground">{t('db.noDroppers')}</p>
                ) : (
                  <table className="w-full text-sm">
                    <thead className="text-muted-foreground">
                      <tr className="border-b">
                        <th className={th}>{t('db.monster')}</th>
                        <th className={`${th} text-right`}>{t('db.level')}</th>
                        <th className={`${th} text-right`}>{t('db.chance')}</th>
                      </tr>
                    </thead>
                    <tbody>
                      {i.dropped_by.map((m) => (
                        <tr key={`${m.mob_id}-${m.mvp}`} className="border-b last:border-0 [&>td]:align-middle">
                          <td className="p-0">
                            <Link
                              to="/database/monsters/$id"
                              params={{ id: String(m.mob_id) }}
                              className="flex min-h-11 items-center gap-3 px-4 py-2 font-medium outline-none hover:text-accent-ink focus-visible:bg-muted"
                            >
                              <MobPicture id={m.mob_id} />
                              {m.name}
                              {m.mvp && (
                                <Badge variant="outline" className="gap-1">
                                  <Crown aria-hidden /> {t('db.mvpReward')}
                                </Badge>
                              )}
                            </Link>
                          </td>
                          <td className={`${td} text-right tabular-nums`}>{m.level}</td>
                          <td className={`${td} text-right font-medium tabular-nums`}>{f.rate(m.rate)}</td>
                        </tr>
                      ))}
                    </tbody>
                  </table>
                )}
              </CardContent>
            </Card>
            <p className="text-xs text-muted-foreground">{t('db.rateNote')}</p>
          </section>

          {i.found_in.length > 0 && <FoundIn boxes={i.found_in} />}
        </>
      )}
    </article>
  )
}
