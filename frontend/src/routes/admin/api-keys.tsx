import { useQuery, useQueryClient } from '@tanstack/react-query'
import { createFileRoute } from '@tanstack/react-router'
import { Check, Copy, KeyRound, Plus } from 'lucide-react'
import { useId, useState } from 'react'
import { useTranslation } from 'react-i18next'
import { selectClass } from '@/components/database/toolbar'
import { FormError } from '@/components/form'
import { Loading } from '@/components/loading'
import { ReauthForm } from '@/components/reauth-form'
import { Button } from '@/components/ui/button'
import { Card, CardContent, CardHeader, CardTitle } from '@/components/ui/card'
import { Input } from '@/components/ui/input'
import { Label } from '@/components/ui/label'
import { ApiError, api, post } from '@/lib/api'
import { useDateTime } from '@/lib/seasons'
import type { Schemas } from '@/lib/session'
import { cn } from '@/lib/utils'

export const Route = createFileRoute('/admin/api-keys')({ component: ApiKeys })

type View = Schemas['ApiKeysView']
type Key = Schemas['ApiKeyView']
const EXPIRY = [30, 90, 365, 0] as const

function ApiKeys() {
  const { t } = useTranslation()
  const q = useQuery({ queryKey: ['admin-api-keys'], queryFn: () => api<View>('/admin/api-keys') })
  const [created, setCreated] = useState<Schemas['CreatedKey'] | null>(null)
  return (
    <div className="grid gap-6">
      <div className="grid gap-1">
        <h1 className="text-2xl font-semibold tracking-tight">{t('apiKeys.title')}</h1>
        <p className="text-sm text-muted-foreground">{t('apiKeys.lead')}</p>
      </div>
      <FormError error={q.error} />
      {q.isPending && <Loading rows={2} />}
      {created && <NewKey created={created} onClose={() => setCreated(null)} />}
      {q.data && !created && <CreateForm view={q.data} onCreated={setCreated} />}
      {q.data && (
        <Card>
          <CardHeader><CardTitle className="text-base">{t('apiKeys.keys')}</CardTitle></CardHeader>
          <CardContent>
            {q.data.keys.length === 0 ? (
              <p className="text-sm text-muted-foreground">{t('apiKeys.none')}</p>
            ) : (
              <ul className="grid divide-y">
                {q.data.keys.map((k) => <KeyRow key={k.id} k={k} />)}
              </ul>
            )}
          </CardContent>
        </Card>
      )}
    </div>
  )
}

function CreateForm({ view, onCreated }: { view: View; onCreated: (k: Schemas['CreatedKey']) => void }) {
  const { t } = useTranslation()
  const id = useId()
  const qc = useQueryClient()
  const [name, setName] = useState('')
  const [scopes, setScopes] = useState<string[]>(['mcp:read'])
  const [tier, setTier] = useState('standard')
  const [days, setDays] = useState<number>(90)
  const [busy, setBusy] = useState(false)
  const [error, setError] = useState<unknown>(null)
  const [reauth, setReauth] = useState(false)

  async function create() {
    setBusy(true)
    setError(null)
    try {
      const k = await post<Schemas['CreatedKey']>('/admin/api-keys', { name, scopes, tier, expires_days: days || null })
      await qc.invalidateQueries({ queryKey: ['admin-api-keys'] })
      onCreated(k)
    } catch (e) {
      if (e instanceof ApiError && e.code === 'reauth_required') setReauth(true)
      else setError(e)
    } finally {
      setBusy(false)
    }
  }

  // Writing needs the endpoint, which reading opens: ticking "write" ticks "read", unticking "read" unticks "write".
  function toggle(scope: string, on: boolean) {
    let next = on ? [...scopes, scope] : scopes.filter((s) => s !== scope)
    if (on && scope === 'mcp:write') next = [...next, 'mcp:read']
    if (!on && scope === 'mcp:read') next = next.filter((s) => s !== 'mcp:write')
    setScopes([...new Set(next)])
  }

  return (
    <Card>
      <CardHeader><CardTitle className="text-base">{t('apiKeys.new')}</CardTitle></CardHeader>
      <CardContent>
        {reauth ? (
          <ReauthForm back="/admin/api-keys" onCancel={() => setReauth(false)}
            onDone={() => { setReauth(false); void create() }} />
        ) : (
          <form className="grid gap-4" onSubmit={(e) => { e.preventDefault(); void create() }}>
            <div className="grid max-w-md gap-1.5">
              <Label htmlFor={`${id}-name`}>{t('apiKeys.name')}</Label>
              <Input id={`${id}-name`} maxLength={100} required value={name} placeholder={t('apiKeys.namePlaceholder')}
                onChange={(e) => setName(e.target.value)} />
            </div>
            <fieldset className="grid gap-2">
              <legend className="mb-1 text-sm font-medium">{t('apiKeys.scopes')}</legend>
              {view.scopes.map((s) => (
                <label key={s} className="flex items-start gap-2 text-sm">
                  <input type="checkbox" className="mt-1" checked={scopes.includes(s)} onChange={(e) => toggle(s, e.target.checked)} />
                  <span className="grid">
                    <code className="text-xs">{s}</code>
                    <span className="text-muted-foreground">{t(`apiKeys.scope.${s.replace(':', '_')}`, { defaultValue: s })}</span>
                  </span>
                </label>
              ))}
            </fieldset>
            <div className="flex flex-wrap gap-4">
              <div className="grid gap-1.5">
                <Label htmlFor={`${id}-tier`}>{t('apiKeys.tier')}</Label>
                <select id={`${id}-tier`} className={selectClass} value={tier} onChange={(e) => setTier(e.target.value)}>
                  {view.tiers.map((x) => (
                    <option key={x.id} value={x.id}>{t(`apiKeys.tiers.${x.id}`, { defaultValue: x.id })} · {t('apiKeys.perMinute', { n: x.per_minute })}</option>
                  ))}
                </select>
              </div>
              <div className="grid gap-1.5">
                <Label htmlFor={`${id}-exp`}>{t('apiKeys.expires')}</Label>
                <select id={`${id}-exp`} className={selectClass} value={days} onChange={(e) => setDays(Number(e.target.value))}>
                  {EXPIRY.map((d) => <option key={d} value={d}>{d ? t('apiKeys.days', { count: d }) : t('apiKeys.never')}</option>)}
                </select>
              </div>
            </div>
            <FormError error={error} />
            <Button type="submit" className="justify-self-start" disabled={busy || !name.trim() || scopes.length === 0}>
              <Plus /> {t('apiKeys.create')}
            </Button>
          </form>
        )}
      </CardContent>
    </Card>
  )
}

