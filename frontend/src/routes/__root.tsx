import type { QueryClient } from '@tanstack/react-query'
import { Link, Outlet, createRootRouteWithContext, useNavigate, useRouterState } from '@tanstack/react-router'
import { useEffect, useRef, useSyncExternalStore } from 'react'
import { CalendarCheck, Info, CircleUser, Database, Download, Gamepad2, Heart, Inbox, Languages, LayoutDashboard, LifeBuoy, LogIn, LogOut, Medal, Moon, Shield, ShieldCheck, ShoppingBag, Store, Sun, Trophy, Users, Vote } from 'lucide-react'
import type { LucideIcon } from 'lucide-react'
import { useTranslation } from 'react-i18next'
import { Button } from '@/components/ui/button'
import { Page } from '@/components/form'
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
import { chooseLanguage } from '@/i18n'
import { SocialIcon, socialButtonClass, socialKind } from '@/components/social-icon'
import { UserAvatar } from '@/components/user-avatar'
import { RealmChips } from '@/components/public/realm-chips'
import { useDownloads, usePages } from '@/lib/content'
import { useSite, useSiteName } from '@/lib/site'
import { useSession, useSetSession } from '@/lib/session'
import { useEdgeFade, useScrolledAttr } from '@/lib/use-edge-fade'
import { type Mode, getMode, setMode, subscribeMode } from '@/theme/theme'

export const Route = createRootRouteWithContext<{ queryClient: QueryClient }>()({ component: Root, notFoundComponent: PageNotFound })

function PageNotFound() {
  const { t } = useTranslation()
  return (
    <Page title={t('errors.pageNotFoundTitle')} narrow>
      <p className="text-muted-foreground">{t('errors.pageNotFound')}</p>
      <Link to="/" className="underline-offset-4 hover:underline">{t('nav.dashboard')}</Link>
    </Page>
  )
}

function Root() {
  const { t } = useTranslation()
  return (
    <div className="flex min-h-dvh flex-col">
      <a
        href="#main"
        className="sr-only z-20 rounded-md bg-background px-3 py-2 text-sm font-medium focus:not-sr-only focus:fixed focus:top-2 focus:left-2 focus-visible:ring-[3px] focus-visible:ring-ring/50"
      >
        {t('common.skipToContent')}
      </a>
      <Header />
      <main id="main" tabIndex={-1} className="flex-1 px-4 py-8 outline-none sm:px-6">
        <Outlet />
      </main>
      <Footer />
    </div>
  )
}

function Footer() {
  const signedIn = useSession().data?.authenticated
  const pages = (usePages().data ?? []).filter((p) => p.in_nav)
  const links = useSite().data?.links ?? []
  return (
    <footer className="border-t px-6 py-6 text-xs text-muted-foreground [padding-bottom:max(1.5rem,env(safe-area-inset-bottom))]">
      <div className="mx-auto flex max-w-6xl flex-col gap-5">
        {links.length > 0 && (
          <ul className="flex flex-wrap items-center justify-center gap-3">
            {links.map((l) => (
              <li key={l.url}>
                <Button asChild variant="outline" size="lg" className={`px-5 text-base ${socialButtonClass(l.url)}`}>
                  {/* Signed in here: the forum link signs the person in there as well. */}
                  <a href={signedIn && socialKind(l.url) === 'forum' ? '/sso/go' : l.url} rel="noopener noreferrer nofollow">
                    <SocialIcon url={l.url} className="size-5" /> {l.label}
                  </a>
                </Button>
              </li>
            ))}
          </ul>
        )}
        <div className="flex flex-wrap items-center justify-center gap-x-5 gap-y-2 text-center sm:justify-between sm:text-left">
          <RealmChips className="text-foreground" />
          {pages.length > 0 && (
            <nav aria-label="Footer" className="flex flex-wrap justify-center gap-x-4 gap-y-1">
              {pages.map((p) => (
                <Link key={p.slug} to="/p/$slug" params={{ slug: p.slug }} className="text-sm hover:text-foreground">
                  {p.title}
                </Link>
              ))}
            </nav>
          )}
          <span className="sm:ml-auto">
            Powered by MidgardCP · Made by{' '}
            <a href="https://github.com/kxdrsrt" rel="noopener noreferrer" className="font-semibold text-primary underline-offset-4 hover:underline">
              Chuu
            </a>{' '}
            · Ragnarok Online is a trademark of Gravity Co., Ltd.
          </span>
        </div>
      </div>
    </footer>
  )
}

