import { useQuery, useQueryClient } from '@tanstack/react-query'
import { createFileRoute, Link, useNavigate } from '@tanstack/react-router'
import { Ban, CheckCheck, ChevronLeft, ChevronRight, Cpu, Lock, Search, ShieldAlert, Timer, Undo2 } from 'lucide-react'
import { useState } from 'react'
import { useTranslation } from 'react-i18next'
import { FormError, Notice } from '@/components/form'
import { Loading } from '@/components/loading'
import { Badge } from '@/components/ui/badge'
import { Button } from '@/components/ui/button'
import { Card, CardContent, CardHeader, CardTitle } from '@/components/ui/card'
import { Input } from '@/components/ui/input'
import { Label } from '@/components/ui/label'
import { Segmented } from '@/components/ui/segmented'
import { api, ApiError, post } from '@/lib/api'
import { can, usePermissions } from '@/lib/permissions'
import { useRealm } from '@/lib/realm'
import type { Schemas } from '@/lib/session'
import { useSite } from '@/lib/site'

type Tab = 'flags' | 'bans'
type State = 'open' | 'banned' | 'cleared' | 'all'
const STATES: readonly State[] = ['open', 'banned', 'cleared', 'all']

export const Route = createFileRoute('/admin/anticheat')({
  validateSearch: (s: Record<string, unknown>): { account?: number; tab?: Tab } => ({
    account: Number.isInteger(Number(s.account)) && Number(s.account) > 0 ? Number(s.account) : undefined,
    tab: s.tab === 'bans' ? 'bans' : undefined,
  }),
  component: AntiCheat,
})

/** Machine ids are 64 hex characters; the first 12 tell machines apart on screen, the title has all of it. */
function MachineId({ id }: { id: string }) {
  return <code className="font-mono text-xs" title={id}>{id.slice(0, 12)}…</code>
}

function AntiCheat() {
  const { t } = useTranslation()
  const realm = useRealm().realm
  const on = useSite().data?.features?.odinguard
  const me = usePermissions().data
  const { account, tab = 'flags' } = Route.useSearch()
  const navigate = useNavigate({ from: Route.fullPath })
  const qc = useQueryClient()
  const [reason, setReason] = useState('')
  const [lookup, setLookup] = useState(account ? String(account) : '')
  const [msg, setMsg] = useState('')
  const [error, setError] = useState<unknown>(null)
  const reasonOk = reason.trim().length >= 3
  const write = can(me, 'game.ban')

  async function act(fn: () => Promise<unknown>, done: string) {
    setError(null)
    setMsg('')
    try {
      await fn()
      setMsg(done)
      await qc.invalidateQueries({ queryKey: ['og', realm?.id] })
    } catch (e) {
      setError(e)
    }
  }
  const open = (id: number) => {
    setLookup(String(id))
    navigate({ search: (s) => ({ ...s, account: id }) })
  }

  if (!realm) return null
  if (on === false) {
    return (
      <div className="grid gap-4">
        <h1 className="text-2xl font-semibold">{t('anticheat.title')}</h1>
        <Notice>{t('anticheat.off')} <Link to="/admin/modules" className="underline underline-offset-4">{t('modules.title')}</Link></Notice>
      </div>
    )
  }
  return (
    <div className="grid gap-4">
      <h1 className="text-2xl font-semibold">{t('anticheat.title')} · {realm.name}</h1>
      <p className="max-w-2xl text-sm text-muted-foreground">{t('anticheat.lead')}</p>

      <Card>
        <CardContent className="grid gap-4 sm:grid-cols-[minmax(0,14rem)_minmax(0,1fr)]">
          <form
            className="grid gap-1.5"
            onSubmit={(e) => {
              e.preventDefault()
              const id = Number(lookup)
              if (Number.isInteger(id) && id > 0) open(id)
            }}
          >
            <Label htmlFor="og-account">{t('anticheat.accountId')}</Label>
            <div className="flex gap-2">
              <Input id="og-account" inputMode="numeric" value={lookup} onChange={(e) => setLookup(e.target.value.replace(/\D/g, ''))} placeholder="2000001" className="font-mono tabular-nums" />
              <Button type="submit" variant="outline" size="icon" aria-label={t('anticheat.lookup')} disabled={!lookup}><Search /></Button>
            </div>
          </form>
          {write && (
            <div className="grid gap-1.5">
              <Label htmlFor="og-reason">{t('admin.reason')}</Label>
              <Input id="og-reason" value={reason} onChange={(e) => setReason(e.target.value)} maxLength={500} placeholder={t('anticheat.reasonPlaceholder')} />
            </div>
          )}
        </CardContent>
      </Card>

      {msg && <Notice>{msg}</Notice>}
      <FormError error={error} />

      {account && <AccountPanel realmId={realm.id} accountId={account} write={write} reasonOk={reasonOk} reason={reason} act={act} open={open} />}

      <Segmented
        label={t('anticheat.title')}
        value={tab}
        onChange={(v) => navigate({ search: (s) => ({ ...s, tab: v === 'flags' ? undefined : v }) })}
        options={[{ value: 'flags', label: t('anticheat.flags') }, { value: 'bans', label: t('anticheat.bans') }]}
        className="self-start"
      />
      {tab === 'flags'
        ? <Flags realmId={realm.id} write={write} reasonOk={reasonOk} reason={reason} act={act} open={open} />
        : <Bans realmId={realm.id} write={write} reasonOk={reasonOk} reason={reason} act={act} />}
    </div>
  )
}

