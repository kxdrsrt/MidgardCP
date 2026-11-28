import { CharacterPicture } from '@/components/character-picture'
import { useQuery, useQueryClient } from '@tanstack/react-query'
import { ArrowUpDown, CornerDownRight, ExternalLink, MapPin, Shirt } from 'lucide-react'
import { Link, createFileRoute } from '@tanstack/react-router'
import { useState } from 'react'
import { useTranslation } from 'react-i18next'
import { FormError, Notice, Page } from '@/components/form'
import { Loading } from '@/components/loading'
import { td, th } from '@/components/public/pager'
import { Badge } from '@/components/ui/badge'
import { Button } from '@/components/ui/button'
import { Card, CardContent, CardHeader, CardTitle } from '@/components/ui/card'
import { EquipmentList } from '@/components/equipment-list'
import { Switch } from '@/components/ui/switch'
import { api, post } from '@/lib/api'
import { useFormat } from '@/lib/public'
import { useRealm } from '@/lib/realm'
import type { Schemas } from '@/lib/session'

type Char = Schemas['CharView']

export const Route = createFileRoute('/me/characters')({
  validateSearch: (s: Record<string, unknown>): { id?: number } => ({ id: typeof s.id === 'number' ? s.id : undefined }),
  component: Characters,
})

function Characters() {
  const { t } = useTranslation()
  const realm = useRealm().realm
  const selected = Route.useSearch().id
  const list = useQuery({
    queryKey: ['characters', realm?.id],
    queryFn: () => api<Char[]>(`/me/realms/${realm!.id}/characters`),
    enabled: !!realm,
  })
  const chars = list.data ?? []
  return (
    <Page title={realm ? `${t('chars.title')} · ${realm.name}` : t('chars.title')}>
      {list.isError && <FormError error={list.error} />}
      {list.isSuccess && chars.length === 0 && (
        <Notice>
          {t('chars.none')}{' '}
          <Link to="/me/accounts" className="underline underline-offset-4">
            {t('nav.gameAccounts')}
          </Link>
        </Notice>
      )}
      {chars.length > 0 && realm && <CharTable realm={realm.id} chars={chars} selected={selected} />}
      {realm && selected != null && <Detail realm={realm.id} id={selected} />}
    </Page>
  )
}

function CharTable({ realm, chars, selected }: { realm: string; chars: Char[]; selected?: number }) {
  const { t } = useTranslation()
  const f = useFormat()
  const qc = useQueryClient()
  const [swap, setSwap] = useState<number | null>(null)
  const [error, setError] = useState<unknown>(null)
  async function swapWith(other: number) {
    setError(null)
    try {
      await post(`/me/realms/${realm}/characters/swap-slots`, { a: swap, b: other })
      await qc.invalidateQueries({ queryKey: ['characters', realm] })
    } catch (e) {
      setError(e)
    } finally {
      setSwap(null)
    }
  }
  const swapping = chars.find((c) => c.char_id === swap)
  return (
    <>
      {swapping && <Notice>{t('chars.swapHint', { name: swapping.name })}</Notice>}
      <FormError error={error} />
      <Card className="overflow-hidden py-0">
        <CardContent className="p-0">
          <table className="w-full text-sm">
            <thead className="text-muted-foreground">
              <tr className="border-b">
                <th className={`${th} w-12`}>{t('chars.slot')}</th>
                <th className={th}>{t('rankings.name')}</th>
                <th className={`${th} hidden sm:table-cell`}>{t('rankings.class')}</th>
                <th className={`${th} text-right`}>{t('rankings.level')}</th>
                <th className={`${th} hidden text-right md:table-cell`}>{t('rankings.zeny')}</th>
                <th className={`${th} hidden md:table-cell`}>{t('games.userid')}</th>
                <th className={th} />
              </tr>
            </thead>
            <tbody>
              {chars.map((c) => (
                <tr key={c.char_id} className={`border-b last:border-0 ${c.char_id === selected ? 'bg-muted/40' : ''}`}>
                  <td className={`${td} tabular-nums text-muted-foreground`}>{c.slot + 1}</td>
                  <td className={`${td} font-medium`}>
                    <Link to="/me/characters" search={{ id: c.char_id }} className="hover:underline">
                      {c.name}
                    </Link>
                    {c.online && <Badge className="ml-2 bg-success text-background">{t('games.online')}</Badge>}
                    {c.deleting && <Badge variant="destructive" className="ml-2">{t('chars.deleting')}</Badge>}
                  </td>
                  <td className={`${td} hidden sm:table-cell`}>{c.class_name}</td>
                  <td className={`${td} text-right tabular-nums`}>{c.base_level} / {c.job_level}</td>
                  <td className={`${td} hidden text-right tabular-nums md:table-cell`}>{f.num(c.zeny)}</td>
                  <td className={`${td} hidden text-muted-foreground md:table-cell`}>{c.userid}</td>
                  <td className={`${td} text-right`}>
                    {swap == null ? (
                      <Button size="sm" variant="ghost" disabled={c.online} onClick={() => setSwap(c.char_id)}>
                        <ArrowUpDown /> {t('chars.swap')}
                      </Button>
                    ) : swap === c.char_id ? (
                      <Button size="sm" variant="ghost" onClick={() => setSwap(null)}>
                        {t('common.cancel')}
                      </Button>
                    ) : (
                      swapping?.account_id === c.account_id && (
                        <Button size="sm" variant="outline" disabled={c.online} onClick={() => swapWith(c.char_id)}>
                          <CornerDownRight /> {t('chars.swapHere')}
                        </Button>
                      )
                    )}
                  </td>
                </tr>
              ))}
            </tbody>
          </table>
        </CardContent>
      </Card>
    </>
  )
}

