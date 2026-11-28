import { Link, createFileRoute, useNavigate } from '@tanstack/react-router'
import { KeyRound, LogIn, MailCheck, WandSparkles, UserPlus } from 'lucide-react'
import { useState } from 'react'
import { useTranslation } from 'react-i18next'
import { Field, FormError, Notice, Page } from '@/components/form'
import { OrDivider, ProviderButtons } from '@/components/provider-buttons'
import { Button } from '@/components/ui/button'
import { Card, CardContent } from '@/components/ui/card'
import { post } from '@/lib/api'
import { useAuthOptions } from '@/lib/auth'
import { type SessionView, useSetSession } from '@/lib/session'

export const Route = createFileRoute('/register')({ component: Register })

function Register() {
  const { t, i18n } = useTranslation()
  const navigate = useNavigate()
  const setSession = useSetSession()
  const options = useAuthOptions().data
  const linkOffered = options?.email_link ?? true
  const [email, setEmail] = useState('')
  const [name, setName] = useState('')
  const [password, setPassword] = useState('')
  // Without a password: a link (and code) by e-mail makes the account; with one: the classic confirmation mail.
  const [withPassword, setWithPassword] = useState(false)
  const byLink = linkOffered && !withPassword
  const [code, setCode] = useState('')
  const [error, setError] = useState<unknown>(null)
  const [busy, setBusy] = useState(false)
  const [sent, setSent] = useState<'link' | 'password' | null>(null)

  async function run(action: () => Promise<void>) {
    setBusy(true)
    setError(null)
    try {
      await action()
    } catch (err) {
      setError(err)
    } finally {
      setBusy(false)
    }
  }

  function submit(e: React.FormEvent) {
    e.preventDefault()
    void run(async () => {
      const body = { email, display_name: name, locale: i18n.language }
      if (byLink) {
        await post('/auth/email-signup', body)
        setSent('link')
      } else {
        await post('/auth/register', { ...body, password })
        setSent('password')
      }
    })
  }

  function confirmCode(e: React.FormEvent) {
    e.preventDefault()
    void run(async () => {
      const s = await post<SessionView>('/auth/login-code', { email, code })
      setSession(s)
      if (s.authenticated) await navigate({ to: '/me' })
    })
  }

  return (
    <Page title={t('auth.registerTitle')} narrow>
      {sent === 'password' ? (
        <Notice>{t('auth.registerSent', { email })}</Notice>
      ) : (
        <Card>
          <CardContent className="grid gap-5">
            {sent === 'link' ? (
              <form onSubmit={confirmCode} className="grid gap-4">
                <div className="flex gap-3" role="status">
                  <MailCheck className="mt-0.5 size-5 shrink-0 text-accent-ink" aria-hidden="true" />
                  <div className="grid gap-1">
                    <p className="font-medium">{t('auth.checkInbox')}</p>
                    <p className="text-sm text-muted-foreground">{t('auth.signupLinkSent', { email })}</p>
                  </div>
                </div>
                <Field id="code" label={t('auth.mailCode')} value={code} onChange={setCode} autoComplete="one-time-code" inputMode="numeric" />
                <FormError error={error} />
                <Button type="submit" disabled={busy}><LogIn /> {t('auth.createWithCode')}</Button>
                <Button type="button" variant="ghost" onClick={() => { setSent(null); setCode(''); setError(null) }}>
                  {t('auth.otherAddress')}
                </Button>
              </form>
            ) : (
              <>
                {options?.registration && options.providers.length > 0 && (
                  <>
                    <ProviderButtons providers={options.providers} signUp />
                    <OrDivider />
                  </>
                )}
                <form onSubmit={submit} className="grid gap-4">
                  <Field id="email" label={t('auth.email')} type="email" value={email} onChange={setEmail} autoComplete="email" />
                  <Field id="name" label={t('auth.displayName')} value={name} onChange={setName} autoComplete="nickname" />
                  {!byLink && (
                    <Field id="password" label={t('auth.password')} type="password" value={password} onChange={setPassword} autoComplete="new-password" hint={t('auth.passwordHint')} />
                  )}
                  <FormError error={error} />
                  <Button type="submit" disabled={busy}>
                    {byLink ? <WandSparkles /> : <UserPlus />}
                    {byLink ? t('auth.signupWithLink') : t('auth.registerButton')}
                  </Button>
                  {linkOffered && (
                    <Button type="button" variant="outline" onClick={() => { setWithPassword(!withPassword); setError(null) }}>
                      {withPassword ? <WandSparkles /> : <KeyRound />}
                      {withPassword ? t('auth.signupWithoutPassword') : t('auth.signupWithPassword')}
                    </Button>
                  )}
                </form>
              </>
            )}
          </CardContent>
        </Card>
      )}
      <p className="text-sm text-muted-foreground">
        {t('auth.haveAccount')}{' '}
        <Link to="/login" className="text-foreground underline-offset-4 hover:underline">
          {t('nav.signIn')}
        </Link>
      </p>
    </Page>
  )
}