type Act = (fn: () => Promise<unknown>, done: string) => Promise<void>
type Shared = { realmId: string; write: boolean; reasonOk: boolean; reason: string; act: Act }

function Missing({ error }: { error: unknown }) {
  const { t } = useTranslation()
  if (error instanceof ApiError && error.code === 'odinguard_missing') {
    return <p className="p-6 text-sm text-muted-foreground">{t('anticheat.missing')}</p>
  }
  return <FormError error={error} />
}

function Flags({ realmId, write, reasonOk, reason, act, open }: Shared & { open: (id: number) => void }) {
  const { t } = useTranslation()
  const [state, setState] = useState<State>('open')
  const [page, setPage] = useState(1)
  const q = useQuery({
    queryKey: ['og', realmId, 'flags', state, page],
    queryFn: () => api<Schemas['OgFlagPage']>(`/admin/realms/${realmId}/odinguard/flags?state=${state}&page=${page}`),
    placeholderData: (prev) => prev,
  })
  const pages = q.data ? Math.max(1, Math.ceil(q.data.total / q.data.per_page)) : 1
  return (
    <Card className="gap-0 overflow-hidden py-0">
      <div className="flex flex-wrap items-center gap-3 border-b px-4 py-3">
        <Segmented
          label={t('anticheat.state')}
          value={state}
          onChange={(v) => { setState(v); setPage(1) }}
          options={STATES.map((s) => ({ value: s, label: t(`anticheat.states.${s}`) }))}
        />
        {q.data && <span className="ml-auto text-sm text-muted-foreground tabular-nums">{t('anticheat.total', { count: q.data.total })}</span>}
      </div>
      {q.isPending && <Loading rows={3} />}
      <Missing error={q.error} />
      {q.data?.flags.length === 0 && <p className="p-6 text-sm text-muted-foreground">{t('anticheat.noFlags')}</p>}
      <ul className="divide-y">
        {q.data?.flags.map((f) => (
          <li key={f.id} className="grid gap-1 px-4 py-3 sm:grid-cols-[9.5rem_minmax(0,1fr)_auto] sm:items-center sm:gap-4">
            <span className="font-mono text-xs text-muted-foreground tabular-nums">{f.time.replace('T', ' ')}</span>
            <div className="min-w-0">
              <p className="flex flex-wrap items-center gap-2 text-sm">
                <Badge variant={f.ban ? 'destructive' : 'secondary'}>{f.rule}</Badge>
                <span className="tabular-nums text-muted-foreground">{t('anticheat.score', { score: f.score })}</span>
                <button type="button" className="font-medium underline-offset-4 hover:underline" onClick={() => open(f.account_id)}>
                  {f.char_name || '–'} <span className="font-normal text-muted-foreground">#{f.account_id}</span>
                </button>
                {f.state !== 'open' && <Badge variant="outline">{t(`anticheat.states.${f.state}`, { defaultValue: f.state })}</Badge>}
              </p>
              {f.detail && <p className="truncate text-sm text-muted-foreground" title={f.detail}>{f.detail}</p>}
            </div>
            {write && f.state === 'open' && (
              <Button size="sm" variant="outline" className="justify-self-start" disabled={!reasonOk} title={reasonOk ? undefined : t('anticheat.reasonFirst')}
                onClick={() => act(() => post(`/admin/realms/${realmId}/odinguard/flags/${f.id}/clear`, { reason }), t('anticheat.clearedMsg'))}>
                <CheckCheck /> {t('anticheat.clear')}
              </Button>
            )}
          </li>
        ))}
      </ul>
      {pages > 1 && (
        <div className="flex items-center justify-end gap-2 border-t px-4 py-2 text-sm tabular-nums">
          <Button size="icon" variant="ghost" aria-label={t('anticheat.prev')} disabled={page <= 1} onClick={() => setPage(page - 1)}><ChevronLeft /></Button>
          {t('anticheat.page', { page, pages })}
          <Button size="icon" variant="ghost" aria-label={t('anticheat.next')} disabled={page >= pages} onClick={() => setPage(page + 1)}><ChevronRight /></Button>
        </div>
      )}
    </Card>
  )
}

