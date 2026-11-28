import { Navigate, Outlet, createFileRoute } from '@tanstack/react-router'
import { useState } from 'react'
import { useTranslation } from 'react-i18next'
import { Notice } from '@/components/form'
import { Button } from '@/components/ui/button'
import { post } from '@/lib/api'
import { useSession } from '@/lib/session'

export const Route = createFileRoute('/me')({ component: MeLayout })

function MeLayout() {
  const { t } = useTranslation()
  const { data, isPending } = useSession()
  const [resent, setResent] = useState(false)
  if (isPending) return <p className="text-center text-muted-foreground">{t('common.loading')}</p>
  if (!data?.authenticated) return <Navigate to="/login" />
  return (
    <div className="mx-auto grid max-w-4xl gap-6">
      {!data.account?.email_verified && (
        <Notice>
          {t('auth.verifyBanner')}{' '}
          {resent ? (
            t('auth.resent')
          ) : (
            <Button variant="link" className="h-auto p-0" onClick={() => post('/auth/resend-verification').then(() => setResent(true))}>
              {t('auth.resend')}
            </Button>
          )}
        </Notice>
      )}
      {data.must_enroll_2fa && <Notice>{t('me.enroll2fa')}</Notice>}
      <Outlet />
    </div>
  )
}
