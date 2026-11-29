import { useQuery, useQueryClient } from '@tanstack/react-query'
import { Ban, Gift, Lock, LockOpen, Save, Timer, Trash2, Undo2 } from 'lucide-react'
import { Link, createFileRoute, useNavigate } from '@tanstack/react-router'
import { useState } from 'react'
import { useTranslation } from 'react-i18next'
import { AuditList } from '@/components/admin/audit-list'
import { GroupControl, groupLabel } from '@/components/admin/group-control'
import { Loading } from '@/components/loading'
import { FormError, Notice } from '@/components/form'
import { Badge } from '@/components/ui/badge'
import { Button } from '@/components/ui/button'
import { Card, CardContent, CardHeader, CardTitle } from '@/components/ui/card'
import { Input } from '@/components/ui/input'
import { Label } from '@/components/ui/label'
import { InboxRow, WAITING } from '@/components/inbox-row'
import { ItemIcon } from '@/components/item-icon'
import { useDb } from '@/lib/database'
import { api, post } from '@/lib/api'
import { can, usePermissions } from '@/lib/permissions'
import { useRealm } from '@/lib/realm'
import { type Schemas, useSession } from '@/lib/session'
import { useSite } from '@/lib/site'

export const Route = createFileRoute('/admin/accounts/$id')({ component: AccountPage })

type Detail = Schemas['AccountDetail']

