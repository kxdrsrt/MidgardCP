import { useQuery, useQueryClient } from '@tanstack/react-query'
import { Link, createFileRoute, useNavigate } from '@tanstack/react-router'
import { useState } from 'react'
import { useTranslation } from 'react-i18next'
import { GroupControl, groupLabel } from '@/components/admin/group-control'
import { FormError, Notice } from '@/components/form'
import { Badge } from '@/components/ui/badge'
import { Button } from '@/components/ui/button'
import { Card, CardContent } from '@/components/ui/card'
import { Input } from '@/components/ui/input'
import { api } from '@/lib/api'
import { can, usePermissions } from '@/lib/permissions'
import { useRealm } from '@/lib/realm'
import type { Schemas } from '@/lib/session'

export const Route = createFileRoute('/admin/game-accounts')({
  validateSearch: (s: Record<string, unknown>): { q?: string; realm?: string } => ({
    q: typeof s.q === 'string' ? s.q : undefined,
    realm: typeof s.realm === 'string' ? s.realm : undefined,
  }),
  component: GameAccounts,
})

/** Game accounts of a realm, linked to a master account or not: find one, see and change its group. */
function GameAccounts() {
  const { t } = useTranslation()
  const search = Route.useSearch()
  const q = search.q ?? ''
  const { realm: current, realms } = useRealm()
  const realm = search.realm ?? current?.id
  const navigate = useNavigate({ from: '/admin/game-accounts' })
  const qc = useQueryClient()
  const me = usePermissions().data
  const [reason, setReason] = useState('')
  const [error, setError] = useState<unknown>(null)
  const [done, setDone] = useState<string | null>(null)
  const key = ['admin-game-accounts', realm, q]
  const res = useQuery({
    queryKey: key,
    enabled: !!realm,
    queryFn: () => api<Schemas['GameAccountSearch']>(`/admin/realms/${realm}/game-accounts?q=${encodeURIComponent(q)}`),
  })
  const groups = res.data?.groups ?? []
  const canGroup = can(me, 'game.groups')

  return (
    <div className="grid gap-4">
      <h1 className="text-2xl font-semibold tracking-tight">{t('admin.gameAccounts')}</h1>
      <div className="flex flex-wrap items-center gap-2">
        {realms.map((r) => (
          <Button key={r.id} size="sm" variant={r.id === realm ? 'default' : 'outline'} aria-pressed={r.id === realm}
            onClick={() => navigate({ search: { q: q || undefined, realm: r.id }, replace: true })}>
            {r.name}
          </Button>
        ))}
      </div>
      <Input
        aria-label={t('admin.gameSearch')}
        placeholder={t('admin.gameSearch')}
        defaultValue={q}
        onChange={(e) => navigate({ search: { q: e.target.value || undefined, realm }, replace: true })}
      />
      {canGroup && (
        <div className="grid gap-1.5">
          <label htmlFor="group-reason" className="text-sm font-medium">{t('admin.reason')}</label>
          <Input id="group-reason" value={reason} onChange={(e) => setReason(e.target.value)} />
        </div>
      )}
      {done && <Notice>{done}</Notice>}
      <FormError error={error ?? (res.isError ? res.error : null)} />
      <div className="grid gap-3">
        {(res.data?.accounts ?? []).map((a) => (
          <Card key={a.account_id}>
            <CardContent className="grid gap-2 text-sm">
              <p className="flex flex-wrap items-center gap-x-2 gap-y-1">
                <span className="text-base font-medium">{a.userid}</span>
                <span className="text-muted-foreground">#{a.account_id} · {t('admin.group')} {groupLabel(groups, a.group_id)}</span>
                {a.standing !== 'ok' && <Badge variant="destructive">{t(`admin.standing.${a.standing}`, { defaultValue: a.standing })}</Badge>}
                <span className="text-muted-foreground">
                  {a.owner && a.owner_name
                    ? <>· <Link to="/admin/accounts/$id" params={{ id: a.owner }} className="text-accent-ink underline-offset-4 hover:underline">{a.owner_name}</Link></>
                    : <>· {t('admin.notLinked')}</>}
                  {' '}· {t('admin.lastLogin')}: {a.last_login ?? '–'}
                </span>
              </p>
              {canGroup && realm && (
                <GroupControl
                  key={`${a.account_id}:${a.group_id}`}
                  realm={realm}
                  accountId={a.account_id}
                  group={a.group_id}
                  groups={groups}
                  reason={reason}
                  onChanged={(m) => {
                    setError(null)
                    setDone(m)
                    void qc.invalidateQueries({ queryKey: key })
                  }}
                  onError={setError}
                />
              )}
            </CardContent>
          </Card>
        ))}
        {res.data && res.data.accounts.length === 0 && <p className="text-sm text-muted-foreground">{t('admin.gameNone')}</p>}
      </div>
    </div>
  )
}