function Detail({ realm, id }: { realm: string; id: number }) {
  const { t } = useTranslation()
  const f = useFormat()
  const qc = useQueryClient()
  const q = useQuery({
    queryKey: ['character', realm, id],
    queryFn: () => api<Schemas['CharDetailView']>(`/me/realms/${realm}/characters/${id}`),
  })
  const [msg, setMsg] = useState<string | null>(null)
  const [error, setError] = useState<unknown>(null)
  async function fix(action: 'reset_position' | 'reset_look') {
    setMsg(null)
    setError(null)
    try {
      await post(`/me/realms/${realm}/characters/${id}/fix`, { action })
      setMsg(t(`chars.done_${action}`))
      await qc.invalidateQueries({ queryKey: ['character', realm, id] })
      await qc.invalidateQueries({ queryKey: ['characters', realm] })
    } catch (e) {
      setError(e)
    }
  }
  if (q.isError) return <FormError error={q.error} />
  const c = q.data
  if (!c) return <Loading rows={4} />
  const stats = ['str', 'agi', 'vit', 'int', 'dex', 'luk'] as const
  return (
    <div className="grid gap-6 md:grid-cols-2">
      <Card>
        <CardHeader>
          <CardTitle>
            {c.name} <span className="text-sm font-normal text-muted-foreground">· {c.class_name}</span>
          </CardTitle>
        </CardHeader>
        <CardContent className="grid gap-4 text-sm">
          <CharacterPicture src={`/api/v1/me/realms/${realm}/characters/${id}/look?t=${q.dataUpdatedAt}`} alt={t('chars.picture', { name: c.name })} className="justify-self-center" turnable />
          <dl className="grid grid-cols-3 gap-3">
            {stats.map((s) => (
              <div key={s}>
                <dt className="text-xs uppercase text-muted-foreground">{s}</dt>
                <dd className="tabular-nums">{c.stats[s]}</dd>
              </div>
            ))}
          </dl>
          <dl className="grid grid-cols-2 gap-3">
            <div><dt className="text-muted-foreground">HP / SP</dt><dd className="tabular-nums">{f.num(c.stats.max_hp)} / {f.num(c.stats.max_sp)}</dd></div>
            <div><dt className="text-muted-foreground">{t('chars.points')}</dt><dd className="tabular-nums">{c.stats.status_point} / {c.stats.skill_point}</dd></div>
            <div><dt className="text-muted-foreground">{t('chars.position')}</dt><dd className="font-mono text-xs">{c.last_map}</dd></div>
            <div><dt className="text-muted-foreground">{t('chars.savePoint')}</dt><dd className="font-mono text-xs">{c.save_map || '–'}</dd></div>
            <div><dt className="text-muted-foreground">{t('rankings.guild')}</dt><dd>{c.guild ?? '–'}</dd></div>
            <div><dt className="text-muted-foreground">Zeny</dt><dd className="tabular-nums">{f.num(c.zeny)}</dd></div>
          </dl>
          <div className="grid gap-2 border-t pt-4">
            <p className="text-muted-foreground">{c.online ? t('chars.fixOnline') : t('chars.fixHint')}</p>
            <div className="flex flex-wrap gap-2">
              <Button size="sm" variant="outline" disabled={c.online} onClick={() => fix('reset_position')}>
                <MapPin /> {t('chars.resetPosition')}
              </Button>
              <Button size="sm" variant="outline" disabled={c.online} onClick={() => fix('reset_look')}>
                <Shirt /> {t('chars.resetLook')}
              </Button>
            </div>
            {msg && <Notice>{msg}</Notice>}
            <FormError error={error} />
          </div>
        </CardContent>
      </Card>
      <Card>
        <CardHeader><CardTitle className="text-base">{t('chars.equipment')}</CardTitle></CardHeader>
        <CardContent className="grid gap-2 text-sm">
          <EquipmentList items={c.equipment} />
        </CardContent>
      </Card>
      <ProfileCard realm={realm} id={id} name={c.name} />
    </div>
  )
}

