import { siApple, siDiscord, siSteam } from 'simple-icons'
import { useTranslation } from 'react-i18next'
import { Alert, AlertDescription } from '@/components/ui/alert'
import { buttonVariants } from '@/components/ui/button'
import { Separator } from '@/components/ui/separator'
import { providerName, startUrl } from '@/lib/auth'
import { cn } from '@/lib/utils'

const mono: Record<string, string> = { apple: siApple.path, discord: siDiscord.path, steam: siSteam.path }

/** Brand marks: simple-icons (CC0) and Google's four-colour "G" from its sign-in branding guidelines. */
export function ProviderIcon({ provider, className }: { provider: string; className?: string }) {
  if (provider === 'google') {
    return (
      <svg viewBox="0 0 48 48" aria-hidden="true" className={className}>
        <path fill="#EA4335" d="M24 9.5c3.54 0 6.71 1.22 9.21 3.6l6.85-6.85C35.9 2.38 30.47 0 24 0 14.62 0 6.51 5.38 2.56 13.22l7.98 6.19C12.43 13.72 17.74 9.5 24 9.5z" />
        <path fill="#4285F4" d="M46.98 24.55c0-1.57-.15-3.09-.38-4.55H24v9.02h12.94c-.58 2.96-2.26 5.48-4.78 7.18l7.73 6c4.51-4.18 7.09-10.36 7.09-17.65z" />
        <path fill="#FBBC05" d="M10.53 28.59c-.48-1.45-.76-2.99-.76-4.59s.27-3.14.76-4.59l-7.98-6.19C.92 16.46 0 20.12 0 24c0 3.88.92 7.54 2.56 10.78l7.97-6.19z" />
        <path fill="#34A853" d="M24 48c6.48 0 11.93-2.13 15.89-5.81l-7.73-6c-2.15 1.45-4.92 2.3-8.16 2.3-6.26 0-11.57-4.22-13.47-9.91l-7.98 6.19C6.51 42.62 14.62 48 24 48z" />
      </svg>
    )
  }
  const d = mono[provider]
  if (!d) return null
  return (
    <svg viewBox="0 0 24 24" aria-hidden="true" fill="currentColor" className={className}>
      <path d={d} />
    </svg>
  )
}

// Each provider's own button colours (Apple and Google publish theirs for light and dark backgrounds).
const brand: Record<string, string> = {
  apple: 'bg-black text-white hover:bg-black/85 dark:bg-white dark:text-black dark:hover:bg-white/90',
  google:
    'border border-[#747775] bg-white text-[#1f1f1f] hover:bg-[#f2f2f2] dark:border-[#8e918f] dark:bg-[#131314] dark:text-[#e3e3e3] dark:hover:bg-[#1e1f20]',
  discord: 'bg-[#5865F2] text-white hover:bg-[#4752C4]',
  steam: 'border border-transparent bg-[#171a21] text-white hover:bg-[#2a475e] dark:border-white/15',
}

/** Full-width "Continue with …" (or "Sign up with …") buttons; an unknown provider account makes a new web account; they are links because the server sends the browser to the provider. */
export function ProviderButtons({ providers, back, signUp }: { providers: string[]; back?: string; signUp?: boolean }) {
  const { t } = useTranslation()
  if (providers.length === 0) return null
  return (
    <div className="grid gap-2">
      {providers.map((p) => (
        <a
          key={p}
          href={startUrl(p, 'login', back)}
          className={cn(
            buttonVariants({ size: 'lg' }),
            'w-full transition-[transform,background-color] duration-100 active:scale-[0.98] [&_svg]:size-[18px]',
            brand[p],
          )}
        >
          <ProviderIcon provider={p} />
          {t(signUp ? 'auth.signUpWith' : 'auth.continueWith', { provider: providerName(p) })}
        </a>
      ))}
    </div>
  )
}

export function OrDivider() {
  const { t } = useTranslation()
  return (
    <div className="flex items-center gap-3 text-xs text-muted-foreground" role="separator">
      <Separator className="flex-1" />
      {t('auth.or')}
      <Separator className="flex-1" />
    </div>
  )
}

/** The reason the OAuth callback sent the browser back (`?oauth_error=…&provider=…`). */
export function OAuthError({ code, provider }: { code?: string; provider?: string }) {
  const { t } = useTranslation()
  if (!code) return null
  const key = `errors.${code}`
  const text = t(key, { provider: providerName(provider ?? '') || t('auth.theProvider') })
  return (
    <Alert variant="destructive" role="alert">
      <AlertDescription>{text === key ? t('common.error') : text}</AlertDescription>
    </Alert>
  )
}
