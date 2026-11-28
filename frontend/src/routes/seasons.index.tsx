import { useQuery } from '@tanstack/react-query'
import { Link, createFileRoute } from '@tanstack/react-router'
import { ChevronRight, Trophy } from 'lucide-react'
import { useTranslation } from 'react-i18next'
import { FormError, Page } from '@/components/form'
import { Loading } from '@/components/loading'
import { SeasonState } from '@/components/seasons/season-state'
import { api } from '@/lib/api'
import { useFormat } from '@/lib/public'
import { RewardChip } from '@/lib/reward'
import { type Season, useDateTime, useMetricLabel } from '@/lib/seasons'

export const Route = createFileRoute('/seasons/')({ component: Seasons })

function Seasons() {
  const { t } = useTranslation()
  const q = useQuery({ queryKey: ['seasons'], queryFn: () => api<Season[]>('/seasons') })
  const groups = [
    { key: 'running', title: t('seasons.running') },
    { key: 'scheduled', title: t('seasons.upcoming') },
    { key: 'finished', title: t('seasons.finished') },
  ] as const
  return (
    <Page title={t('seasons.title')}>
      <p className="-mt-3 text-sm text-muted-foreground">{t('seasons.lead')}</p>
      {q.isError && <FormError error={q.error} />}
      {q.isPending && <Loading rows={3} />}
      {q.isSuccess && q.data.length === 0 && <p className="text-sm text-muted-foreground">{t('seasons.none')}</p>}
      {groups.map((g) => {
        const list = q.data?.filter((s) => s.state === g.key) ?? []
        if (list.length === 0) return null
        return (
          <section key={g.key} className="grid gap-2" aria-labelledby={`seasons-${g.key}`}>
            <h2 id={`seasons-${g.key}`} className="text-sm font-medium text-muted-foreground">{g.title}</h2>
            <ul className="grid gap-2">
              {list.map((s) => <SeasonRow key={s.id} season={s} />)}
            </ul>
          </section>
        )
      })}
    </Page>
  )
}

function SeasonRow({ season: s }: { season: Season }) {
  const { t } = useTranslation()
  const f = useFormat()
  const when = useDateTime()
  const metric = useMetricLabel()
  const top = s.rewards.find((r) => r.from === 1)
  const time =
    s.state === 'running'
      ? t('seasons.endsIn', { when: f.ago(s.ends_at) })
      : s.state === 'scheduled'
        ? t('seasons.startsIn', { when: f.ago(s.starts_at) })
        : t('seasons.endedOn', { when: when(s.finished_at ?? s.ends_at) })
  return (
    <li>
      <Link to="/seasons/$id" params={{ id: String(s.id) }}
        className="flex min-h-16 items-center gap-4 rounded-lg bg-card px-4 py-3 ring-1 ring-border transition-colors hover:bg-accent/40 active:scale-[0.995]">
        <Trophy className="size-5 shrink-0 text-accent-ink" aria-hidden="true" />
        <div className="grid min-w-0 flex-1 gap-0.5">
          <span className="flex items-center gap-2">
            <span className="truncate font-medium">{s.name}</span>
            <SeasonState state={s.state} />
          </span>
          <span className="truncate text-xs text-muted-foreground">{s.realm_name} · {metric(s.metric)} · {time}</span>
        </div>
        {top && (
          <span className="hidden max-w-56 text-sm sm:block">
            <RewardChip reward={top.reward} />
          </span>
        )}
        <ChevronRight className="size-4 shrink-0 text-muted-foreground" aria-hidden="true" />
      </Link>
    </li>
  )
}