/** Who may see this character: off by default; equipment only together with the profile. Saves on every switch. */
function ProfileCard({ realm, id, name }: { realm: string; id: number; name: string }) {
  const { t } = useTranslation()
  const qc = useQueryClient()
  const key = ['privacy', realm, id]
  const q = useQuery({ queryKey: key, queryFn: () => api<Schemas['PrivacyView']>(`/me/realms/${realm}/characters/${id}/privacy`) })
  const [error, setError] = useState<unknown>(null)
  const p = q.data
  async function set(next: Schemas['PrivacyView']) {
    setError(null)
    qc.setQueryData(key, next)
    try {
      await api(`/me/realms/${realm}/characters/${id}/privacy`, { method: 'PUT', body: next })
    } catch (e) {
      setError(e)
      await qc.invalidateQueries({ queryKey: key })
    }
  }
  return (
    <Card className="md:col-span-2">
      <CardHeader><CardTitle className="text-base">{t('profile.title')}</CardTitle></CardHeader>
      <CardContent className="grid gap-4 text-sm">
        {!p ? (
          <Loading rows={2} />
        ) : (
          <>
            <div className="flex items-start justify-between gap-4">
              <div className="grid gap-0.5">
                <span id={`pub-${id}`} className="font-medium">{t('profile.public')}</span>
                <span id={`pub-${id}-hint`} className="text-muted-foreground">{t('profile.publicHint')}</span>
              </div>
              <Switch checked={p.public ?? false} labelledBy={`pub-${id}`} describedBy={`pub-${id}-hint`} onChange={(v) => set({ public: v, show_equipment: v && (p.show_equipment ?? false) })} />
            </div>
            <div className="flex items-start justify-between gap-4">
              <div className="grid gap-0.5">
                <span id={`eq-${id}`} className="font-medium">{t('profile.equipment')}</span>
                <span id={`eq-${id}-hint`} className="text-muted-foreground">{t('profile.equipmentHint')}</span>
              </div>
              <Switch checked={p.show_equipment ?? false} disabled={!p.public} labelledBy={`eq-${id}`} describedBy={`eq-${id}-hint`} onChange={(v) => set({ public: true, show_equipment: v })} />
            </div>
            {p.public && (
              <Link to="/c/$realm/$name" params={{ realm, name }} className="inline-flex w-fit items-center gap-1 text-accent-ink underline-offset-4 hover:underline">
                {t('profile.view')} <ExternalLink className="size-3.5" aria-hidden />
              </Link>
            )}
            <FormError error={error} />
          </>
        )}
      </CardContent>
    </Card>
  )
}
