import { useQuery, useQueryClient } from '@tanstack/react-query'
import { createFileRoute, useNavigate } from '@tanstack/react-router'
import { Check, Fingerprint, Link2, LogOut, Plus, Save, ShieldOff, ShieldPlus, Trash2, Unlink } from 'lucide-react'
import { QRCodeSVG } from 'qrcode.react'
import { useState } from 'react'
import { useTranslation } from 'react-i18next'
import { Field, FormError, Notice, Page } from '@/components/form'
import { OAuthError, ProviderIcon } from '@/components/provider-buttons'
import { ReauthForm } from '@/components/reauth-form'
import { Button, buttonVariants } from '@/components/ui/button'
import { Card, CardContent, CardHeader, CardTitle } from '@/components/ui/card'
import { Input } from '@/components/ui/input'
import { Label } from '@/components/ui/label'
import { ApiError, api, del, post } from '@/lib/api'
import { oauthSearch, providerName, startUrl, useAuthOptions, useIdentities } from '@/lib/auth'
import { cancelled, createPasskey, deviceName, passkeysSupported } from '@/lib/passkey'
import { type Schemas, type SessionView, useSession, useSetSession } from '@/lib/session'

export const Route = createFileRoute('/me/security')({ validateSearch: oauthSearch, component: Security })

const BACK = '/me/security'

function Security() {
  const { t } = useTranslation()
  return (
    <Page title={t('security.title')}>
      <SignInMethods />
      <Passkeys />
      <TwoFactor />
      <PasswordForm />
      <OtherSessions />
    </Page>
  )
}

/** Runs an action; when the server wants a fresh confirmation first, `asking` holds it until the user confirms. */
function useGuard() {
  const [asking, setAsking] = useState<(() => Promise<void>) | null>(null)
  const [error, setError] = useState<unknown>(null)
  async function guarded(action: () => Promise<void>) {
    setError(null)
    try {
      await action()
    } catch (err) {
      if (err instanceof ApiError && err.code === 'reauth_required') setAsking(() => action)
      else setError(err)
    }
  }
  const reauth = asking && (
    <ReauthForm
      back={BACK}
      onDone={() => {
        setAsking(null)
        void guarded(asking)
      }}
      onCancel={() => setAsking(null)}
    />
  )
  return { guarded, reauth, error, setError }
}

/** Linked provider accounts: each one is a way to sign in. */
function SignInMethods() {
  const { t, i18n } = useTranslation()
  const search = Route.useSearch()
  const navigate = useNavigate()
  const qc = useQueryClient()
  const options = useAuthOptions().data
  const identities = useIdentities().data
  const { guarded, reauth, error } = useGuard()
  // Back from a link attempt that needs a fresh confirmation: confirm, then go on to the provider.
  const linkAfterReauth = search.oauth_error === 'reauth_required' && search.provider
  if (!options || options.providers.length === 0) return null
  const linked = new Map((identities ?? []).map((i) => [i.provider, i]))
  const date = (s: string) => new Date(s).toLocaleDateString(i18n.language, { dateStyle: 'medium' })

  return (
    <Card>
      <CardHeader>
        <CardTitle className="text-base">{t('security.signInMethods')}</CardTitle>
      </CardHeader>
      <CardContent className="grid gap-4">
        <p className="text-sm text-muted-foreground">{t('security.signInMethodsLead')}</p>
        {linkAfterReauth ? (
          <ReauthForm
            // Confirming through a provider comes back straight into the link it was for.
            back={startUrl(linkAfterReauth, 'link', BACK)}
            onDone={() => {
              window.location.href = startUrl(linkAfterReauth, 'link', BACK)
            }}
            onCancel={() => void navigate({ to: BACK, search: {}, replace: true })}
          />
        ) : (
          <OAuthError code={search.oauth_error} provider={search.provider} />
        )}
        {reauth || (
          <ul className="divide-y rounded-lg border">
            {options.providers.map((p) => {
              const i = linked.get(p)
              return (
                <li key={p} className="flex flex-wrap items-center gap-3 px-4 py-3">
                  <ProviderIcon provider={p} className="size-5 shrink-0" />
                  <div className="min-w-0 flex-1">
                    <p className="text-sm font-medium">{providerName(p)}</p>
                    <p className="truncate text-xs text-muted-foreground">
                      {!i
                        ? t('security.notLinked')
                        : i.display_name || i.email
                          ? t('security.linkedAs', { who: i.display_name || i.email, date: date(i.last_used_at) })
                          : t('security.linked', { date: date(i.last_used_at) })}
                    </p>
                  </div>
                  {i ? (
                    <Button
                      variant="ghost"
                      size="sm"
                      onClick={() => guarded(async () => {
                        await del(`/me/identities/${p}`)
                        await qc.invalidateQueries({ queryKey: ['identities'] })
                      })}
                    >
                      <Unlink /> {t('security.unlink')}
                    </Button>
                  ) : (
                    <a href={startUrl(p, 'link', BACK)} className={buttonVariants({ variant: 'outline', size: 'sm' })}>
                      <Link2 /> {t('security.link')}
                    </a>
                  )}
                </li>
              )
            })}
          </ul>
        )}
        <FormError error={error} />
      </CardContent>
    </Card>
  )
}

