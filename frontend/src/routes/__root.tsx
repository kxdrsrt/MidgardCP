import type { QueryClient } from '@tanstack/react-query'
import { Link, Outlet, createRootRouteWithContext, useNavigate, useRouterState } from '@tanstack/react-router'
import { useEffect, useRef, useSyncExternalStore } from 'react'
import { Check, CircleUser, Globe, Languages, LogIn, LogOut, Moon, Shield, Sun, User, UserPlus } from 'lucide-react'
import { useTranslation } from 'react-i18next'
import { Button } from '@/components/ui/button'
import {
  DropdownMenu,
  DropdownMenuContent,
  DropdownMenuItem,
  DropdownMenuLabel,
  DropdownMenuRadioGroup,
  DropdownMenuRadioItem,
  DropdownMenuSeparator,
  DropdownMenuTrigger,
} from '@/components/ui/dropdown-menu'
import { post } from '@/lib/api'
import { usePages } from '@/lib/content'
import { useSite, useSiteName } from '@/lib/site'
import { selectRealm, useRealm } from '@/lib/realm'
import { useSession, useSetSession } from '@/lib/session'
import { useEdgeFade, useScrolledAttr } from '@/lib/use-edge-fade'
import { type Mode, getMode, setMode, subscribeMode } from '@/theme/theme'

export const Route = createRootRouteWithContext<{ queryClient: QueryClient }>()({ component: Root })

function Root() {
  return (
    <div className="flex min-h-dvh flex-col">
      <Header />
      <main className="flex-1 px-4 py-8 sm:px-6">
        <Outlet />
      </main>
      <Footer />
    </div>
  )
}

function Footer() {
  const pages = (usePages().data ?? []).filter((p) => p.in_nav)
  const links = useSite().data?.links ?? []
  return (
    <footer className="border-t px-6 py-4 text-xs text-muted-foreground [padding-bottom:max(1rem,env(safe-area-inset-bottom))]">
      <div className="mx-auto flex max-w-6xl flex-wrap items-center gap-x-5 gap-y-2">
        {pages.length > 0 && (
          <nav aria-label="Footer" className="flex flex-wrap gap-x-4 gap-y-1">
            {pages.map((p) => (
              <Link key={p.slug} to="/p/$slug" params={{ slug: p.slug }} className="text-sm hover:text-foreground">
                {p.title}
              </Link>
            ))}
          </nav>
        )}
        {links.length > 0 && (
          <ul className="flex flex-wrap gap-x-4 gap-y-1">
            {links.map((l) => (
              <li key={l.url}>
                <a href={l.url} rel="noopener noreferrer nofollow" className="text-sm hover:text-foreground">{l.label}</a>
              </li>
            ))}
          </ul>
        )}
        <span className="sm:ml-auto">Powered by MidgardCP · Ragnarok Online is a trademark of Gravity Co., Ltd.</span>
      </div>
    </footer>
  )
}

function RealmSwitcher() {
  const { t } = useTranslation()
  const { realm, realms } = useRealm()
  if (realms.length < 2 || !realm) return null
  return (
    <DropdownMenu>
      <DropdownMenuTrigger asChild>
        <Button variant="ghost" size="sm" className="gap-2" aria-label={`${t('nav.realm')}: ${realm.name}`}>
          <Globe />
          <span className="hidden max-w-36 truncate sm:inline">{realm.name}</span>
        </Button>
      </DropdownMenuTrigger>
      <DropdownMenuContent align="end">
        <DropdownMenuLabel>{t('nav.realm')}</DropdownMenuLabel>
        {realms.map((r) => (
          <DropdownMenuItem key={r.id} onSelect={() => selectRealm(r.id)}>
            <Check className={r.id === realm.id ? '' : 'invisible'} /> {r.name}
          </DropdownMenuItem>
        ))}
      </DropdownMenuContent>
    </DropdownMenu>
  )
}

/** Nav item: the current page is marked by weight and an accent bar, not by colour alone. */
const navLink =
  'relative inline-flex h-11 items-center rounded-md px-2.5 text-muted-foreground transition-colors hover:text-foreground focus-visible:ring-[3px] focus-visible:ring-ring/50 outline-none ' +
  'after:absolute after:inset-x-2.5 after:bottom-1 after:h-0.5 after:rounded-full after:bg-accent-ink after:opacity-0 after:transition-opacity ' +
  '[&.active]:font-medium [&.active]:text-foreground [&.active]:after:opacity-100'

