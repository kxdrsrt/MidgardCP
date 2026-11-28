import { afterEach, describe, expect, it, vi } from 'vitest'
import { ApiError, api, post, setCsrfToken } from './api'

function respond(status: number, body: string) {
  const fetchMock = vi.fn(async (_url: string, _init: RequestInit) => new Response(body || null, { status }))
  vi.stubGlobal('fetch', fetchMock)
  return fetchMock
}

const headersOf = (m: ReturnType<typeof respond>) => m.mock.calls[0][1].headers as Record<string, string>

afterEach(() => {
  vi.unstubAllGlobals()
  setCsrfToken(null)
})

describe('api client', () => {
  it('takes the CSRF token from a session answer and sends it with later writes', async () => {
    respond(200, JSON.stringify({ authenticated: true, csrf_token: 'tok-1' }))
    await post('/auth/login', { email: 'a@b.c', password: 'x' })
    const m = respond(204, '')
    await post('/me/sessions/end-others')
    expect(headersOf(m)['X-CSRF-Token']).toBe('tok-1')
  })

  it('still sends the session-less marker with a stale token (after sign-out the next sign-in must work)', async () => {
    setCsrfToken('stale')
    const m = respond(200, '{}')
    await post('/auth/login', {})
    expect(headersOf(m)['X-MidgardCP']).toBe('1')
  })

  it('forgets the token when the server reports no session', async () => {
    setCsrfToken('stale')
    respond(200, JSON.stringify({ authenticated: false, csrf_token: null }))
    await api('/auth/session')
    const m = respond(200, '{}')
    await post('/auth/login', {})
    expect(headersOf(m)['X-CSRF-Token']).toBeUndefined()
  })

  it('reads problem+json codes and survives non-JSON error pages', async () => {
    respond(429, JSON.stringify({ code: 'too_many_requests' }))
    await expect(post('/auth/login')).rejects.toMatchObject({ status: 429, code: 'too_many_requests' })
    respond(502, '<html>Bad Gateway</html>')
    const err = await post('/auth/login').catch((e: unknown) => e)
    expect(err).toBeInstanceOf(ApiError)
    expect(err).toMatchObject({ status: 502, code: 'http_502' })
  })
})
