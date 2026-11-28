import { useQuery } from '@tanstack/react-query'
import { createFileRoute } from '@tanstack/react-router'
import { useTranslation } from 'react-i18next'
import { FormError } from '@/components/form'
import { Loading } from '@/components/loading'
import { StatusCard } from '@/components/public/status-card'
import { AuditList } from '@/components/admin/audit-list'
import { Card, CardContent, CardHeader, CardTitle } from '@/components/ui/card'
import { api } from '@/lib/api'
import { useFormat } from '@/lib/public'
import type { Schemas } from '@/lib/session'

export const Route = createFileRoute('/admin/')({ component: Overview })

function Overview() {
  const { t } = useTranslation()
  const f = useFormat()
  const q = useQuery({ queryKey: ['admin-overview'], queryFn: () => api<Schemas['Overview']>('/admin/overview'), refetchInterval: 30_000 })
  if (q.isError) return <FormError error={q.error} />
  const o = q.data
  if (!o) return <Loading rows={4} />
  const numbers: [string, number][] = [
    ['accounts', o.accounts],
    ['registered24h', o.registered_24h],
    ['registered7d', o.registered_7d],
    ['gameAccounts', o.game_accounts],
    ['locked', o.locked],
    ['failedLogins', o.failed_logins_24h],
  ]
  return (
    <div className="grid gap-6">
      <h1 className="text-2xl font-semibold tracking-tight">{t('admin.overview')}</h1>
      <div className="grid grid-cols-2 gap-3 sm:grid-cols-3 lg:grid-cols-6">
        {numbers.map(([k, v]) => (
          <Card key={k} className="gap-1 py-4">
            <CardContent className="grid gap-1 px-4">
              <span className="text-xs text-muted-foreground">{t(`admin.n.${k}`)}</span>
              <span className="text-2xl font-semibold tabular-nums">{f.num(v)}</span>
            </CardContent>
          </Card>
        ))}
      </div>
      <div className="grid gap-4 md:grid-cols-2">
        {o.realms.map((r) => (
          <StatusCard key={r.id} status={r} />
        ))}
      </div>
      <Card>
        <CardHeader><CardTitle className="text-base">{t('admin.recent')}</CardTitle></CardHeader>
        <CardContent><AuditList entries={o.recent_staff_actions} /></CardContent>
      </Card>
    </div>
  )
}