function BanLine({ b }: { b: Schemas['OgBan'] }) {
  const { t } = useTranslation()
  return (
    <span className="flex flex-wrap items-center gap-2 text-sm">
      {b.expires
        ? <Badge variant="secondary" className="tabular-nums">{t('admin.until', { when: b.expires.replace('T', ' ') })}</Badge>
        : <Badge variant="destructive">{t('ipban.forever')}</Badge>}
      <span className="min-w-0 truncate text-muted-foreground" title={b.reason}>{b.reason || '–'}</span>
      {b.banned_by && <span className="text-xs text-muted-foreground">· {b.banned_by}</span>}
    </span>
  )
}

function Bans({ realmId, write, reasonOk, reason, act }: Shared) {
  const { t } = useTranslation()
  const q = useQuery({
    queryKey: ['og', realmId, 'bans'],
    queryFn: () => api<Schemas['OgBan'][]>(`/admin/realms/${realmId}/odinguard/bans`),
  })
  return (
    <Card className="gap-0 overflow-hidden py-0">
      {q.isPending && <Loading rows={3} />}
      <Missing error={q.error} />
      {q.data?.length === 0 && <p className="p-6 text-sm text-muted-foreground">{t('anticheat.noBans')}</p>}
      <ul className="divide-y">
        {q.data?.map((b) => (
          <li key={b.id} className="flex flex-wrap items-center gap-x-4 gap-y-2 px-4 py-3">
            <MachineId id={b.unique_id} />
            <span className="font-mono text-xs text-muted-foreground tabular-nums">{b.created.replace('T', ' ')}</span>
            <div className="min-w-0 flex-1"><BanLine b={b} /></div>
            {write && (
              <Button size="sm" variant="outline" disabled={!reasonOk} title={reasonOk ? undefined : t('anticheat.reasonFirst')}
                onClick={() => act(() => post(`/admin/realms/${realmId}/odinguard/bans/${b.id}/lift`, { reason }), t('anticheat.liftedMsg'))}>
                <Undo2 /> {t('admin.unban')}
              </Button>
            )}
          </li>
        ))}
      </ul>
    </Card>
  )
}

