import { useQuery, useQueryClient } from '@tanstack/react-query'
import { createFileRoute } from '@tanstack/react-router'
import { Plus, Save, Trash2, Users } from 'lucide-react'
import { useState } from 'react'
import { useTranslation } from 'react-i18next'
import { FormError, Notice } from '@/components/form'
import { Loading } from '@/components/loading'
import { Badge } from '@/components/ui/badge'
import { Button } from '@/components/ui/button'
import { Card, CardContent, CardHeader, CardTitle } from '@/components/ui/card'
import { Input } from '@/components/ui/input'
import { Label } from '@/components/ui/label'
import { api, post } from '@/lib/api'
import { can, usePermissions } from '@/lib/permissions'
import type { Schemas } from '@/lib/session'

export const Route = createFileRoute('/admin/roles')({ component: Roles })

type Role = Schemas['RoleView']

function Roles() {
  const { t } = useTranslation()
  const qc = useQueryClient()
  const me = usePermissions().data
  const roles = useQuery({ queryKey: ['roles'], queryFn: () => api<Role[]>('/admin/roles') })
  const known = useQuery({ queryKey: ['permission-list'], queryFn: () => api<Schemas['PermissionList']>('/admin/permissions'), staleTime: Infinity })
  const [reason, setReason] = useState('')
  const [msg, setMsg] = useState('')
  const [error, setError] = useState<unknown>(null)

  async function act(fn: () => Promise<unknown>, done: string) {
    setError(null)
    setMsg('')
    try {
      await fn()
      setMsg(done)
      await qc.invalidateQueries({ queryKey: ['roles'] })
      await qc.invalidateQueries({ queryKey: ['permissions'] })
      return true
    } catch (e) {
      setError(e)
      return false
    }
  }

  const perms = known.data?.permissions ?? []
  // Without `*` only roles below your own rank and only your own permissions are editable (the server enforces it).
  const isSuper = can(me, '*')
  const myRank = me?.rank ?? 0
  const grantable = (p: string) => isSuper || can(me, p)
  const ctx = { perms, grantable, reason, act }
  return (
    <div className="grid gap-4">
      <h1 className="text-2xl font-semibold">{t('roles.title')}</h1>
      <p className="max-w-2xl text-sm text-muted-foreground">{t('roles.lead')}</p>
      <div className="grid max-w-xl gap-1.5">
        <Label htmlFor="role-reason">{t('admin.reason')}</Label>
        <Input id="role-reason" value={reason} onChange={(e) => setReason(e.target.value)} maxLength={500} />
      </div>
      {msg && <Notice>{msg}</Notice>}
      <FormError error={error} />
      {(roles.isPending || known.isPending) && <Loading rows={4} />}
      <div className="grid gap-4 lg:grid-cols-2">
        {roles.data?.map((r) => (
          <RoleCard key={r.id + r.rank + r.permissions.join()} role={r} editable={r.id !== 'admin' && (isSuper || r.rank < myRank)} {...ctx} />
        ))}
        {roles.data && <NewRole maxRank={isSuper ? 999 : myRank - 1} {...ctx} />}
      </div>
    </div>
  )
}

interface Ctx {
  perms: string[]
  grantable: (p: string) => boolean
  reason: string
  act: (fn: () => Promise<unknown>, done: string) => Promise<boolean>
}

function PermissionBoxes({ perms, picked, setPicked, grantable, disabled, idPrefix }: { perms: string[]; picked: string[]; setPicked: (p: string[]) => void; grantable: (p: string) => boolean; disabled: boolean; idPrefix: string }) {
  const { t } = useTranslation()
  return (
    <fieldset className="grid gap-2">
      <legend className="mb-1 text-sm font-medium">{t('roles.permissions')}</legend>
      {perms.map((p) => {
        const id = `${idPrefix}-${p}`
        return (
          <div key={p} className="flex items-start gap-2.5">
            <input
              id={id}
              type="checkbox"
              className="mt-0.5 size-4 accent-[var(--accent-primary)]"
              checked={picked.includes(p)}
              disabled={disabled || !grantable(p)}
              onChange={(e) => setPicked(e.target.checked ? [...picked, p] : picked.filter((x) => x !== p))}
            />
            <label htmlFor={id} className="grid text-sm leading-tight">
              <span>{t(`roles.perm.${p.replace('.', '_')}`, { defaultValue: p })}</span>
              <span className="text-xs text-muted-foreground">{t(`roles.permHint.${p.replace('.', '_')}`, { defaultValue: '' })}</span>
            </label>
          </div>
        )
      })}
    </fieldset>
  )
}