function AccountPage() {
  const { t } = useTranslation()
  const { id } = Route.useParams()
  const qc = useQueryClient()
  const me = usePermissions().data
  const realmId = useRealm().realm?.id
  const features = useSite().data?.features
  // The server refuses staff actions on one's own account; do not offer them.
  const own = useSession().data?.account?.id === id
  const q = useQuery({ queryKey: ['admin-account', id], queryFn: () => api<Detail>(`/admin/accounts/${id}`) })
  const [reason, setReason] = useState('')
  const [error, setError] = useState<unknown>(null)
  const [done, setDone] = useState<string | null>(null)
  const [confirmDelete, setConfirmDelete] = useState(false)
  const navigate = useNavigate()

  async function act(fn: () => Promise<unknown>, msg: string) {
    setError(null)
    setDone(null)
    try {
      await fn()
      setDone(msg)
      await qc.invalidateQueries({ queryKey: ['admin-account', id] })
    } catch (e) {
      setError(e)
    }
  }

  if (q.isError) return <FormError error={q.error} />
  const a = q.data
  if (!a) return <Loading rows={4} />
  return (
    <div className="grid gap-6">
      <div className="grid gap-1">
        <h1 className="text-2xl font-semibold tracking-tight">{a.display_name}</h1>
        <p className="text-sm text-muted-foreground">
          {a.email} · {a.email_verified ? t('me.verified') : t('me.notVerified')} · 2FA {a.has_totp ? t('me.on') : t('me.off')}
          {a.roles.map((r) => <Badge key={r} variant="secondary" className="ml-2">{r}</Badge>)}
          {a.status !== 'active' && <Badge variant="destructive" className="ml-2">{t(`admin.status.${a.status}`)}</Badge>}
        </p>
      </div>

      {own && <Notice>{t('admin.ownAccount')}</Notice>}
      {!own && (
      <Card>
        <CardHeader><CardTitle className="text-base">{t('admin.actions')}</CardTitle></CardHeader>
        <CardContent className="grid gap-3">
          <Input aria-label={t('admin.reason')} placeholder={t('admin.reason')} value={reason} onChange={(e) => setReason(e.target.value)} />
          <div className="flex flex-wrap gap-2">
            {can(me, 'accounts.lock') && (
              <Button size="sm" variant={a.status === 'locked' ? 'outline' : 'destructive'}
                onClick={() => act(() => post(`/admin/accounts/${id}/lock`, { locked: a.status !== 'locked', reason }), t('admin.saved'))}>
                {a.status === 'locked' ? <LockOpen /> : <Lock />}
                {a.status === 'locked' ? t('admin.unlock') : t('admin.lock')}
              </Button>
            )}
            {can(me, 'accounts.delete') && a.status !== 'deleted' && !confirmDelete && (
              <Button size="sm" variant="ghost" className="text-destructive hover:text-destructive" onClick={() => setConfirmDelete(true)}>
                <Trash2 /> {t('admin.deleteAccount')}
              </Button>
            )}
          </div>
          {confirmDelete && (
            <div className="grid gap-2 rounded-lg border border-destructive/40 p-3 text-sm">
              <p>{t('admin.deleteConfirm', { name: a.display_name })}</p>
              <div className="flex flex-wrap gap-2">
                <Button size="sm" variant="destructive" disabled={reason.trim().length < 3}
                  onClick={() => act(async () => {
                    await post(`/admin/accounts/${id}/delete`, { reason })
                    await navigate({ to: '/admin/accounts' })
                  }, t('admin.saved'))}>
                  <Trash2 /> {t('admin.deleteNow')}
                </Button>
                <Button size="sm" variant="ghost" onClick={() => setConfirmDelete(false)}>{t('common.cancel')}</Button>
              </div>
            </div>
          )}
          {can(me, 'roles.manage') && <RoleEditor detail={a} reason={reason} act={act} />}
          {done && <Notice>{done}</Notice>}
          <FormError error={error} />
        </CardContent>
      </Card>
      )}

      <p className="text-sm text-muted-foreground">
        {t('admin.masterNo', { no: a.master_no })} · {t('admin.reservedIds')}: <span className="font-mono">{a.reserved_ids.join(', ')}</span>
      </p>

      {a.game.map((g) => (
        <Card key={`${g.realm}:${g.account_id}`}>
          <CardHeader>
            <CardTitle className="text-base">
              {g.userid} <span className="text-sm font-normal text-muted-foreground">· {g.realm} · #{g.account_id} · {t('admin.group')} {groupLabel(g.groups, g.group_id)}</span>
            </CardTitle>
          </CardHeader>
          <CardContent className="grid gap-3 text-sm">
            <p>
              <Badge variant={g.standing === 'ok' ? 'secondary' : 'destructive'}>{t(`admin.standing.${g.standing}`, { defaultValue: g.standing })}</Badge>
              {g.unban_time && <span className="ml-2 text-muted-foreground">{t('admin.until', { when: new Date(g.unban_time).toLocaleString() })}</span>}
              <span className="ml-2 text-muted-foreground">{t('admin.lastLogin')}: {g.last_login ?? '–'} · {g.last_ip ?? '–'}</span>
              {g.last_ip && g.last_ip !== '0.0.0.0' && can(me, 'ip.ban') && g.realm === realmId && (
                <Link to="/admin/ip-bans" search={{ pattern: g.last_ip }} className="ml-2 text-accent-ink underline-offset-4 hover:underline">
                  {t('ipban.banThis')}
                </Link>
              )}
              {features?.odinguard && g.realm === realmId && (
                <Link to="/admin/anticheat" search={{ account: g.account_id }} className="ml-2 text-accent-ink underline-offset-4 hover:underline">
                  {t('anticheat.title')}
                </Link>
              )}
            </p>
            <ul className="text-muted-foreground">
              {g.characters.map((c) => (
                <li key={c.name}>{c.name} · {c.class_name} · {c.base_level}{c.online && <Badge className="ml-2 bg-success text-background">{t('games.online')}</Badge>}</li>
              ))}
            </ul>
            {can(me, 'game.groups') && g.standing !== 'unknown' && (
              <GroupControl
                key={`${g.realm}:${g.account_id}:${g.group_id}`}
                realm={g.realm}
                accountId={g.account_id}
                group={g.group_id}
                groups={g.groups}
                expected={g.expected_group}
                reason={reason}
                onChanged={(m) => {
                  setError(null)
                  setDone(m)
                  void qc.invalidateQueries({ queryKey: ['admin-account', id] })
                }}
                onError={setError}
              />
            )}
            {!own && can(me, 'game.ban') && g.standing !== 'unknown' && (
              <div className="flex flex-wrap gap-2">
                {[1, 7, 30].map((d) => (
                  <Button key={d} size="sm" variant="outline"
                    onClick={() => act(() => post(`/admin/realms/${g.realm}/game-accounts/${g.account_id}/ban`, { days: d, reason, kick: true }), t('admin.saved'))}>
                    <Timer /> {t('admin.banDays', { count: d })}
                  </Button>
                ))}
                <Button size="sm" variant="destructive"
                  onClick={() => act(() => post(`/admin/realms/${g.realm}/game-accounts/${g.account_id}/ban`, { reason, kick: true }), t('admin.saved'))}>
                  <Ban /> {t('admin.banForever')}
                </Button>
                {g.standing !== 'ok' && (
                  <Button size="sm" variant="outline"
                    onClick={() => act(() => post(`/admin/realms/${g.realm}/game-accounts/${g.account_id}/unban`, { reason }), t('admin.saved'))}>
                    <Undo2 /> {t('admin.unban')}
                  </Button>
                )}
              </div>
            )}
          </CardContent>
        </Card>
      ))}

      {!own && can(me, 'inbox.grant') && (
        <GiftCard accountId={id} onDone={() => Promise.all([qc.invalidateQueries({ queryKey: ['admin-inbox', id] }), qc.invalidateQueries({ queryKey: ['admin-account', id] })])} />
      )}
      {can(me, 'accounts.view') && <InboxCard accountId={id} canRevoke={!own && can(me, 'inbox.grant')} />}

      <Card>
        <CardHeader><CardTitle className="text-base">{t('admin.history')}</CardTitle></CardHeader>
        <CardContent><AuditList entries={a.audit} /></CardContent>
      </Card>
    </div>
  )
}