/** Passkeys: sign in with the device's lock (fingerprint, face, PIN) instead of password and code. */
function Passkeys() {
  const { t, i18n } = useTranslation()
  const qc = useQueryClient()
  const available = useAuthOptions().data?.passkeys
  const q = useQuery({ queryKey: ['passkeys'], queryFn: () => api<Schemas['PasskeyView'][]>('/me/passkeys'), enabled: !!available })
  const { guarded, reauth, error, setError } = useGuard()
  const [name, setName] = useState(() => (typeof navigator === 'undefined' ? 'Passkey' : deviceName()))
  const [busy, setBusy] = useState(false)
  const [msg, setMsg] = useState('')
  if (!available) return null
  const supported = passkeysSupported()
  const date = (s: string) => new Date(s).toLocaleDateString(i18n.language, { dateStyle: 'medium' })

  async function add() {
    setMsg('')
    setBusy(true)
    try {
      await guarded(async () => {
        const o = await post<Schemas['PasskeyOptions']>('/me/passkeys/options')
        let credential
        try {
          credential = await createPasskey(o.public_key as Record<string, unknown>)
        } catch (e) {
          if (cancelled(e)) return
          throw e
        }
        await post('/me/passkeys', { challenge_id: o.challenge_id, name: name.trim(), credential })
        await qc.invalidateQueries({ queryKey: ['passkeys'] })
        setMsg(t('passkey.added'))
      })
    } finally {
      setBusy(false)
    }
  }

  return (
    <Card>
      <CardHeader>
        <CardTitle className="flex items-center gap-2 text-base"><Fingerprint className="size-4 text-muted-foreground" aria-hidden /> {t('passkey.title')}</CardTitle>
      </CardHeader>
      <CardContent className="grid gap-4">
        <p className="text-sm text-muted-foreground">{t('passkey.lead')}</p>
        {reauth || (
          <>
            {q.data && q.data.length > 0 ? (
              <ul className="divide-y rounded-lg border">
                {q.data.map((p) => (
                  <li key={p.id} className="flex flex-wrap items-center gap-3 px-4 py-3">
                    <Fingerprint className="size-5 shrink-0 text-muted-foreground" aria-hidden />
                    <div className="min-w-0 flex-1">
                      <p className="text-sm font-medium">{p.name}</p>
                      <p className="truncate text-xs text-muted-foreground">
                        {p.synced ? t('passkey.synced') : t('passkey.deviceOnly')} · {t('passkey.created', { date: date(p.created_at) })} ·{' '}
                        {p.last_used_at ? t('passkey.lastUsed', { date: date(p.last_used_at) }) : t('passkey.never')}
                      </p>
                    </div>
                    <Button
                      variant="ghost"
                      size="sm"
                      onClick={() => guarded(async () => {
                        setMsg('')
                        await del(`/me/passkeys/${p.id}`)
                        await qc.invalidateQueries({ queryKey: ['passkeys'] })
                        setMsg(t('passkey.removed'))
                      })}
                    >
                      <Trash2 /> {t('passkey.remove')}
                    </Button>
                  </li>
                ))}
              </ul>
            ) : (
              q.data && <p className="text-sm text-muted-foreground">{t('passkey.none')}</p>
            )}
            {supported ? (
              <form
                className="flex flex-wrap items-end gap-2"
                onSubmit={(e) => {
                  e.preventDefault()
                  setError(null)
                  void add()
                }}
              >
                <div className="grid min-w-40 flex-1 gap-1.5 sm:max-w-xs">
                  <Label htmlFor="passkey-name">{t('passkey.name')}</Label>
                  <Input id="passkey-name" value={name} maxLength={64} onChange={(e) => setName(e.target.value)} placeholder={t('passkey.namePlaceholder')} />
                </div>
                <Button type="submit" disabled={busy || !name.trim()}><Plus /> {t('passkey.add')}</Button>
              </form>
            ) : (
              <p className="text-sm text-muted-foreground">{t('passkey.unsupported')}</p>
            )}
          </>
        )}
        {msg && <Notice>{msg}</Notice>}
        <FormError error={error} />
      </CardContent>
    </Card>
  )
}