function RoleCard({ role, editable, perms, grantable, reason, act }: { role: Role; editable: boolean } & Ctx) {
  const { t } = useTranslation()
  const [name, setName] = useState(role.name)
  const [rank, setRank] = useState(role.rank)
  const [picked, setPicked] = useState(role.permissions)
  const [confirm, setConfirm] = useState(false)
  const all = role.permissions.includes('*')
  const dirty = name !== role.name || rank !== role.rank || [...picked].sort().join() !== [...role.permissions].sort().join()
  const reasonOk = reason.trim().length >= 3
  return (
    <Card>
      <CardHeader>
        <CardTitle className="flex flex-wrap items-center gap-2 text-base">
          {role.name}
          <code className="text-xs font-normal text-muted-foreground">{role.id}</code>
          {role.builtin && <Badge variant="secondary">{t('roles.builtin')}</Badge>}
          <span className="ml-auto inline-flex items-center gap-1 text-sm font-normal text-muted-foreground">
            <Users className="size-4" aria-hidden /> {t('roles.members', { count: role.members })}
          </span>
        </CardTitle>
      </CardHeader>
      <CardContent className="grid gap-4">
        {all ? (
          <p className="text-sm text-muted-foreground">{t('roles.everything')}</p>
        ) : (
          <>
            <div className="grid grid-cols-[1fr_6rem] gap-3">
              <div className="grid gap-1.5">
                <Label htmlFor={`${role.id}-name`}>{t('roles.name')}</Label>
                <Input id={`${role.id}-name`} value={name} disabled={!editable} onChange={(e) => setName(e.target.value)} maxLength={60} />
              </div>
              <div className="grid gap-1.5">
                <Label htmlFor={`${role.id}-rank`}>{t('roles.rank')}</Label>
                <Input id={`${role.id}-rank`} type="number" inputMode="numeric" min={1} max={999} value={rank} disabled={!editable} onChange={(e) => setRank(Number(e.target.value))} />
              </div>
            </div>
            <PermissionBoxes perms={perms} picked={picked} setPicked={setPicked} grantable={grantable} disabled={!editable} idPrefix={role.id} />
            {editable && (
              <div className="flex flex-wrap items-center gap-2">
                <Button size="sm" disabled={!dirty || !reasonOk}
                  onClick={() => act(() => api(`/admin/roles/${role.id}`, { method: 'PUT', body: { name, rank, permissions: picked, reason } }), t('admin.saved'))}>
                  <Save /> {t('common.save')}
                </Button>
                {!role.builtin && role.members === 0 && !confirm && (
                  <Button size="sm" variant="ghost" className="text-destructive sm:ml-auto" onClick={() => setConfirm(true)}>
                    <Trash2 /> {t('roles.delete')}
                  </Button>
                )}
                {confirm && (
                  <div className="flex flex-wrap items-center gap-2 sm:ml-auto" role="group" aria-label={t('roles.delete')}>
                    <Button size="sm" variant="outline" onClick={() => setConfirm(false)}>{t('common.cancel')}</Button>
                    <Button size="sm" variant="destructive" disabled={!reasonOk}
                      onClick={() => act(() => api(`/admin/roles/${role.id}`, { method: 'DELETE', body: { reason } }), t('roles.deleted', { name: role.name }))}>
                      <Trash2 /> {t('roles.deleteNow')}
                    </Button>
                  </div>
                )}
              </div>
            )}
            {!editable && <p className="text-xs text-muted-foreground">{t('roles.notYours')}</p>}
          </>
        )}
      </CardContent>
    </Card>
  )
}

function NewRole({ maxRank, perms, grantable, reason, act }: { maxRank: number } & Ctx) {
  const { t } = useTranslation()
  const [id, setId] = useState('')
  const [name, setName] = useState('')
  const [rank, setRank] = useState(Math.min(100, maxRank))
  const [picked, setPicked] = useState<string[]>([])
  const idOk = /^[a-z][a-z0-9_-]{0,31}$/.test(id)
  if (maxRank < 1) return null
  return (
    <Card className="border-dashed">
      <CardHeader><CardTitle className="text-base">{t('roles.new')}</CardTitle></CardHeader>
      <CardContent>
        <form
          className="grid gap-4"
          onSubmit={async (e) => {
            e.preventDefault()
            if (await act(() => post('/admin/roles', { id, name, rank, permissions: picked, reason }), t('roles.created', { name }))) {
              setId('')
              setName('')
              setPicked([])
            }
          }}
        >
          <div className="grid gap-3 sm:grid-cols-[1fr_1fr_6rem]">
            <div className="grid gap-1.5">
              <Label htmlFor="new-role-name">{t('roles.name')}</Label>
              <Input id="new-role-name" value={name} onChange={(e) => setName(e.target.value)} maxLength={60} placeholder={t('roles.namePlaceholder')} />
            </div>
            <div className="grid gap-1.5">
              <Label htmlFor="new-role-id">{t('roles.id')}</Label>
              <Input id="new-role-id" value={id} onChange={(e) => setId(e.target.value.toLowerCase())} maxLength={32} placeholder="event" className="font-mono" aria-invalid={id !== '' && !idOk} spellCheck={false} />
            </div>
            <div className="grid gap-1.5">
              <Label htmlFor="new-role-rank">{t('roles.rank')}</Label>
              <Input id="new-role-rank" type="number" inputMode="numeric" min={1} max={maxRank} value={rank} onChange={(e) => setRank(Number(e.target.value))} />
            </div>
          </div>
          <p className="text-xs text-muted-foreground">{t('roles.rankHint', { max: maxRank })}</p>
          <PermissionBoxes perms={perms} picked={picked} setPicked={setPicked} grantable={grantable} disabled={false} idPrefix="new-role" />
          <Button type="submit" className="justify-self-start" disabled={!idOk || !name.trim() || reason.trim().length < 3}>
            <Plus /> {t('roles.create')}
          </Button>
        </form>
      </CardContent>
    </Card>
  )
}