function RoleEditor({ detail, reason, act }: { detail: Detail; reason: string; act: (fn: () => Promise<unknown>, msg: string) => Promise<void> }) {
  const { t } = useTranslation()
  const roles = useQuery({ queryKey: ['roles'], queryFn: () => api<Schemas['RoleView'][]>('/admin/roles') }).data ?? []
  const [picked, setPicked] = useState<string[]>(detail.roles)
  const toggle = (r: string) => setPicked((p) => (p.includes(r) ? p.filter((x) => x !== r) : [...p, r]))
  return (
    <fieldset className="grid gap-2">
      <legend className="text-sm text-muted-foreground">{t('admin.roles')}</legend>
      <div className="flex flex-wrap gap-3 text-sm">
        {roles.map((r) => (
          <label key={r.id} className="inline-flex items-center gap-1.5">
            <input type="checkbox" checked={picked.includes(r.id)} onChange={() => toggle(r.id)} /> {r.name}
          </label>
        ))}
      </div>
      <Button size="sm" variant="outline" className="justify-self-start"
        onClick={() => act(() => api(`/admin/accounts/${detail.id}/roles`, { method: 'PUT', body: { roles: picked, reason } }), t('admin.saved'))}>
        <Save /> {t('admin.saveRoles')}
      </Button>
    </fieldset>
  )
}

/** Puts an item into the account's web inbox; the player sends it into a realm. */
function GiftCard({ accountId, onDone }: { accountId: string; onDone: () => void }) {
  const { t } = useTranslation()
  const realm = useRealm().realm
  const [raw, setRaw] = useState('')
  const [amount, setAmount] = useState('1')
  const [refine, setRefine] = useState('0')
  const [reason, setReason] = useState('')
  const [msg, setMsg] = useState<string | null>(null)
  const [error, setError] = useState<unknown>(null)
  const nameid = /^[1-9][0-9]{0,9}$/.test(raw) ? Number(raw) : null
  const item = useDb<{ name: string }>(['item', realm?.id, String(nameid)], realm && nameid ? `/realms/${realm.id}/items/${nameid}` : null)
  const name = item.isError ? null : item.data?.name

  async function give() {
    if (!nameid) return
    setError(null)
    setMsg(null)
    try {
      await post(`/admin/accounts/${accountId}/inbox`, { nameid, amount: Number(amount), refine: Number(refine), reason })
      setMsg(t('admin.giftDone', { item: name ?? `#${nameid}`, amount }))
      setReason('')
      onDone()
    } catch (e) {
      setError(e)
    }
  }

  return (
    <Card>
      <CardHeader><CardTitle className="text-base">{t('admin.gift')}</CardTitle></CardHeader>
      <CardContent className="grid gap-4">
        <p className="text-sm text-muted-foreground">{t('admin.giftLead')}</p>
        <div className="flex flex-wrap items-end gap-4">
          <div className="grid gap-1.5">
            <Label htmlFor="gift-item">{t('admin.giftItem')}</Label>
            <Input id="gift-item" inputMode="numeric" autoComplete="off" className="w-32" value={raw} onChange={(e) => setRaw(e.target.value.trim())} placeholder="501" />
          </div>
          <div className="grid gap-1.5">
            <Label htmlFor="gift-amount">{t('admin.giftAmount')}</Label>
            <Input id="gift-amount" type="number" min={1} max={30000} className="w-24" value={amount} onChange={(e) => setAmount(e.target.value)} />
          </div>
          <div className="grid gap-1.5">
            <Label htmlFor="gift-refine">{t('admin.giftRefine')}</Label>
            <Input id="gift-refine" type="number" min={0} max={20} className="w-20" value={refine} onChange={(e) => setRefine(e.target.value)} />
          </div>
          <div className="flex min-h-11 items-center gap-2 text-sm" aria-live="polite">
            {nameid && <ItemIcon id={nameid} scale={2} />}
            {nameid && (name ?? <span className="text-muted-foreground">{t('assets.unknownId')}</span>)}
          </div>
        </div>
        <div className="grid gap-1.5">
          <Label htmlFor="gift-reason">{t('admin.giftReason')}</Label>
          <Input id="gift-reason" maxLength={500} value={reason} onChange={(e) => setReason(e.target.value)} placeholder={t('admin.giftReasonPlaceholder')} />
        </div>
        {msg && <Notice>{msg}</Notice>}
        <FormError error={error} />
        <Button className="justify-self-start" disabled={!nameid || reason.trim().length < 3} onClick={give}>
          <Gift /> {t('admin.giftButton')}
        </Button>
      </CardContent>
    </Card>
  )
}