function PasswordForm() {
  const { t } = useTranslation()
  const setSession = useSetSession()
  const hasPassword = useSession().data?.account?.has_password ?? true
  const [current, setCurrent] = useState('')
  const [next, setNext] = useState('')
  const [done, setDone] = useState(false)
  const { guarded, reauth, error } = useGuard()
  function submit(e: React.FormEvent) {
    e.preventDefault()
    setDone(false)
    void guarded(async () => {
      setSession(await post<SessionView>('/me/password', hasPassword ? { current, new: next } : { new: next }))
      setCurrent('')
      setNext('')
      setDone(true)
    })
  }
  return (
    <Card>
      <CardHeader>
        <CardTitle className="text-base">{hasPassword ? t('security.changePassword') : t('security.setPassword')}</CardTitle>
      </CardHeader>
      <CardContent>
        {reauth || (
          <form onSubmit={submit} className="grid max-w-md gap-4">
            {!hasPassword && <p className="text-sm text-muted-foreground">{t('security.setPasswordLead')}</p>}
            {hasPassword && (
              <Field id="cur" label={t('auth.currentPassword')} type="password" value={current} onChange={setCurrent} autoComplete="current-password" />
            )}
            <Field id="new" label={t('auth.newPassword')} type="password" value={next} onChange={setNext} autoComplete="new-password" hint={t('auth.passwordHint')} />
            <FormError error={error} />
            {done && <Notice>{t('security.changed')}</Notice>}
            <Button type="submit" className="justify-self-start">
              <Save /> {t('common.save')}
            </Button>
          </form>
        )}
      </CardContent>
    </Card>
  )
}

function OtherSessions() {
  const { t } = useTranslation()
  const [msg, setMsg] = useState<string | null>(null)
  return (
    <div className="flex flex-wrap items-center gap-3">
      <Button variant="outline" onClick={async () => setMsg(t('security.ended', { count: (await del<Schemas['Ended']>('/me/sessions/others')).ended }))}>
        <LogOut /> {t('security.endOthers')}
      </Button>
      {msg && <span className="text-sm text-muted-foreground">{msg}</span>}
    </div>
  )
}

function TwoFactor() {
  const { t } = useTranslation()
  const session = useSession().data
  const setSession = useSetSession()
  const [setup, setSetup] = useState<Schemas['TotpSetup'] | null>(null)
  const [codes, setCodes] = useState<string[] | null>(null)
  const [code, setCode] = useState('')
  const { guarded: withReauth, reauth, error, setError } = useGuard()
  const enabled = session?.account?.has_totp

  async function confirm(e: React.FormEvent) {
    e.preventDefault()
    setError(null)
    try {
      // The server ends every session and issues a new one (with a new CSRF token) for this browser.
      const { recovery_codes, ...fresh } = await post<Schemas['TotpConfirmed']>('/me/totp/confirm', { code })
      setSession(fresh)
      setCodes(recovery_codes)
      setSetup(null)
      setCode('')
    } catch (err) {
      setError(err)
    }
  }

  return (
    <Card>
      <CardHeader>
        <CardTitle className="text-base">{t('security.twoFactor')}</CardTitle>
      </CardHeader>
      <CardContent className="grid gap-4">
        {reauth ? (
          reauth
        ) : codes ? (
          <div className="grid gap-3">
            <Notice>{t('security.recovery')}</Notice>
            <ul className="grid grid-cols-2 gap-2 font-mono text-sm sm:grid-cols-5">
              {codes.map((c) => <li key={c}>{c}</li>)}
            </ul>
          </div>
        ) : setup ? (
          <form onSubmit={confirm} className="grid gap-4">
            <p className="text-sm text-muted-foreground">{t('security.scan')}</p>
            <div className="w-fit rounded-lg bg-white p-3">
              {setup.otpauth_url && <QRCodeSVG value={setup.otpauth_url} size={176} />}
            </div>
            <p className="text-sm">
              {t('security.secret')}: <code className="font-mono break-all">{setup.secret}</code>
            </p>
            <div className="max-w-xs">
              <Field id="totp" label={t('auth.code')} value={code} onChange={setCode} autoComplete="one-time-code" inputMode="numeric" />
            </div>
            <Button type="submit" className="justify-self-start">
              <Check /> {t('auth.confirm')}
            </Button>
          </form>
        ) : enabled ? (
          <div className="flex flex-wrap items-center gap-3">
            <span className="text-sm">{t('security.twoFactorOn')}</span>
            <Button variant="outline" onClick={() => withReauth(async () => {
              setSession(await del<SessionView>('/me/totp'))
            })}>
              <ShieldOff /> {t('security.remove')}
            </Button>
          </div>
        ) : (
          <Button className="justify-self-start" onClick={() => withReauth(async () => setSetup(await post<Schemas['TotpSetup']>('/me/totp/setup')))}>
            <ShieldPlus /> {t('security.start')}
          </Button>
        )}
        <FormError error={error} />
      </CardContent>
    </Card>
  )
}
