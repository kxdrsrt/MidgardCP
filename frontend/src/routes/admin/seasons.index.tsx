import { useQuery, useQueryClient } from '@tanstack/react-query'
import { Link, createFileRoute, useNavigate } from '@tanstack/react-router'
import { ChevronRight, Plus } from 'lucide-react'
import { useState } from 'react'
import { useTranslation } from 'react-i18next'
import { FormError } from '@/components/form'
import { SeasonForm, newSeason } from '@/components/admin/season-form'
import { Loading } from '@/components/loading'
import { SeasonState } from '@/components/seasons/season-state'
import { Button } from '@/components/ui/button'
import { Card, CardContent, CardHeader, CardTitle } from '@/components/ui/card'
import { api, post } from '@/lib/api'
import { type Season, useDateTime, useMetricLabel } from '@/lib/seasons'
import { type Schemas, useRealms } from '@/lib/session'
import { useSite } from '@/lib/site'

export const Route = createFileRoute('/admin/seasons/')({ component: AdminSeasons })

function AdminSeasons() {
  const { t } = useTranslation()
  const qc = useQueryClient()
  const navigate = useNavigate()
  const realms = useRealms().data ?? []
  const on = useSite().data?.features?.seasons
  const q = useQuery({ queryKey: ['admin-seasons'], queryFn: () => api<Season[]>('/admin/seasons') })
  const [creating, setCreating] = useState(false)
  const when = useDateTime()
  const metric = useMetricLabel()

  return (
    <div className="grid gap-6">
      <div className="flex flex-wrap items-center gap-4">
        <div className="grid flex-1 gap-1">
          <h1 className="text-2xl font-semibold tracking-tight">{t('seasons.title')}</h1>
          <p className="text-sm text-muted-foreground">{t('seasons.adminLead')}</p>
        </div>
        {!creating && realms.length > 0 && (
          <Button onClick={() => setCreating(true)}><Plus /> {t('seasons.new')}</Button>
        )}
      </div>
      {on === false && (
        <p className="rounded-lg bg-muted px-4 py-3 text-sm">
          {t('seasons.moduleOff')}{' '}
          <Link to="/admin/modules" className="underline underline-offset-4">{t('modules.title')}</Link>
        </p>
      )}
      {creating && realms[0] && (
        <Card>
          <CardHeader><CardTitle className="text-base">{t('seasons.new')}</CardTitle></CardHeader>
          <CardContent>
            <SeasonForm
              initial={newSeason(realms[0].id)}
              submitLabel={t('seasons.create')}
              onCancel={() => setCreating(false)}
              onSave={async (b) => {
                const r = await post<Schemas['SeasonAdminView']>('/admin/seasons', b)
                await qc.invalidateQueries({ queryKey: ['admin-seasons'] })
                await navigate({ to: '/admin/seasons/$id', params: { id: String(r.season.id) } })
              }}
            />
          </CardContent>
        </Card>
      )}
      {q.isError && <FormError error={q.error} />}
      {q.isPending && <Loading rows={3} />}
      {q.isSuccess && q.data.length === 0 && !creating && <p className="text-sm text-muted-foreground">{t('seasons.none')}</p>}
      <ul className="grid gap-2">
        {q.data?.map((s) => (
          <li key={s.id}>
            <Link to="/admin/seasons/$id" params={{ id: String(s.id) }}
              className="flex min-h-14 items-center gap-3 rounded-lg bg-card px-4 py-2 ring-1 ring-border transition-colors hover:bg-accent/40">
              <div className="grid min-w-0 flex-1">
                <span className="flex items-center gap-2">
                  <span className="truncate font-medium">{s.name}</span>
                  <SeasonState state={s.state} />
                </span>
                <span className="truncate text-xs text-muted-foreground">
                  {s.realm_name} · {metric(s.metric)} · {when(s.starts_at)} – {when(s.ends_at)}
                </span>
              </div>
              <ChevronRight className="size-4 shrink-0 text-muted-foreground" aria-hidden="true" />
            </Link>
          </li>
        ))}
      </ul>
    </div>
  )
}