/** The account's web inbox as the player sees it; staff can take back what has not been collected. */
function InboxCard({ accountId, canRevoke }: { accountId: string; canRevoke: boolean }) {
  const { t } = useTranslation()
  const qc = useQueryClient()
  const q = useQuery({
    queryKey: ['admin-inbox', accountId],
    queryFn: () => api<Schemas['InboxItemView'][]>(`/admin/accounts/${accountId}/inbox`),
  })
  const [reason, setReason] = useState('')
  const [busy, setBusy] = useState<string | null>(null)
  const [msg, setMsg] = useState<string | null>(null)
  const [error, setError] = useState<unknown>(null)
  const entries = q.data ?? []
  const revocable = entries.some((e) => e.state === 'pending' || e.state === 'in_game')

  async function revoke(entry: string) {
    setBusy(entry)
    setError(null)
    setMsg(null)
    try {
      await post(`/admin/accounts/${accountId}/inbox/${entry}/revoke`, { reason })
      setMsg(t('admin.revokeDone'))
      setReason('')
      await Promise.all([
        qc.invalidateQueries({ queryKey: ['admin-inbox', accountId] }),
        qc.invalidateQueries({ queryKey: ['admin-account', accountId] }),
      ])
    } catch (e) {
      setError(e)
    } finally {
      setBusy(null)
    }
  }

  return (
    <Card>
      <CardHeader><CardTitle className="text-base">{t('admin.inbox')}</CardTitle></CardHeader>
      <CardContent className="grid gap-4">
        {q.isError && <FormError error={q.error} />}
        {q.isPending && <Loading rows={2} />}
        {q.isSuccess && entries.length === 0 && <p className="text-sm text-muted-foreground">{t('admin.inboxEmpty')}</p>}
        {canRevoke && revocable && (
          <div className="grid gap-1.5">
            <Label htmlFor="revoke-reason">{t('admin.revokeReason')}</Label>
            <Input id="revoke-reason" maxLength={500} value={reason} onChange={(e) => setReason(e.target.value)} placeholder={t('admin.revokeReasonPlaceholder')} />
          </div>
        )}
        {msg && <Notice>{msg}</Notice>}
        <FormError error={error} />
        {entries.length > 0 && (
          <ul className="grid gap-2">
            {entries.map((e) => (
              <InboxRow key={e.id} e={e} quiet={!WAITING.includes(e.state)} action={canRevoke && (e.state === 'pending' || e.state === 'in_game') && (
                <Button size="sm" variant="outline" disabled={reason.trim().length < 3 || busy !== null} onClick={() => revoke(e.id)}>
                  <Undo2 /> {t('admin.revoke')}
                </Button>
              )} />
            ))}
          </ul>
        )}
      </CardContent>
    </Card>
  )
}
