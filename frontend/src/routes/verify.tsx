import { useMutation } from '@tanstack/react-query'
import { Link, createFileRoute, useNavigate } from '@tanstack/react-router'
import { useEffect } from 'react'
import { useTranslation } from 'react-i18next'
import { Notice, Page } from '@/components/form'
import { post } from '@/lib/api'
import { continueAfterSignIn } from '@/lib/auth'
import { type SessionView, useSetSession } from '@/lib/session'

export const Route = createFileRoute('/verify')({
  validateSearch: (s: Record<string, unknown>) => ({ token: typeof s.token === 'string' ? s.token : '' }),
  component: Verify,
})

function Verify() {
  const { t } = useTranslation()
  const { token } = Route.useSearch()
  const navigate = useNavigate()
  const setSession = useSetSession()
  // The link proves the mailbox, so confirming also signs the person in.
  const verify = useMutation({
    mutationFn: () => post<SessionView>('/auth/verify-email', { token }),
    onSuccess: async (s) => {
      setSession(s)
      if (s.mfa_required || s.must_enroll_2fa) await navigate({ to: s.mfa_required ? '/login' : '/me/security', replace: true })
      else continueAfterSignIn()
    },
  })
  const { mutate } = verify
  useEffect(() => {
    if (token) mutate()
  }, [token, mutate])
  return (
    <Page title={t('auth.verifyTitle')} narrow>
      {verify.isPending && <p>{t('common.loading')}</p>}
      {verify.isSuccess && <Notice>{t('auth.verifyOk')}</Notice>}
      {(verify.isError || !token) && (
        <>
          <Notice>{t('auth.verifyBad')}</Notice>
          <Link to="/login" className="text-sm underline-offset-4 hover:underline">{t('auth.newLink')}</Link>
        </>
      )}
    </Page>
  )
}
