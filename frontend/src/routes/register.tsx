import { Link, Navigate, createFileRoute } from '@tanstack/react-router'
import { UserPlus } from 'lucide-react'
import { useState } from 'react'
import { useTranslation } from 'react-i18next'
import { Field, FormError, Notice, Page } from '@/components/form'
import { AvatarField, MasterFields, useMasterFields } from '@/components/master-fields'
import { OrDivider, ProviderButtons } from '@/components/provider-buttons'
import { Button } from '@/components/ui/button'
import { Card, CardContent } from '@/components/ui/card'
import { post } from '@/lib/api'
import { useAuthOptions } from '@/lib/auth'
import { useSession } from '@/lib/session'

export const Route = createFileRoute('/register')({ component: Register })

/**
 * The master account: login name (also the name of the game accounts made once the address is confirmed), password
 * and e-mail address. A sign-up without a password does not exist; the magic link is for signing in.
 */
function Register() {
  const { t, i18n } = useTranslation()
  const options = useAuthOptions().data
  const session = useSession().data
  const master = useMasterFields()
  const [email, setEmail] = useState('')
  const [error, setError] = useState<unknown>(null)
  const [busy, setBusy] = useState(false)
  const [sent, setSent] = useState(false)

  async function submit(e: React.FormEvent) {
    e.preventDefault()
    setBusy(true)
    setError(null)
    try {
      await post('/auth/register', { email, ...master.body(), locale: i18n.language })
      setSent(true)
    } catch (err) {
      setError(err)
    } finally {
      setBusy(false)
    }
  }

  // Somebody who is signed in has no use for the sign-up form: on to the account.
  if (session?.authenticated) return <Navigate to="/me" replace />

  return (
    <Page title={t('auth.registerTitle')} narrow>
      {sent ? (
        <Notice>{t('auth.registerSent', { email })}</Notice>
      ) : (
        <Card>
          <CardContent className="grid gap-5">
            {options?.registration && options.providers.length > 0 && (
              <>
                <ProviderButtons providers={options.providers} signUp />
                <OrDivider />
              </>
            )}
            <form onSubmit={(e) => void submit(e)} className="grid gap-4">
              <AvatarField state={master} />
              <Field id="email" star label={t('auth.email')} type="email" value={email} onChange={setEmail} autoComplete="email" />
              <MasterFields state={master} />
              <p className="text-xs text-muted-foreground">{t('auth.requiredHint')}</p>
              <FormError error={error} />
              <Button type="submit" disabled={busy}>
                <UserPlus /> {t('auth.registerButton')}
              </Button>
            </form>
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
