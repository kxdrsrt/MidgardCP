import { useQuery, useQueryClient } from '@tanstack/react-query'
import { Link, createFileRoute } from '@tanstack/react-router'
import { ChevronLeft, Flag, Pencil, XCircle } from 'lucide-react'
import { useState } from 'react'
import { useTranslation } from 'react-i18next'
import { FormError } from '@/components/form'
import { SeasonForm } from '@/components/admin/season-form'
import { Loading } from '@/components/loading'
import { Rank, td, th } from '@/components/public/pager'
import { RewardList } from '@/components/seasons/reward-list'
import { SeasonState } from '@/components/seasons/season-state'
import { Badge } from '@/components/ui/badge'
import { Button } from '@/components/ui/button'
import { Card, CardContent, CardHeader, CardTitle } from '@/components/ui/card'
import { api, del, post } from '@/lib/api'
import { useFormat } from '@/lib/public'
import { RewardChip } from '@/lib/reward'
import { useDateTime, useMetricLabel } from '@/lib/seasons'
import type { Schemas } from '@/lib/session'

export const Route = createFileRoute('/admin/seasons/$id')({ component: AdminSeason })

type View = Schemas['SeasonAdminView']

function AdminSeason() {
  const { t } = useTranslation()
  const { id } = Route.useParams()
  const qc = useQueryClient()
  const f = useFormat()
  const when = useDateTime()
  const metric = useMetricLabel()
  const key = ['admin-season', id]
  const q = useQuery({ queryKey: key, queryFn: () => api<View>(`/admin/seasons/${id}`) })
  const [editing, setEditing] = useState(false)
  const [confirm, setConfirm] = useState<'finish' | 'cancel' | null>(null)
  const [busy, setBusy] = useState(false)
  const [error, setError] = useState<unknown>(null)
  const v = q.data
  const s = v?.season

  async function act(action: 'finish' | 'cancel') {
    setBusy(true)
    setError(null)
    try {
      if (action === 'finish') qc.setQueryData(key, await post<View>(`/admin/seasons/${id}/finish`))
      else {
        await del(`/admin/seasons/${id}`)
        await q.refetch()
      }
      await qc.invalidateQueries({ queryKey: ['admin-seasons'] })
      setConfirm(null)
    } catch (e) {
      setError(e)
    } finally {
      setBusy(false)
    }
  }

  const waiting = v?.results.filter((r) => r.payout === 'waiting').length ?? 0

  return (
    <div className="grid gap-6">
      <Link to="/admin/seasons" className="inline-flex w-fit items-center gap-1 text-sm text-muted-foreground hover:text-foreground">
        <ChevronLeft className="size-4" aria-hidden="true" /> {t('seasons.title')}
      </Link>
      {q.isError && <FormError error={q.error} />}
      {q.isPending && <Loading rows={5} />}
      {s && v && (
        <>
          <div className="flex flex-wrap items-center gap-3">
            <h1 className="text-2xl font-semibold tracking-tight">{s.name}</h1>
            <SeasonState state={s.state} />
          </div>
          {editing ? (
            <Card>
              <CardContent>
                <SeasonForm
                  initial={{
                    realm: s.realm, name: s.name, metric: s.metric, starts_at: s.starts_at, ends_at: s.ends_at,
                    rewards: s.rewards.map((r) => ({ from: r.from, to: r.to, reward: { kind: r.reward.kind, nameid: r.reward.nameid ?? null, amount: r.reward.amount, currency: r.reward.currency ?? null } })),
                  }}
                  submitLabel={t('common.save')}
                  onCancel={() => setEditing(false)}
                  onSave={async (b) => {
                    qc.setQueryData(key, await api<View>(`/admin/seasons/${id}`, { method: 'PUT', body: b }))
                    await qc.invalidateQueries({ queryKey: ['admin-seasons'] })
                    setEditing(false)
                  }}
                />
              </CardContent>
            </Card>
          ) : (
            <Card>
              <CardHeader><CardTitle className="text-base">{s.realm_name} · {metric(s.metric)}</CardTitle></CardHeader>
              <CardContent className="grid gap-4">
                <div className="grid gap-4 sm:grid-cols-2">
                  <dl className="grid content-start gap-1 text-sm">
                    <dt className="text-muted-foreground">{t('seasons.window')}</dt>
                    <dd>{when(s.starts_at)} – {when(s.ends_at)}</dd>
                    <dd className="mt-2 text-xs text-muted-foreground">{t(`seasons.how.${s.metric}`)}</dd>
                  </dl>
                  <div className="grid content-start gap-2">
                    <p className="text-sm text-muted-foreground">{t('seasons.rewards')}</p>
                    <RewardList rewards={s.rewards} />
                  </div>
                </div>
                {confirm ? (
                  <div className="grid gap-3 rounded-lg border border-destructive/40 p-4" role="alertdialog" aria-labelledby="season-confirm">
                    <p id="season-confirm" className="text-sm">{t(confirm === 'finish' ? 'seasons.confirmFinish' : 'seasons.confirmCancel')}</p>
                    <div className="flex flex-wrap gap-2">
                      <Button variant={confirm === 'cancel' ? 'destructive' : 'default'} disabled={busy} onClick={() => act(confirm)}>
                        {confirm === 'finish' ? <Flag /> : <XCircle />} {t(confirm === 'finish' ? 'seasons.finishNow' : 'seasons.cancelSeason')}
                      </Button>
                      <Button variant="ghost" onClick={() => setConfirm(null)}>{t('common.cancel')}</Button>
                    </div>
                  </div>
                ) : (
                  <div className="flex flex-wrap gap-2">
                    {s.state === 'scheduled' && <Button variant="outline" onClick={() => setEditing(true)}><Pencil /> {t('seasons.edit')}</Button>}
                    {s.state === 'running' && <Button variant="outline" onClick={() => setConfirm('finish')}><Flag /> {t('seasons.finishNow')}…</Button>}
                    {(s.state === 'scheduled' || s.state === 'running') && (
                      <Button variant="ghost" className="text-destructive hover:text-destructive" onClick={() => setConfirm('cancel')}>
                        <XCircle /> {t('seasons.cancelSeason')}…
                      </Button>
                    )}
                    {s.state !== 'cancelled' && (
                      <Button variant="link" className="px-0" asChild><Link to="/seasons/$id" params={{ id }}>{t('seasons.publicPage')}</Link></Button>
                    )}
                  </div>
                )}
                <FormError error={error} />
              </CardContent>
            </Card>
          )}
          {s.state === 'finished' && (
            <Card className="overflow-hidden py-0">
              <CardHeader className="pt-6">
                <CardTitle className="text-base">{t('seasons.results')}</CardTitle>
                {waiting > 0 && <p className="text-sm text-muted-foreground">{t('seasons.waitingHint', { count: waiting })}</p>}
              </CardHeader>
              <CardContent className="p-0">
                {v.results.length === 0 ? (
                  <p className="p-6 text-sm text-muted-foreground">{t('seasons.noEntries')}</p>
                ) : (
                  <table className="w-full text-sm">
                    <thead className="text-muted-foreground">
                      <tr className="border-b">
                        <th className={`${th} w-12`}>#</th>
                        <th className={th}>{t('rankings.name')}</th>
                        <th className={`${th} text-right`}>{metric(s.metric)}</th>
                        <th className={`${th} hidden md:table-cell`}>{t('seasons.reward')}</th>
                        <th className={th}>{t('seasons.payout')}</th>
                      </tr>
                    </thead>
                    <tbody>
                      {v.results.map((r) => (
                        <tr key={`${r.rank}-${r.name}`} className="border-b last:border-0">
                          <td className={td}><Rank rank={r.rank} /></td>
                          <td className={`${td} font-medium`}>
                            {r.name}
                            <span className="block text-xs font-normal text-muted-foreground">{r.class_name} · {t('seasons.gameAccount', { id: r.game_account_id })}</span>
                          </td>
                          <td className={`${td} text-right tabular-nums`}>{f.num(r.value)}</td>
                          <td className={`${td} hidden md:table-cell`}>{r.reward ? <RewardChip reward={r.reward} /> : <span className="text-muted-foreground">–</span>}</td>
                          <td className={td}>
                            {r.payout === 'none' ? <span className="text-muted-foreground">–</span>
                              : <Badge variant={r.payout === 'paid' ? 'secondary' : 'outline'}>{t(`seasons.payoutState.${r.payout}`)}</Badge>}
                          </td>
                        </tr>
                      ))}
                    </tbody>
                  </table>
                )}
              </CardContent>
            </Card>
          )}
        </>
      )}
    </div>
  )
}
