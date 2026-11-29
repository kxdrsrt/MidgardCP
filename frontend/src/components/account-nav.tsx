import { Link } from '@tanstack/react-router'
import {
  Ban,
  CalendarCheck,
  CircleUser,
  Download,
  FileText,
  Gamepad2,
  Globe,
  Heart,
  Images,
  Inbox,
  KeyRound,
  LayoutDashboard,
  LifeBuoy,
  type LucideIcon,
  Medal,
  Newspaper,
  Palette,
  Puzzle,
  ScrollText,
  Shield,
  ShieldAlert,
  ShieldCheck,
  ShoppingBag,
  Users,
  Vote,
} from 'lucide-react'
import { useTranslation } from 'react-i18next'
import { can, usePermissions } from '@/lib/permissions'
import { useSession } from '@/lib/session'
import { useSite } from '@/lib/site'

type Item = { to: string; label: string; icon: LucideIcon; exact?: boolean }

const link =
  'inline-flex shrink-0 items-center gap-2.5 rounded-md px-2.5 py-1.5 text-sm text-muted-foreground transition-colors outline-none hover:bg-accent hover:text-foreground focus-visible:ring-[3px] focus-visible:ring-ring/50 ' +
  '[&.active]:bg-accent [&.active]:font-medium [&.active]:text-foreground'

function Group({ title, items }: { title?: string; items: Item[] }) {
  return (
    <>
      {title && <p className="px-2.5 pt-3 pb-1 text-xs font-medium tracking-wide text-muted-foreground uppercase max-md:hidden">{title}</p>}
      {items.map((i) => (
        // `to` is one of the app's own paths
        <Link key={i.to} to={i.to} activeOptions={{ exact: i.exact ?? false }} className={link}>
          <i.icon className="size-4 shrink-0" aria-hidden="true" />
          {i.label}
        </Link>
      ))}
    </>
  )
}

/**
 * The navigation of the signed-in area: the player's pages and, for staff, the administration. A column on the left
 * from `md`; a row that scrolls sideways on small screens.
 */
export function AccountNav() {
  const { t } = useTranslation()
  const session = useSession().data
  const isStaff = !!session?.account?.is_staff
  const me = usePermissions(isStaff).data
  const features = useSite().data?.features

  const account: Item[] = [
    { to: '/me', label: t('nav.account'), icon: CircleUser, exact: true },
    { to: '/me/characters', label: t('nav.characters'), icon: Users },
    { to: '/me/accounts', label: t('nav.gameAccounts'), icon: Gamepad2 },
    { to: '/me/inbox', label: t('nav.inbox'), icon: Inbox },
    ...(features?.tickets ? [{ to: '/me/tickets', label: t('nav.tickets'), icon: LifeBuoy }] : []),
    ...(features?.vote ? [{ to: '/me/vote', label: t('nav.vote'), icon: Vote }] : []),
    ...(features?.attendance ? [{ to: '/me/attendance', label: t('nav.attendance'), icon: CalendarCheck }] : []),
    { to: '/me/security', label: t('nav.security'), icon: Shield },
  ]

  const staff: Item[] = isStaff
    ? [
        { to: '/admin', label: t('admin.overview'), icon: LayoutDashboard, exact: true },
        { to: '/admin/accounts', label: t('admin.accounts'), icon: Users },
        ...(can(me, 'accounts.view') ? [{ to: '/admin/game-accounts', label: t('admin.gameAccounts'), icon: Gamepad2 }] : []),
        ...(can(me, 'site.manage')
          ? [
              { to: '/admin/site', label: t('site.title'), icon: Globe },
              { to: '/admin/modules', label: t('modules.title'), icon: Puzzle },
              { to: '/admin/seasons', label: t('seasons.title'), icon: Medal },
            ]
          : []),
        ...(can(me, 'shop.manage') ? [{ to: '/admin/shop', label: t('shop.title'), icon: ShoppingBag }] : []),
        ...(can(me, 'donations.manage') ? [{ to: '/admin/donations', label: t('donate.title'), icon: Heart }] : []),
        ...(can(me, 'site.manage')
          ? [
              { to: '/admin/theme', label: t('theme.title'), icon: Palette },
              { to: '/admin/assets', label: t('assets.title'), icon: Images },
            ]
          : []),
        ...(can(me, 'tickets.manage') ? [{ to: '/admin/tickets', label: t('tickets.title'), icon: LifeBuoy }] : []),
        ...(can(me, 'roles.manage') ? [{ to: '/admin/roles', label: t('roles.title'), icon: ShieldCheck }] : []),
        ...(can(me, 'api_keys.manage') ? [{ to: '/admin/api-keys', label: t('apiKeys.title'), icon: KeyRound }] : []),
        ...(can(me, 'ip.ban') ? [{ to: '/admin/ip-bans', label: t('ipban.title'), icon: Ban }] : []),
        ...(features?.odinguard && can(me, 'accounts.view') ? [{ to: '/admin/anticheat', label: t('anticheat.title'), icon: ShieldAlert }] : []),
        ...(can(me, 'logs.view') || can(me, 'logs.chat') ? [{ to: '/admin/logs', label: t('logs.title'), icon: ScrollText }] : []),
        ...(can(me, 'news.manage') ? [{ to: '/admin/news', label: t('news.title'), icon: Newspaper }] : []),
        ...(can(me, 'pages.manage')
          ? [
              { to: '/admin/pages', label: t('pages.title'), icon: FileText },
              { to: '/admin/downloads', label: t('downloads.title'), icon: Download },
            ]
          : []),
      ]
    : []

  return (
    <nav
      aria-label={t('nav.account')}
      className="edge-fade flex gap-1 overflow-x-auto pb-1 whitespace-nowrap md:sticky md:top-20 md:flex-col md:self-start md:overflow-visible md:pb-0"
    >
      <Group items={account} title={isStaff ? t('nav.groupAccount') : undefined} />
      {staff.length > 0 && <Group items={staff} title={t('nav.groupStaff')} />}
    </nav>
  )
}
