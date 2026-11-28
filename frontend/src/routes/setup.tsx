import { useQuery } from '@tanstack/react-query'
import { ShieldCheck } from 'lucide-react'
import { Link, createFileRoute, useNavigate } from '@tanstack/react-router'
import { useState } from 'react'
import { useTranslation } from 'react-i18next'
import { Field, FormError, Notice, Page } from '@/components/form'
import { Button } from '@/components/ui/button'
import { Card, CardContent } from '@/components/ui/card'
import { ApiError, api, post } from '@/lib/api'
import { type Schemas, type SessionView, useSetSession } from '@/lib/session'

export const Route = createFileRoute('/setup')({ component: Setup })

function Setup() {
  const { t, i18n } = useTranslation()
  const navigate = useNavigate()
  const setSession = useSetSession()
  const status = useQuery({ queryKey: ['setup'], queryFn: () => api<Schemas['SetupStatus']>('/setup/status') })
  const [token, setToken] = useState('')
  const [email, setEmail] = useState('')
  const [name, setName] = useState('')
  const [password, setPassword] = useState('')
  const [repeat, setRepeat] = useState('')
  const [error, setError] = useState<unknown>(null)

  async function submit(e: React.FormEvent) {
    e.preventDefault()
    setError(null)
    // A typo in the very first password would lock the administrator out of the panel.
    if (password !== repeat) {
      setError(new ApiError(422, 'password_mismatch'))
      return
    }
    try {
      const s = await post<SessionView>('/setup', { token, email, display_name: name, password, locale: i18n.language })
      setSession(s)
      await navigate({ to: '/me/security' })
    } catch (err) {
      setError(err)
    }
  }

  if (status.data && !status.data.setup_required)
    return (
      <Page title={t('setup.title')} narrow>
        <Notice>
          {t('setup.closed')} <Link to="/login" className="underline">{t('nav.signIn')}</Link>
        </Notice>
      </Page>
    )

  return (
    <Page title={t('setup.title')} narrow>
      <p className="text-sm text-muted-foreground">{t('setup.lead')}</p>
      <Card>
        <CardContent>
          <form onSubmit={submit} className="grid gap-4">
            <Field id="token" label={t('setup.token')} value={token} onChange={setToken} autoComplete="off" />
            <Field id="email" label={t('auth.email')} type="email" value={email} onChange={setEmail} autoComplete="email" />
            <Field id="name" label={t('auth.displayName')} value={name} onChange={setName} />
            <Field id="password" label={t('auth.password')} type="password" value={password} onChange={setPassword} autoComplete="new-password" hint={t('auth.passwordHint')} />
            <Field id="password2" label={t('auth.passwordRepeat')} type="password" value={repeat} onChange={setRepeat} autoComplete="new-password" />
            <FormError error={error} />
            <Button type="submit">
              <ShieldCheck /> {t('setup.button')}
            </Button>
          </form>
        </CardContent>
      </Card>
    </Page>
  )
}