/** Nav item: the current page is marked by weight and an accent bar, not by colour alone. */
const navLink =
  'relative inline-flex h-11 items-center gap-1.5 rounded-md px-2.5 text-muted-foreground transition-colors hover:text-foreground focus-visible:ring-[3px] focus-visible:ring-ring/50 outline-none ' +
  'after:absolute after:inset-x-2.5 after:bottom-1 after:h-0.5 after:rounded-full after:bg-accent-ink after:opacity-0 after:transition-opacity ' +
  '[&.active]:font-medium [&.active]:text-foreground [&.active]:after:opacity-100'

/** The words of a nav item show on wide screens; below, the icon alone (the tooltip and screen readers keep the words). */
const navLabel = 'max-[1499px]:sr-only'

/** Decorative icon before a nav label (the text names the page). */
function NavIcon({ icon: Icon }: { icon: LucideIcon }) {
  return <Icon className="size-4 shrink-0" aria-hidden="true" />
}

/** Tab and history entries name the page: "<heading of the page> – <server>" (the server delivers the same for a first load). */
function useDocumentTitle(siteName: string, path: string) {
  useEffect(() => {
    const main = document.querySelector('main')
    const apply = () => {
      const heading = main?.querySelector('h1')?.textContent?.trim()
      document.title = heading && heading !== siteName ? `${heading} – ${siteName}` : siteName
    }
    apply()
    if (!main) return
    const watch = new MutationObserver(apply)
    watch.observe(main, { childList: true, subtree: true, characterData: true })
    return () => watch.disconnect()
  }, [siteName, path])
}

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
  // the home page has its own download button
  const onHome = path === '/'
  useEffect(() => {
    links.current?.querySelector<HTMLElement>('.active')?.scrollIntoView({ block: 'nearest', inline: 'nearest' })
  }, [path])
  const mode = useSyncExternalStore(subscribeMode, getMode)
  const siteName = useSiteName()
  const site = useSite().data
  const logo = site?.logo_url ?? null
  const features = site?.features
  const hasDownloads = (useDownloads().data?.length ?? 0) > 0
  useDocumentTitle(siteName, path)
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
      <nav className="mx-auto flex max-w-[1600px] flex-wrap items-center gap-x-2 px-4 pt-2 sm:px-6 md:grid md:h-14 md:grid-cols-[1fr_auto_1fr] md:gap-x-4 md:py-0" aria-label="Main">
        <Link to="/" className="mr-3 flex shrink-0 items-center gap-2 font-semibold tracking-tight md:mr-0 md:justify-self-end">
          <img src={logo ?? '/favicon.svg'} alt="" className="size-7 object-contain" />
          <span>{siteName}</span>
        </Link>
        {/* Own row below lg, inline from lg up; scrolls sideways with a fade where more items are. */}
        <div ref={links} className="edge-fade order-last -mx-1 flex basis-full items-center gap-1 overflow-x-auto px-1 text-sm whitespace-nowrap md:order-none md:mx-0 md:min-w-0 md:basis-auto md:justify-self-center md:px-0">
          <Link to="/" activeOptions={{ exact: true }} className={navLink} title={t('nav.dashboard')}>
              <NavIcon icon={LayoutDashboard} />
              <span className={navLabel}>{t('nav.dashboard')}</span>
            </Link>
          {(
            [
              ['/rankings', Trophy],
              ['/info', Info],
              ['/online', Users],
              ['/market', Store],
              ['/database', Database],
            ] as const
          ).map(([to, icon]) => (
            <Link key={to} to={to} className={navLink} title={t(`nav.${to.slice(1)}`)}>
              <NavIcon icon={icon} />
              <span className={navLabel}>{t(`nav.${to.slice(1)}`)}</span>
            </Link>
          ))}
          {features?.seasons && (
            <Link to="/seasons" className={navLink} title={t('nav.seasons')}>
              <NavIcon icon={Medal} />
              <span className={navLabel}>{t('nav.seasons')}</span>
            </Link>
          )}
          {features?.shop && (
            <Link to="/shop" className={navLink} title={t('nav.shop')}>
              <NavIcon icon={ShoppingBag} />
              <span className={navLabel}>{t('nav.shop')}</span>
            </Link>
          )}
          {features?.donations && (
            <Link to="/donate" className={navLink} title={t('nav.donate')}>
              <NavIcon icon={Heart} />
              <span className={navLabel}>{t('nav.donate')}</span>
            </Link>
          )}
        </div>
        <div className="ml-auto flex shrink-0 items-center justify-end gap-1 max-md:flex-wrap md:ml-0 md:justify-self-end">
          {hasDownloads && !onHome && (
            <Button asChild size="sm" className="mr-1 shadow-sm">
              <Link to="/downloads" aria-label={t('nav.downloads')}>
                <Download /> <span className="max-[1499px]:sr-only">{t('nav.downloads')}</span>
              </Link>
            </Button>
          )}
          <DropdownMenu>
            <DropdownMenuTrigger asChild>
              <Button variant="ghost" size="icon" aria-label={t('nav.language')}>
                <Languages />
              </Button>
            </DropdownMenuTrigger>
            <DropdownMenuContent align="end">
              <DropdownMenuRadioGroup value={i18n.resolvedLanguage} onValueChange={(l) => chooseLanguage(l === 'de' ? 'de' : 'en')}>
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
                  <UserAvatar url={session?.account?.avatar_url} name={session?.account?.display_name} className="size-6" />
                  <span className="max-w-32 truncate">{session?.account?.display_name}</span>
                </Button>
              </DropdownMenuTrigger>
              <DropdownMenuContent align="end">
                <DropdownMenuLabel className="truncate">{session?.account?.email}</DropdownMenuLabel>
                <DropdownMenuSeparator />
                {session?.account?.is_staff && (
                  <DropdownMenuItem asChild>
                    <Link to="/admin">
                      <ShieldCheck /> {t('nav.admin')}
                    </Link>
                  </DropdownMenuItem>
                )}
                <DropdownMenuItem asChild>
                  <Link to="/me/characters">
                    <Users /> {t('nav.characters')}
                  </Link>
                </DropdownMenuItem>
                <DropdownMenuItem asChild>
                  <Link to="/me/accounts">
                    <Gamepad2 /> {t('nav.gameAccounts')}
                  </Link>
                </DropdownMenuItem>
                <DropdownMenuItem asChild>
                  <Link to="/me/inbox">
                    <Inbox /> {t('nav.inbox')}
                  </Link>
                </DropdownMenuItem>
                {features?.tickets && (
                  <DropdownMenuItem asChild>
                    <Link to="/me/tickets">
                      <LifeBuoy /> {t('nav.tickets')}
                    </Link>
                  </DropdownMenuItem>
                )}
                {features?.vote && (
                  <DropdownMenuItem asChild>
                    <Link to="/me/vote">
                      <Vote /> {t('nav.vote')}
                    </Link>
                  </DropdownMenuItem>
                )}
                {features?.attendance && (
                  <DropdownMenuItem asChild>
                    <Link to="/me/attendance">
                      <CalendarCheck /> {t('nav.attendance')}
                    </Link>
                  </DropdownMenuItem>
                )}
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
            <Button asChild size="sm">
              <Link to="/login" aria-label={`${t('nav.signIn')} / ${t('nav.register')}`}>
                <LogIn /> <span className="max-md:sr-only">{t('nav.signIn')} / {t('nav.register')}</span>
              </Link>
            </Button>
          )}
        </div>
      </nav>
    </header>
  )
}