function AccountPanel({ realmId, accountId, write, reasonOk, reason, act, open }: Shared & { accountId: number; open: (id: number) => void }) {
  const { t } = useTranslation()
  const q = useQuery({
    queryKey: ['og', realmId, 'account', accountId],
    queryFn: () => api<Schemas['OgAccount']>(`/admin/realms/${realmId}/odinguard/accounts/${accountId}`),
  })
  const a = q.data
  const ban = (machine: string, days: number | null) =>
    act(
      () => post(`/admin/realms/${realmId}/odinguard/machines/${machine}/ban`, { reason, days, kick: true }),
      t('anticheat.bannedMsg', { machine: machine.slice(0, 12) }),
    )
  return (
    <Card>
      <CardHeader>
        <CardTitle className="flex flex-wrap items-center gap-2 text-base">
          <ShieldAlert className="size-4 text-muted-foreground" aria-hidden />
          {a?.userid ?? t('anticheat.unknownAccount')} <span className="font-normal text-muted-foreground">#{accountId}</span>
          {a?.gm && <Badge variant="outline">GM</Badge>}
          {a && a.open_flags > 0 && <Badge variant="destructive">{t('anticheat.openFlags', { count: a.open_flags })}</Badge>}
        </CardTitle>
      </CardHeader>
      <CardContent className="grid gap-5 text-sm">
        {q.isPending && <Loading rows={2} />}
        <Missing error={q.error} />
        {a && (
          <>
            <section className="grid gap-2">
              <h2 className="font-medium">{t('anticheat.machines')}</h2>
              {a.machines.length === 0 && <p className="text-muted-foreground">{t('anticheat.noMachines')}</p>}
              <ul className="grid gap-2">
                {a.machines.map((m) => (
                  <li key={m.unique_id} className="grid gap-2 rounded-lg border p-3">
                    <p className="flex flex-wrap items-center gap-x-3 gap-y-1">
                      <Cpu className="size-4 text-muted-foreground" aria-hidden />
                      <MachineId id={m.unique_id} />
                      {m.locked && <Badge variant="outline"><Lock className="size-3" aria-hidden /> {t('anticheat.locked')}</Badge>}
                      <span className="text-muted-foreground tabular-nums">{t('anticheat.lastSeen', { when: m.last_seen.replace('T', ' ') })}</span>
                      <span className="font-mono text-xs text-muted-foreground">{m.last_ip}</span>
                      {m.build && <span className="text-xs text-muted-foreground">{t('anticheat.build', { build: m.build })}</span>}
                    </p>
                    {m.bans.map((b) => (
                      <div key={b.id} className="flex flex-wrap items-center gap-2">
                        <Ban className="size-4 text-destructive" aria-hidden />
                        <BanLine b={b} />
                      </div>
                    ))}
                    {write && m.bans.length === 0 && (
                      <div className="flex flex-wrap gap-2">
                        {[7, 30].map((d) => (
                          <Button key={d} size="sm" variant="outline" disabled={!reasonOk} title={reasonOk ? undefined : t('anticheat.reasonFirst')} onClick={() => ban(m.unique_id, d)}>
                            <Timer /> {t('anticheat.banDays', { count: d })}
                          </Button>
                        ))}
                        <Button size="sm" variant="destructive" disabled={!reasonOk} title={reasonOk ? undefined : t('anticheat.reasonFirst')} onClick={() => ban(m.unique_id, null)}>
                          <Ban /> {t('anticheat.banForever')}
                        </Button>
                      </div>
                    )}
                  </li>
                ))}
              </ul>
            </section>

            {a.related.length > 0 && (
              <section className="grid gap-2">
                <h2 className="font-medium">{t('anticheat.related')}</h2>
                <p className="text-xs text-muted-foreground">{t('anticheat.relatedHint')}</p>
                <ul className="flex flex-wrap gap-2">
                  {a.related.map((r) => (
                    <li key={r.account_id}>
                      <Button size="sm" variant="outline" onClick={() => open(r.account_id)}>
                        {r.userid ?? '–'} <span className="text-muted-foreground">#{r.account_id}</span>
                        <Badge variant="secondary">{t(`anticheat.why.${r.why}`, { defaultValue: r.why })}</Badge>
                        {r.gm && <Badge variant="outline">GM</Badge>}
                      </Button>
                    </li>
                  ))}
                </ul>
              </section>
            )}

            <section className="grid gap-2">
              <h2 className="font-medium">{t('anticheat.events')}</h2>
              {a.events.length === 0 && <p className="text-muted-foreground">{t('anticheat.noEvents')}</p>}
              <ul className="grid gap-1">
                {a.events.slice(0, 20).map((e) => (
                  <li key={e.id} className="grid gap-x-3 sm:grid-cols-[9.5rem_minmax(0,1fr)]">
                    <span className="font-mono text-xs text-muted-foreground tabular-nums">{e.time.replace('T', ' ')}</span>
                    <span className="min-w-0 truncate" title={e.detail}>
                      <span className="font-medium">{e.kind}</span>
                      {e.char_name && <span className="text-muted-foreground"> · {e.char_name}</span>}
                      {e.detail && <span className="text-muted-foreground"> · {e.detail}</span>}
                      {e.action && <Badge variant="outline" className="ml-2">{e.action}</Badge>}
                    </span>
                  </li>
                ))}
              </ul>
            </section>
          </>
        )}
      </CardContent>
    </Card>
  )
}