function Header() {
  const { t, i18n } = useTranslation()
  const session = useSession().data
  const setSession = useSetSession()
  const navigate = useNavigate()
  const signedIn = session?.authenticated

  const header = useRef<HTMLElement>(null)
  const links = useRef<HTMLDivElement>(null)
  useScrolledAttr(header)
  useEdgeFade(links)
  const path = useRouterState({ select: (s) => s.location.pathname })
  useEffect(() => {
    links.current?.querySelector<HTMLElement>('.active')?.scrollIntoView({ block: 'nearest', inline: 'nearest' })
  }, [path])
  const mode = useSyncExternalStore(subscribeMode, getMode)
  const siteName = useSiteName()
  const site = useSite().data
  const logo = site?.logo_url ?? null
  const features = site?.features
  useEffect(() => {
    document.title = siteName
  }, [siteName])
  // The uploaded logo is also the browser tab icon.
  useEffect(() => {
    const icon = document.querySelector<HTMLLinkElement>('link[rel="icon"]')
    if (!icon) return
    icon.type = logo ? 'image/png' : 'image/svg+xml'
    icon.href = logo ?? '/favicon.svg'
  }, [logo])

  async function signOut() {
    await post('/auth/logout')
    setSession({ authenticated: false, mfa_required: false, must_enroll_2fa: false, csrf_token: null, account: null })
    await navigate({ to: '/' })
  }

  return (
    <header ref={header} className="material-bar sticky top-0 z-10 [padding-top:env(safe-area-inset-top)]">
      <nav className="mx-auto flex max-w-6xl flex-wrap items-center gap-x-2 px-4 pt-2 sm:px-6 lg:h-14 lg:flex-nowrap lg:py-0" aria-label="Main">
        <Link to="/" className="mr-4 flex shrink-0 items-center gap-2 font-semibold tracking-tight">
          <img src={logo ?? '/favicon.svg'} alt="" className="size-7 object-contain" />
          <span>{siteName}</span>
        </Link>
        {/* Own row below lg, inline from lg up; scrolls sideways with a fade where more items are. */}
        <div ref={links} className="edge-fade order-last -mx-1 flex basis-full items-center gap-1 overflow-x-auto px-1 text-sm whitespace-nowrap lg:order-none lg:mx-0 lg:basis-auto lg:px-0">
          {(['/news', '/downloads', '/online', '/rankings', '/castles', '/market', '/database'] as const).map((to) => (
            <Link key={to} to={to} className={navLink}>
              {t(`nav.${to.slice(1)}`)}
            </Link>
          ))}
          {features?.seasons && (
            <Link to="/seasons" className={navLink}>
              {t('nav.seasons')}
            </Link>
          )}
          {features?.shop && (
            <Link to="/shop" className={navLink}>
              {t('nav.shop')}
            </Link>
          )}
          {features?.donations && (
            <Link to="/donate" className={navLink}>
              {t('nav.donate')}
            </Link>
          )}
          {signedIn && session?.account?.is_staff && (
            <Link to="/admin" className={navLink}>
              {t('nav.admin')}
            </Link>
          )}
          {signedIn && features?.tickets && (
            <Link to="/me/tickets" className={navLink}>
              {t('nav.tickets')}
            </Link>
          )}
          {signedIn && features?.vote && (
            <Link to="/me/vote" className={navLink}>
              {t('nav.vote')}
            </Link>
          )}
          {signedIn && features?.attendance && (
            <Link to="/me/attendance" className={navLink}>
              {t('nav.attendance')}
            </Link>
          )}
          {signedIn && (
            <Link to="/me/inbox" className={navLink}>
              {t('nav.inbox')}
            </Link>
          )}
          {signedIn && (
            <Link to="/me/characters" className={navLink}>
              {t('nav.characters')}
            </Link>
          )}
          {signedIn && (
            <Link to="/me/accounts" className={navLink}>
              {t('nav.gameAccounts')}
            </Link>
          )}
        </div>
        <div className="ml-auto flex items-center gap-1">
          <RealmSwitcher />
          <DropdownMenu>
            <DropdownMenuTrigger asChild>
              <Button variant="ghost" size="icon" aria-label={t('nav.language')}>
                <Languages />
              </Button>
            </DropdownMenuTrigger>
            <DropdownMenuContent align="end">
              <DropdownMenuRadioGroup value={i18n.resolvedLanguage} onValueChange={(l) => i18n.changeLanguage(l)}>
                <DropdownMenuRadioItem value="de">Deutsch</DropdownMenuRadioItem>
                <DropdownMenuRadioItem value="en">English</DropdownMenuRadioItem>
              </DropdownMenuRadioGroup>
            </DropdownMenuContent>
          </DropdownMenu>
          <DropdownMenu>
            <DropdownMenuTrigger asChild>
              <Button variant="ghost" size="icon" aria-label={t('nav.theme')}>
                <Sun className="hidden [.light_&]:block" />
                <Moon className="[.light_&]:hidden" />
              </Button>
            </DropdownMenuTrigger>
            <DropdownMenuContent align="end">
              <DropdownMenuLabel>{t('nav.theme')}</DropdownMenuLabel>
              <DropdownMenuRadioGroup value={mode} onValueChange={(m) => setMode(m as Mode)}>
                {(['system', 'light', 'dark'] as Mode[]).map((m) => (
                  <DropdownMenuRadioItem key={m} value={m}>
                    {t(`nav.${m}`)}
                  </DropdownMenuRadioItem>
                ))}
              </DropdownMenuRadioGroup>
            </DropdownMenuContent>
          </DropdownMenu>
          {signedIn ? (
            <DropdownMenu>
              <DropdownMenuTrigger asChild>
                <Button variant="ghost" size="sm" className="gap-2">
                  <User />
                  <span className="max-w-32 truncate">{session?.account?.display_name}</span>
                </Button>
              </DropdownMenuTrigger>
              <DropdownMenuContent align="end">
                <DropdownMenuLabel className="truncate">{session?.account?.email}</DropdownMenuLabel>
                <DropdownMenuSeparator />
                <DropdownMenuItem asChild>
                  <Link to="/me">
                    <CircleUser /> {t('nav.account')}
                  </Link>
                </DropdownMenuItem>
                <DropdownMenuItem asChild>
                  <Link to="/me/security">
                    <Shield /> {t('nav.security')}
                  </Link>
                </DropdownMenuItem>
                <DropdownMenuSeparator />
                <DropdownMenuItem onSelect={signOut}>
                  <LogOut /> {t('nav.signOut')}
                </DropdownMenuItem>
              </DropdownMenuContent>
            </DropdownMenu>
          ) : (
            <>
              <Button asChild variant="ghost" size="sm">
                <Link to="/login" aria-label={t('nav.signIn')}>
                  <LogIn /> <span className="max-sm:sr-only">{t('nav.signIn')}</span>
                </Link>
              </Button>
              <Button asChild size="sm">
                <Link to="/register"><UserPlus /> {t('nav.register')}</Link>
              </Button>
            </>
          )}
        </div>
      </nav>
    </header>
  )
}
