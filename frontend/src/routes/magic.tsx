import { Link, createFileRoute, useNavigate } from '@tanstack/react-router'
import { WandSparkles } from 'lucide-react'
import { useEffect, useRef, useState } from 'react'
import { useTranslation } from 'react-i18next'
import { FormError, Page } from '@/components/form'
import { Button } from '@/components/ui/button'
import { Card, CardContent } from '@/components/ui/card'
import { post } from '@/lib/api'
import { continueAfterSignIn } from '@/lib/auth'
import { type SessionView, useSetSession } from '@/lib/session'
import { useSiteName } from '@/lib/site'

export const Route = createFileRoute('/magic')({ component: Magic })

/**
 * Target of the link in sign-in and sign-up mails (`/magic#token`). The token sits in the fragment, so it never
 * reaches a server log, and it is used by this page's script, not by the request: mail scanners that only fetch the
 * link cannot use it up. The person is signed in at once; the button is for when that did not work.
 */
function Magic() {
  const { t } = useTranslation()
  const navigate = useNavigate()
  const setSession = useSetSession()
  const site = useSiteName()
  const [token] = useState(() => window.location.hash.slice(1))
  const [busy, setBusy] = useState(false)
  const [error, setError] = useState<unknown>(null)

  async function go() {
    setBusy(true)
    setError(null)
    try {
      const s = await post<SessionView>('/auth/magic', { token })
      setSession(s)
      // Replace: the used link should not stay in the history.
      if (s.mfa_required || s.must_enroll_2fa) await navigate({ to: s.mfa_required ? '/login' : '/me/security', replace: true })
      else continueAfterSignIn()
    } catch (err) {
      setError(err)
    } finally {
      setBusy(false)
    }
  }

  const started = useRef(false)
  useEffect(() => {
    if (token && !started.current) {
      started.current = true
      void go()
    }
  }, [token]) // eslint-disable-line react-hooks/exhaustive-deps

  return (
    <Page title={t('auth.magicTitle')} narrow>
      <Card>
        <CardContent className="grid gap-4">
          {token ? (
            <>
              <p className="text-sm text-muted-foreground" role="status">{busy ? t('auth.magicBusy', { site }) : t('auth.magicLead', { site })}</p>
              <FormError error={error} />
              {error != null && (
                <Button size="lg" onClick={go} disabled={busy}>
                  <WandSparkles /> {t('auth.magicButton')}
                </Button>
              )}
            </>
          ) : (
            <FormError error={{ code: 'invalid_link' }} />
          )}
          {(error || !token) && (
            <Link to="/login" className="text-sm underline-offset-4 hover:underline">{t('auth.newLink')}</Link>
          )}
        </CardContent>
      </Card>
    </Page>
  )
}
