import { useQuery } from '@tanstack/react-query'
import { api } from './api'
import type { Schemas } from './session'

export type AuthOptions = Schemas['AuthOptions']
export type Identity = Schemas['IdentityView']

/** Which sign-in ways this site offers (providers, e-mail link, open registration). */
export function useAuthOptions() {
  return useQuery({ queryKey: ['auth-options'], queryFn: () => api<AuthOptions>('/auth/options'), staleTime: 5 * 60_000 })
}

export function useIdentities(enabled = true) {
  return useQuery({ queryKey: ['identities'], queryFn: () => api<Identity[]>('/me/identities'), enabled })
}

export const providerName = (p: string) =>
  ({ discord: 'Discord', google: 'Google', apple: 'Apple', steam: 'Steam' })[p] ?? p

/** The server sends the browser on to the provider; `back` is a path on this site to return to. */
export function startUrl(provider: string, purpose: 'login' | 'link' | 'reauth', back?: string) {
  const q = new URLSearchParams({ purpose })
  if (back) q.set('back', back)
  return `/oauth/${provider}/start?${q}`
}

/** Search params the OAuth callback adds when it sends the browser back with a problem. */
export function oauthSearch(s: Record<string, unknown>): { oauth_error?: string; provider?: string } {
  return {
    oauth_error: typeof s.oauth_error === 'string' ? s.oauth_error : undefined,
    provider: typeof s.provider === 'string' ? s.provider : undefined,
  }
}

/**
 * After signing in: a full page load of `/me`, so that the server can continue a waiting sign-in of another site
 * (the forum's "Log in with …"); without one it serves the app as usual.
 */
export function continueAfterSignIn() {
  window.location.assign('/me')
}
