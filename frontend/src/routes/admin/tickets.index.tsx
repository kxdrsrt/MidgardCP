import { useQuery } from '@tanstack/react-query'
import { Link, createFileRoute, useNavigate } from '@tanstack/react-router'
import { useTranslation } from 'react-i18next'
import { FormError } from '@/components/form'
import { Loading } from '@/components/loading'
import { TicketState } from '@/components/ticket-thread'
import { Segmented } from '@/components/ui/segmented'
import { api } from '@/lib/api'
import type { Schemas } from '@/lib/session'

type State = 'open' | 'answered' | 'closed'

export const Route = createFileRoute('/admin/tickets/')({
  validateSearch: (s: Record<string, unknown>): { state?: State } => ({
    state: s.state === 'answered' || s.state === 'closed' ? s.state : undefined,
  }),
  component: Queue,
})

function Queue() {
  const { t, i18n } = useTranslation()
  const state = Route.useSearch().state ?? 'open'
  const navigate = useNavigate({ from: '/admin/tickets/' })
  const q = useQuery({
    queryKey: ['admin-tickets', state],
    queryFn: () => api<Schemas['TicketQueue']>(`/admin/tickets?state=${state}`),
    refetchInterval: 60_000,
  })
  const rel = new Intl.RelativeTimeFormat(i18n.language, { numeric: 'auto' })
  const ago = (iso: string) => {
    const min = Math.round((new Date(iso).getTime() - Date.now()) / 60_000)
    return Math.abs(min) < 60 ? rel.format(min, 'minute') : Math.abs(min) < 1440 ? rel.format(Math.round(min / 60), 'hour') : rel.format(Math.round(min / 1440), 'day')
  }
  return (
    <div className="grid gap-4">
      <div className="flex flex-wrap items-center gap-4">
        <h1 className="text-2xl font-semibold tracking-tight">{t('tickets.title')}</h1>
        <Segmented
          label={t('tickets.filter')}
          value={state}
          options={[
            { value: 'open', label: q.data ? `${t('tickets.state.open')} (${q.data.waiting})` : t('tickets.state.open') },
            { value: 'answered', label: t('tickets.state.answered') },
            { value: 'closed', label: t('tickets.state.closed') },
          ] as const}
          onChange={(v) => navigate({ search: { state: v === 'open' ? undefined : v }, replace: true })}
        />
      </div>
      {q.isError && <FormError error={q.error} />}
      {q.isPending && <Loading rows={4} />}
      {q.isSuccess && q.data.tickets.length === 0 && <p className="text-sm text-muted-foreground">{t('tickets.queueEmpty')}</p>}
      <ul className="grid gap-2">
        {q.data?.tickets.map((x) => (
          <li key={x.id}>
            <Link to="/admin/tickets/$id" params={{ id: String(x.id) }}
              className="flex min-h-14 items-center gap-3 rounded-lg bg-card px-4 py-2 ring-1 ring-border transition-colors hover:bg-accent/40">
              <div className="grid min-w-0 flex-1">
                <span className="truncate font-medium">{x.subject}</span>
                <span className="truncate text-xs text-muted-foreground">
                  #{x.id} · {x.display_name} · {t(`tickets.category.${x.category}`)}
                  {x.realm_id ? ` · ${x.realm_id}` : ''}{x.assigned_name ? ` · ${x.assigned_name}` : ''}
                </span>
              </div>
              <span className="shrink-0 text-xs text-muted-foreground tabular-nums">{ago(x.updated_at)}</span>
              <TicketState state={x.state} />
            </Link>
          </li>
        ))}
      </ul>
    </div>
  )
}
