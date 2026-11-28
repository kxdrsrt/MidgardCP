import { createFileRoute } from '@tanstack/react-router'
import { KeyRound, Mail } from 'lucide-react'
import { useState } from 'react'
import { useTranslation } from 'react-i18next'
import { Field, FormError, Notice, Page } from '@/components/form'
import { Button } from '@/components/ui/button'
import { Card, CardContent } from '@/components/ui/card'
import { post } from '@/lib/api'

export const Route = createFileRoute('/reset')({
  validateSearch: (s: Record<string, unknown>): { token?: string } => ({ token: typeof s.token === 'string' ? s.token : undefined }),
  component: Reset,
})

function Reset() {
  const { t } = useTranslation()
  const { token } = Route.useSearch()
  const [value, setValue] = useState('')
  const [done, setDone] = useState(false)
  const [error, setError] = useState<unknown>(null)

  async function submit(e: React.FormEvent) {
    e.preventDefault()
    setError(null)
    try {
      if (token) await post('/auth/password-reset/confirm', { token, password: value })
      else await post('/auth/password-reset', { email: value })
      setDone(true)
    } catch (err) {
      setError(err)
    }
  }

  return (
    <Page title={t('auth.resetTitle')} narrow>
      {done ? (
        <Notice>{token ? t('auth.resetDone') : t('auth.resetSent')}</Notice>
      ) : (
        <Card>
          <CardContent>
            <form onSubmit={submit} className="grid gap-4">
              {token ? (
                <Field id="password" label={t('auth.newPassword')} type="password" value={value} onChange={setValue} autoComplete="new-password" hint={t('auth.passwordHint')} />
              ) : (
                <>
                  <p className="text-sm text-muted-foreground">{t('auth.resetHint')}</p>
                  <Field id="email" label={t('auth.email')} type="email" value={value} onChange={setValue} autoComplete="email" />
                </>
              )}
              <FormError error={error} />
              <Button type="submit">
                {token ? <KeyRound /> : <Mail />}
                {token ? t('auth.resetSet') : t('auth.resetSend')}
              </Button>
            </form>
          </CardContent>
        </Card>
      )}
    </Page>
  )
}
