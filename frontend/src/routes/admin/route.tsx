import { Link, Navigate, Outlet, createFileRoute } from '@tanstack/react-router'
import { useTranslation } from 'react-i18next'
import { AccountNav } from '@/components/account-nav'
import { Notice } from '@/components/form'
import { useSession } from '@/lib/session'

export const Route = createFileRoute('/admin')({ component: AdminLayout })

function AdminLayout() {
  const { t } = useTranslation()
  const { data, isPending } = useSession()
  if (isPending) return <p className="text-center text-muted-foreground">{t('common.loading')}</p>
  if (!data?.authenticated) return <Navigate to="/login" />
  if (!data.account?.is_staff) return <Navigate to="/" />
  return (
    <div className="mx-auto grid max-w-6xl grid-cols-[minmax(0,1fr)] gap-6 md:grid-cols-[13.5rem_minmax(0,1fr)] md:gap-8">
      <AccountNav />
      <div className="grid min-w-0 grid-cols-[minmax(0,1fr)] content-start gap-6">
      {data.must_enroll_2fa ? (
        <Notice>
          {t('admin.need2fa')}{' '}
          <Link to="/me/security" className="underline underline-offset-4">{t('nav.security')}</Link>
        </Notice>
      ) : (
        <Outlet />
      )}
      </div>
    </div>
  )
}
