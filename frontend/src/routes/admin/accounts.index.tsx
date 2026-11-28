import { useQuery } from '@tanstack/react-query'
import { Link, createFileRoute, useNavigate } from '@tanstack/react-router'
import { useTranslation } from 'react-i18next'
import { FormError } from '@/components/form'
import { td, th } from '@/components/public/pager'
import { Badge } from '@/components/ui/badge'
import { Card, CardContent } from '@/components/ui/card'
import { Input } from '@/components/ui/input'
import { api } from '@/lib/api'
import type { Schemas } from '@/lib/session'

export const Route = createFileRoute('/admin/accounts/')({
  validateSearch: (s: Record<string, unknown>): { q?: string } => ({ q: typeof s.q === 'string' ? s.q : undefined }),
  component: Accounts,
})

function Accounts() {
  const { t } = useTranslation()
  const q = Route.useSearch().q ?? ''
  const navigate = useNavigate({ from: '/admin/accounts/' })
  const res = useQuery({
    queryKey: ['admin-accounts', q],
    queryFn: () => api<Schemas['AccountSummary'][]>(`/admin/accounts?q=${encodeURIComponent(q)}`),
  })
  return (
    <div className="grid gap-4">
      <h1 className="text-2xl font-semibold tracking-tight">{t('admin.accounts')}</h1>
      <Input
        aria-label={t('admin.search')}
        placeholder={t('admin.search')}
        defaultValue={q}
        onChange={(e) => navigate({ search: { q: e.target.value || undefined }, replace: true })}
      />
      {res.isError && <FormError error={res.error} />}
      <Card className="overflow-hidden py-0">
        <CardContent className="p-0">
          <table className="w-full text-sm">
            <thead className="text-muted-foreground">
              <tr className="border-b">
                <th className={th}>{t('auth.email')}</th>
                <th className={`${th} hidden sm:table-cell`}>{t('auth.displayName')}</th>
                <th className={`${th} hidden md:table-cell`}>{t('nav.gameAccounts')}</th>
              </tr>
            </thead>
            <tbody>
              {(res.data ?? []).map((a) => (
                <tr key={a.id} className="border-b last:border-0">
                  <td className={td}>
                    <Link to="/admin/accounts/$id" params={{ id: a.id }} className="font-medium hover:underline">{a.email}</Link>
                    {a.status !== 'active' && <Badge variant="destructive" className="ml-2">{t(`admin.status.${a.status}`)}</Badge>}
                    {a.roles.map((r) => <Badge key={r} variant="secondary" className="ml-2">{r}</Badge>)}
                  </td>
                  <td className={`${td} hidden sm:table-cell`}>{a.display_name}</td>
                  <td className={`${td} hidden text-muted-foreground md:table-cell`}>{a.game_accounts.join(', ') || '–'}</td>
                </tr>
              ))}
            </tbody>
          </table>
        </CardContent>
      </Card>
    </div>
  )
}