/** The key, once, with a ready-made client configuration. */
function NewKey({ created, onClose }: { created: Schemas['CreatedKey']; onClose: () => void }) {
  const { t } = useTranslation()
  const [copied, setCopied] = useState<string | null>(null)
  const url = `${window.location.origin}/mcp`
  const config = JSON.stringify(
    { servers: { midgardcp: { type: 'http', url, headers: { Authorization: `Bearer ${created.key}` } } } },
    null,
    2,
  )
  const copy = (what: string, text: string) => void navigator.clipboard.writeText(text).then(() => setCopied(what))
  return (
    <Card className="ring-2 ring-primary">
      <CardHeader><CardTitle className="flex items-center gap-2 text-base"><KeyRound className="size-4 text-accent-ink" aria-hidden="true" /> {t('apiKeys.createdTitle', { name: created.api_key.name })}</CardTitle></CardHeader>
      <CardContent className="grid gap-4 text-sm">
        <p role="alert" className="font-medium">{t('apiKeys.onlyNow')}</p>
        <div className="flex items-center gap-2">
          <code className="min-w-0 flex-1 truncate rounded bg-muted px-2 py-1.5 font-mono text-xs" aria-label={t('apiKeys.key')}>{created.key}</code>
          <Button variant="outline" size="sm" onClick={() => copy('key', created.key)}>
            {copied === 'key' ? <Check /> : <Copy />} {copied === 'key' ? t('donate.copied') : t('donate.copy')}
          </Button>
        </div>
        <div className="grid gap-1.5">
          <span className="text-muted-foreground">{t('apiKeys.configHint')}</span>
          <pre className="overflow-x-auto rounded bg-muted px-3 py-2 font-mono text-xs">{config}</pre>
          <Button variant="outline" size="sm" className="justify-self-start" onClick={() => copy('config', config)}>
            {copied === 'config' ? <Check /> : <Copy />} {copied === 'config' ? t('donate.copied') : t('apiKeys.copyConfig')}
          </Button>
        </div>
        <Button className="justify-self-start" onClick={onClose}>{t('apiKeys.stored')}</Button>
      </CardContent>
    </Card>
  )
}

function KeyRow({ k }: { k: Key }) {
  const { t } = useTranslation()
  const when = useDateTime()
  const qc = useQueryClient()
  const [confirming, setConfirming] = useState(false)
  const [busy, setBusy] = useState(false)
  const [error, setError] = useState<unknown>(null)
  async function revoke() {
    setBusy(true)
    setError(null)
    try {
      await api(`/admin/api-keys/${k.id}`, { method: 'DELETE' })
      await qc.invalidateQueries({ queryKey: ['admin-api-keys'] })
    } catch (e) {
      setError(e)
    } finally {
      setBusy(false)
      setConfirming(false)
    }
  }
  const active = k.state === 'active'
  return (
    <li className={cn('grid gap-1.5 py-3 text-sm', !active && 'opacity-60')}>
      <div className="flex flex-wrap items-center gap-x-3 gap-y-1">
        <span className="font-medium">{k.name}</span>
        <code className="font-mono text-xs text-muted-foreground">mcp_{k.prefix}_…</code>
        <span className={cn('rounded-full px-2 py-0.5 text-xs', active ? 'bg-primary/15 text-accent-ink' : 'bg-muted text-muted-foreground')}>
          {t(`apiKeys.state.${k.state}`)}
        </span>
        <span className="flex gap-1">{k.scopes.map((s) => <code key={s} className="rounded bg-muted px-1.5 py-0.5 text-xs">{s}</code>)}</span>
        <span className="text-xs text-muted-foreground">{t(`apiKeys.tiers.${k.tier}`, { defaultValue: k.tier })}</span>
      </div>
      <p className="text-xs text-muted-foreground">
        {t('apiKeys.createdAt', { when: when(k.created_at) })}
        {' · '}{k.expires_at ? t('apiKeys.expiresAt', { when: when(k.expires_at) }) : t('apiKeys.noExpiry')}
        {' · '}{k.last_used_at ? t('apiKeys.lastUsed', { when: when(k.last_used_at) }) : t('apiKeys.neverUsed')}
      </p>
      <FormError error={error} />
      {active && (confirming ? (
        <div className="flex gap-2">
          <Button variant="destructive" size="sm" disabled={busy} onClick={() => void revoke()}>{t('apiKeys.revokeNow')}</Button>
          <Button variant="ghost" size="sm" disabled={busy} onClick={() => setConfirming(false)}>{t('common.cancel')}</Button>
        </div>
      ) : (
        <Button variant="outline" size="sm" className="justify-self-start" onClick={() => setConfirming(true)}>{t('apiKeys.revoke')}</Button>
      ))}
    </li>
  )
}
