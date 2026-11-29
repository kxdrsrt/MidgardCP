import { Link, createFileRoute, useNavigate } from '@tanstack/react-router'
import { Check, Fingerprint, KeyRound, LogIn, MailCheck, RotateCw, WandSparkles } from 'lucide-react'
import { useEffect, useState } from 'react'
import { useTranslation } from 'react-i18next'
import { Field, FormError, Page } from '@/components/form'
import { OAuthError, OrDivider, ProviderButtons } from '@/components/provider-buttons'
import { Button } from '@/components/ui/button'
import { Card, CardContent } from '@/components/ui/card'
import { post } from '@/lib/api'
import { continueAfterSignIn, oauthSearch, useAuthOptions } from '@/lib/auth'
import { cancelled, getPasskey, passkeysSupported } from '@/lib/passkey'
import { type SessionView, useSession, useSetSession } from '@/lib/session'

/** About as long as the server waits between mails to one address. */
const RESEND_SECONDS = 60

export const Route = createFileRoute('/login')({ validateSearch: oauthSearch, component: Login })

function Login() {
  const { t } = useTranslation()
  const navigate = useNavigate()
  const search = Route.useSearch()
  const session = useSession().data
  const setSession = useSetSession()
  const options = useAuthOptions().data
  const [email, setEmail] = useState('')
  const [password, setPassword] = useState('')
  const [code, setCode] = useState('')
  // Sign-in with a link by e-mail instead of the password; `sent` once the mail went out (it also holds a code).
  const [byMail, setByMail] = useState(false)
  const [sent, setSent] = useState(false)
  const [mailCode, setMailCode] = useState('')
  const [resent, setResent] = useState(false)
  const [error, setError] = useState<unknown>(null)
  const [busy, setBusy] = useState(false)
  const needsCode = session?.mfa_required
  // Seconds until another mail may be asked for (the server also limits how many it sends).
  const [wait, setWait] = useState(0)
  useEffect(() => {
    if (wait <= 0) return
    const id = window.setTimeout(() => setWait((w) => w - 1), 1000)
    return () => window.clearTimeout(id)
  }, [wait])

  async function submit(e: React.FormEvent) {
    e.preventDefault()
    setBusy(true)
    setError(null)
    try {
      if (!needsCode && byMail && !sent) {
        await post('/auth/login-code/request', { email })
        setSent(true)
        setWait(RESEND_SECONDS)
        return
      }
      const s = needsCode
        ? await post<SessionView>('/auth/totp', { code })
        : byMail
          ? await post<SessionView>('/auth/login-code', { email, code: mailCode })
          : await post<SessionView>('/auth/login', { email, password })
      setSession(s)
      if (s.authenticated) {
        if (s.must_enroll_2fa) await navigate({ to: '/me/security' })
        else continueAfterSignIn()
      }
    } catch (err) {
      setError(err)
    } finally {
      setBusy(false)
    }
  }

  // The password was right but the second factor is missing: end that half-open session to start over (other account, other method).
  async function cancelMfa() {
    setBusy(true)
    setError(null)
    try {
      await post('/auth/logout')
      setCode('')
      setSession({ authenticated: false, mfa_required: false, must_enroll_2fa: false, csrf_token: null, account: null })
    } catch (err) {
      setError(err)
    } finally {
      setBusy(false)
    }
  }

  async function withPasskey() {
    setBusy(true)
    setError(null)
    try {
      const o = await post<{ challenge_id: string; public_key: Record<string, unknown> }>('/auth/passkey/options')
      let credential
      try {
        credential = await getPasskey(o.public_key)
      } catch (e) {
        if (cancelled(e)) return
        throw e
      }
      const s = await post<SessionView>('/auth/passkey', { challenge_id: o.challenge_id, credential })
      setSession(s)
      if (s.authenticated) {
        if (s.must_enroll_2fa) await navigate({ to: '/me/security' })
        else continueAfterSignIn()
      }
    } catch (err) {
      setError(err)
    } finally {
      setBusy(false)
    }
  }

  // "Sign in with magic link": with an e-mail address or a user name already typed in, the mail goes out right away.
  // The answer is the same for a wrong name (no probing); "Use another e-mail or user name" leads back to the input.
  async function startMagicLink() {
    if (byMail || !email.trim()) {
      switchMode(!byMail)
      return
    }
    setBusy(true)
    setError(null)
    try {
      await post('/auth/login-code/request', { email: email.trim() })
      setByMail(true)
      setSent(true)
      setWait(RESEND_SECONDS)
    } catch (err) {
      setError(err)
    } finally {
      setBusy(false)
    }
  }

  async function resend() {
    setBusy(true)
    setError(null)
    try {
      await post('/auth/login-code/request', { email: email.trim() })
      setWait(RESEND_SECONDS)
      setResent(true)
    } catch (err) {
      setError(err)
    } finally {
      setBusy(false)
    }
  }

  function switchMode(mail: boolean) {
    setResent(false)
    setByMail(mail)
    setSent(false)
    setMailCode('')
    setError(null)
  }

  if (needsCode) {
    return (
      <Page title={t('auth.mfaTitle')} narrow>
        <Card>
          <CardContent>
            <form onSubmit={submit} className="grid gap-4">
              <p className="text-sm text-muted-foreground">{t('auth.mfaHint')}</p>
              <Field id="code" label={t('auth.code')} value={code} onChange={setCode} autoComplete="one-time-code" inputMode="numeric" />
              <FormError error={error} />
              <Button type="submit" disabled={busy}><Check /> {t('auth.confirm')}</Button>
              <Button type="button" variant="ghost" disabled={busy} onClick={() => void cancelMfa()}>{t('auth.mfaCancel')}</Button>
            </form>
          </CardContent>
        </Card>
      </Page>
    )
  }

  return (
    <Page title={t('auth.signInTitle')} narrow>
      <OAuthError code={search.oauth_error} provider={search.provider} />
      <Card>
        <CardContent className="grid gap-5">
          {options?.passkeys && passkeysSupported() && (
            <Button type="button" variant="outline" disabled={busy} onClick={() => void withPasskey()}>
              <Fingerprint /> {t('passkey.signIn')}
            </Button>
          )}
          {options && options.providers.length > 0 && (
            <>
              <ProviderButtons providers={options.providers} />
              <OrDivider />
            </>
          )}
          {options?.passkeys && passkeysSupported() && options.providers.length === 0 && <OrDivider />}
          {byMail && sent ? (
            <form onSubmit={submit} className="grid gap-4">
              <div className="flex gap-3" role="status">
                <MailCheck className="mt-0.5 size-5 shrink-0 text-accent-ink" aria-hidden="true" />
                <div className="grid gap-1">
                  <p className="font-medium">{t('auth.checkInbox')}</p>
                  <p className="text-sm text-muted-foreground">{t('auth.linkSent', { email })}</p>
                </div>
              </div>
              <Field id="mailcode" label={t('auth.mailCode')} value={mailCode} onChange={setMailCode} autoComplete="one-time-code" inputMode="numeric" />
              <FormError error={error} />
              <Button type="submit" disabled={busy}><LogIn /> {t('auth.signInButton')}</Button>
              <Button type="button" variant="outline" disabled={busy || wait > 0} onClick={() => void resend()}>
                <RotateCw /> {wait > 0 ? t('auth.resendIn', { seconds: wait }) : t('auth.resendMail')}
              </Button>
              {resent && wait > 0 && <p className="text-center text-xs text-muted-foreground" role="status">{t('auth.resentMail')}</p>}
              <Button type="button" variant="ghost" onClick={() => switchMode(true)}>{t('auth.otherAddress')}</Button>
            </form>
          ) : (
            <form onSubmit={submit} className="grid gap-4">
              <Field
                id="email"
                label={t('auth.emailOrUsername')}
                type="text"
                value={email}
                onChange={setEmail}
                autoComplete="username"
              />
              {!byMail && (
                <Field id="password" label={t('auth.password')} type="password" value={password} onChange={setPassword} autoComplete="current-password" />
              )}
              <FormError error={error} />
              <Button type="submit" disabled={busy}>
                {byMail ? <WandSparkles /> : <LogIn />}
                {byMail ? t('auth.sendLink') : t('auth.signInButton')}
              </Button>
              {(options?.email_link ?? true) && (
                <Button type="button" variant="outline" disabled={busy} onClick={() => (byMail ? switchMode(false) : void startMagicLink())}>
                  {byMail ? <KeyRound /> : <WandSparkles />}
                  {byMail ? t('auth.usePassword') : t('auth.useMailLink')}
                </Button>
              )}
            </form>
          )}
        </CardContent>
      </Card>
      <div className="flex justify-between text-sm">
        <Link to="/reset" className="text-muted-foreground underline-offset-4 hover:underline">
          {t('auth.forgot')}
        </Link>
        <span className="text-muted-foreground">
          {t('auth.noAccount')}{' '}
          <Link to="/register" className="text-foreground underline-offset-4 hover:underline">
            {t('nav.register')}
          </Link>
        </span>
      </div>
    </Page>
  )
}
