import { Link, Navigate, Outlet, createFileRoute } from '@tanstack/react-router'
import { useTranslation } from 'react-i18next'
import { Notice } from '@/components/form'
import { can, usePermissions } from '@/lib/permissions'
import { useSession } from '@/lib/session'
import { useSite } from '@/lib/site'

export const Route = createFileRoute('/admin')({ component: AdminLayout })

const tab = 'text-sm text-muted-foreground hover:text-foreground [&.active]:text-foreground'

function AdminLayout() {
  const { t } = useTranslation()
  const { data, isPending } = useSession()
  const me = usePermissions(!!data?.account?.is_staff).data
  const site = useSite().data
  if (isPending) return <p className="text-center text-muted-foreground">{t('common.loading')}</p>
  if (!data?.authenticated) return <Navigate to="/login" />
  if (!data.account?.is_staff) return <Navigate to="/" />
  return (
    <div className="mx-auto grid max-w-5xl gap-6">
      <nav className="edge-fade flex gap-5 overflow-x-auto border-b pb-3 whitespace-nowrap" aria-label={t('admin.title')}>
        <Link to="/admin" className={tab} activeOptions={{ exact: true }}>{t('admin.overview')}</Link>
        <Link to="/admin/accounts" className={tab}>{t('admin.accounts')}</Link>
        {can(me, 'site.manage') && <Link to="/admin/site" className={tab}>{t('site.title')}</Link>}
        {can(me, 'site.manage') && <Link to="/admin/modules" className={tab}>{t('modules.title')}</Link>}
        {can(me, 'site.manage') && <Link to="/admin/seasons" className={tab}>{t('seasons.title')}</Link>}
        {can(me, 'shop.manage') && <Link to="/admin/shop" className={tab}>{t('shop.title')}</Link>}
        {can(me, 'donations.manage') && <Link to="/admin/donations" className={tab}>{t('donate.title')}</Link>}
        {can(me, 'site.manage') && <Link to="/admin/theme" className={tab}>{t('theme.title')}</Link>}
        {can(me, 'site.manage') && <Link to="/admin/assets" className={tab}>{t('assets.title')}</Link>}
        {can(me, 'tickets.manage') && <Link to="/admin/tickets" className={tab}>{t('tickets.title')}</Link>}
        {can(me, 'roles.manage') && <Link to="/admin/roles" className={tab}>{t('roles.title')}</Link>}
        {can(me, 'api_keys.manage') && <Link to="/admin/api-keys" className={tab}>{t('apiKeys.title')}</Link>}
        {can(me, 'ip.ban') && <Link to="/admin/ip-bans" className={tab}>{t('ipban.title')}</Link>}
        {site?.features?.odinguard && can(me, 'accounts.view') && <Link to="/admin/anticheat" className={tab}>{t('anticheat.title')}</Link>}
        {(can(me, 'logs.view') || can(me, 'logs.chat')) && <Link to="/admin/logs" className={tab}>{t('logs.title')}</Link>}
        {can(me, 'news.manage') && <Link to="/admin/news" className={tab}>{t('news.title')}</Link>}
        {can(me, 'pages.manage') && <Link to="/admin/pages" className={tab}>{t('pages.title')}</Link>}
        {can(me, 'pages.manage') && <Link to="/admin/downloads" className={tab}>{t('downloads.title')}</Link>}
      </nav>
      {data.must_enroll_2fa ? (
        <Notice>
          {t('admin.need2fa')}{' '}
          <Link to="/me/security" className="underline underline-offset-4">{t('nav.security')}</Link>
        </Notice>
      ) : (
        <Outlet />
      )}
    </div>
  )
}
