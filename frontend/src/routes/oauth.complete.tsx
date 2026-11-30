import { useQuery } from '@tanstack/react-query'
import { Link, createFileRoute } from '@tanstack/react-router'
import { LogIn, MailCheck, UserPlus } from 'lucide-react'
import { useState } from 'react'
import { useTranslation } from 'react-i18next'
import { Field, FormError, Notice, Page } from '@/components/form'
import { AvatarField, MasterFields, useMasterFields } from '@/components/master-fields'
import { ProviderIcon } from '@/components/provider-buttons'
import { Button } from '@/components/ui/button'
import { Card, CardContent } from '@/components/ui/card'
import { api, post } from '@/lib/api'
import { continueAfterSignIn, providerName } from '@/lib/auth'
import { type Schemas, type SessionView, useSetSession } from '@/lib/session'

export const Route = createFileRoute('/oauth/complete')({ component: Complete })

/**
 * Sign-up through a provider: the person chooses the master account's user name and password here (the game accounts
 * get the same name). With a confirmed provider address the account is made at once; without one (Steam) the address
 * is asked for and the account follows once the link or code from the mail confirms it.
 */
function Complete() {
  const { t, i18n } = useTranslation()
  const setSession = useSetSession()
  const pending = useQuery({
    queryKey: ['oauth-pending'],
    queryFn: () => api<Schemas['PendingView']>('/auth/oauth/pending'),
    retry: false,
    // The answer carries the provider's picture (fetched by the server): once is enough.
    staleTime: Infinity,
    refetchOnWindowFocus: false,
  })
  const [email, setEmail] = useState('')
  const master = useMasterFields('')
  const [suggested, setSuggested] = useState(false)
  const [sent, setSent] = useState(false)
  const [code, setCode] = useState('')
  const [busy, setBusy] = useState(false)
  const [error, setError] = useState<unknown>(null)
  const provider = providerName(pending.data?.provider ?? '')
  const needsEmail = !pending.data?.email
  // The provider's name and picture as first suggestions (once); both can be changed or removed.
  if (pending.data && !suggested) {
    setSuggested(true)
    if (pending.data.suggested_username) master.setUsername(pending.data.suggested_username)
    if (pending.data.picture) master.setAvatar(pending.data.picture)
  }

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
      const body = { ...master.body(), ...(needsEmail ? { email } : {}), locale: i18n.language }
      if (needsEmail) {
        await post('/auth/oauth/complete', body)
        setSent(true)
      } else {
        const s = await post<SessionView>('/auth/oauth/complete', body)
        setSession(s)
        continueAfterSignIn()
      }
    })
  }

  function confirmCode(e: React.FormEvent) {
    e.preventDefault()
    void run(async () => {
      const s = await post<SessionView>('/auth/login-code', { email, code })
      setSession(s)
      if (s.authenticated) continueAfterSignIn()
    })
  }

  if (pending.isPending) return <p className="text-center text-muted-foreground">{t('common.loading')}</p>
  if (pending.isError && !sent) {
    return (
      <Page title={t('auth.completeTitle')} narrow>
        <Notice>{t('auth.completeExpired')}</Notice>
        <Link to="/login" className="text-sm underline-offset-4 hover:underline">{t('nav.signIn')}</Link>
      </Page>
    )
  }
  return (
    <Page title={t('auth.completeTitle')} narrow>
      <Card>
        <CardContent>
          {sent ? (
            <form onSubmit={confirmCode} className="grid gap-4">
              <div className="flex gap-3" role="status">
                <MailCheck className="mt-0.5 size-5 shrink-0 text-accent-ink" aria-hidden="true" />
                <div className="grid gap-1">
                  <p className="font-medium">{t('auth.checkInbox')}</p>
                  <p className="text-sm text-muted-foreground">{t('auth.completeSent', { email })}</p>
                </div>
              </div>
              <Field id="code" label={t('auth.mailCode')} value={code} onChange={setCode} autoComplete="one-time-code" inputMode="numeric" />
              <FormError error={error} />
              <Button type="submit" disabled={busy}><LogIn /> {t('auth.createWithCode')}</Button>
            </form>
          ) : (
            <form onSubmit={submit} className="grid gap-4">
              <div className="flex items-start gap-3">
                <ProviderIcon provider={pending.data?.provider ?? ''} className="mt-0.5 size-5 shrink-0" />
                <p className="text-sm text-muted-foreground">{t(needsEmail ? 'auth.completeLead' : 'auth.completeLeadKnown', { provider, email: pending.data?.email ?? '' })}</p>
              </div>
              <AvatarField state={master} />
              {needsEmail && (
                <Field id="email" star label={t('auth.email')} type="email" value={email} onChange={setEmail} autoComplete="email" />
              )}
              <MasterFields state={master} />
              <p className="text-xs text-muted-foreground">{t('auth.requiredHint')}</p>
              <FormError error={error} />
              <Button type="submit" disabled={busy}><UserPlus /> {t('auth.registerButton')}</Button>
              <p className="text-xs text-muted-foreground">
                <Link to="/login" className="underline-offset-4 hover:underline">{t('auth.completeHaveAccount', { provider })}</Link>
              </p>
            </form>
          )}
        </CardContent>
      </Card>
    </Page>
  )
}
