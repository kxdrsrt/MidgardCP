import { useQuery } from '@tanstack/react-query'
import { Link, createFileRoute } from '@tanstack/react-router'
import { ChevronLeft } from 'lucide-react'
import { useTranslation } from 'react-i18next'
import { FormError, Page } from '@/components/form'
import { Loading } from '@/components/loading'
import { Rank, td, th } from '@/components/public/pager'
import { RewardList } from '@/components/seasons/reward-list'
import { SeasonState } from '@/components/seasons/season-state'
import { Card, CardContent, CardHeader, CardTitle } from '@/components/ui/card'
import { api } from '@/lib/api'
import { useFormat } from '@/lib/public'
import { RewardChip } from '@/lib/reward'
import { useDateTime, useMetricLabel } from '@/lib/seasons'
import type { Schemas } from '@/lib/session'

export const Route = createFileRoute('/seasons/$id')({ component: SeasonPage })

function SeasonPage() {
  const { t } = useTranslation()
  const { id } = Route.useParams()
  const f = useFormat()
  const when = useDateTime()
  const metric = useMetricLabel()
  const q = useQuery({
    queryKey: ['season', id],
    queryFn: () => api<Schemas['SeasonDetail']>(`/seasons/${id}`),
    refetchInterval: (query) => (query.state.data?.season.state === 'running' ? 60_000 : false),
  })
  const d = q.data
  const s = d?.season
  return (
    <Page title={s?.name ?? t('seasons.title')}>
      <Link to="/seasons" className="-mt-3 inline-flex w-fit items-center gap-1 text-sm text-muted-foreground hover:text-foreground">
        <ChevronLeft className="size-4" aria-hidden="true" /> {t('seasons.title')}
      </Link>
      {q.isError && <FormError error={q.error} />}
      {q.isPending && <Loading rows={6} />}
      {s && d && (
        <>
          <Card>
            <CardHeader className="flex flex-row flex-wrap items-center gap-3">
              <CardTitle className="text-base">{s.realm_name} · {metric(s.metric)}</CardTitle>
              <SeasonState state={s.state} />
            </CardHeader>
            <CardContent className="grid gap-4 sm:grid-cols-2">
              <dl className="grid content-start gap-1 text-sm">
                <dt className="text-muted-foreground">{t('seasons.window')}</dt>
                <dd>{when(s.starts_at)} – {when(s.ends_at)}</dd>
                <dd className="text-muted-foreground">
                  {s.state === 'running' ? t('seasons.endsIn', { when: f.ago(s.ends_at) })
                    : s.state === 'scheduled' ? t('seasons.startsIn', { when: f.ago(s.starts_at) })
                      : t('seasons.final')}
                </dd>
                <dd className="mt-2 text-xs text-muted-foreground">{t(`seasons.how.${s.metric}`)} {t('seasons.howPaid')}</dd>
              </dl>
              <div className="grid content-start gap-2">
                <p className="text-sm text-muted-foreground">{t('seasons.rewards')}</p>
                <RewardList rewards={s.rewards} />
              </div>
            </CardContent>
          </Card>
          <Card className="overflow-hidden py-0">
            <CardContent className="p-0">
              {s.state === 'scheduled' ? (
                <p className="p-6 text-sm text-muted-foreground">{t('seasons.notStarted')}</p>
              ) : !d.available ? (
                <p className="p-6 text-sm text-muted-foreground">{t('rankings.unavailable_mvp')}</p>
              ) : d.standings.length === 0 ? (
                <p className="p-6 text-sm text-muted-foreground">{t('seasons.noEntries')}</p>
              ) : (
                <table className="w-full text-sm">
                  <thead className="text-muted-foreground">
                    <tr className="border-b">
                      <th className={`${th} w-12`}>#</th>
                      <th className={th}>{t('rankings.name')}</th>
                      <th className={`${th} hidden sm:table-cell`}>{t('rankings.class')}</th>
                      <th className={`${th} text-right`}>{metric(s.metric)}</th>
                      <th className={`${th} hidden md:table-cell`}>{t('seasons.reward')}</th>
                      <th className={`${th} hidden lg:table-cell`}>{t('rankings.guild')}</th>
                    </tr>
                  </thead>
                  <tbody>
                    {d.standings.map((c) => (
                      <tr key={`${c.rank}-${c.name}`} className="border-b last:border-0">
                        <td className={td}><Rank rank={c.rank} /></td>
                        <td className={`${td} font-medium`}>
                          {c.profile ? (
                            <Link to="/c/$realm/$name" params={{ realm: s.realm, name: c.name }} className="underline-offset-4 hover:text-accent-ink hover:underline">{c.name}</Link>
                          ) : c.name}
                        </td>
                        <td className={`${td} hidden sm:table-cell`}>{c.class_name}</td>
                        <td className={`${td} text-right tabular-nums`}>{f.num(c.value)}</td>
                        <td className={`${td} hidden md:table-cell`}>{c.reward ? <RewardChip reward={c.reward} /> : <span className="text-muted-foreground">–</span>}</td>
                        <td className={`${td} hidden text-muted-foreground lg:table-cell`}>{c.guild ?? '–'}</td>
                      </tr>
                    ))}
                  </tbody>
                </table>
              )}
            </CardContent>
          </Card>
          {d.computed_at && s.state === 'running' && (
            <p className="text-xs text-muted-foreground">{t('rankings.updated', { when: f.ago(d.computed_at) })}</p>
          )}
        </>
      )}
    </Page>
  )
}
