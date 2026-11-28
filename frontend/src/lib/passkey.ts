// Passkeys in the browser: the server sends WebAuthn options as JSON with base64url for binary fields and wants the
// credential back the same way (PublicKeyCredential.toJSON()). Converted by hand: parseCreationOptionsFromJSON and
// toJSON() are not in every browser that can do passkeys.

type Json = Record<string, unknown>

function fromB64(s: string): ArrayBuffer {
  const b64 = s.replace(/-/g, '+').replace(/_/g, '/')
  const bin = atob(b64 + '='.repeat((4 - (b64.length % 4)) % 4))
  const out = new Uint8Array(bin.length)
  for (let i = 0; i < bin.length; i++) out[i] = bin.charCodeAt(i)
  return out.buffer
}

function toB64(buf: ArrayBuffer): string {
  const bytes = new Uint8Array(buf)
  let bin = ''
  for (const b of bytes) bin += String.fromCharCode(b)
  return btoa(bin).replace(/\+/g, '-').replace(/\//g, '_').replace(/=+$/, '')
}

const ids = (list: unknown) => ((list as { id: string; type: string }[] | undefined) ?? []).map((c) => ({ ...c, id: fromB64(c.id), type: 'public-key' as const }))

export function passkeysSupported(): boolean {
  return typeof window !== 'undefined' && typeof window.PublicKeyCredential === 'function' && !!navigator.credentials
}

/** The user closed the browser's dialog (or it timed out): not an error worth showing. */
export function cancelled(e: unknown): boolean {
  return e instanceof DOMException && (e.name === 'NotAllowedError' || e.name === 'AbortError')
}

/** `navigator.credentials.create()` with the server's options; the new credential as the server wants it. */
export async function createPasskey(publicKey: Json) {
  const user = publicKey.user as Json
  const cred = (await navigator.credentials.create({
    publicKey: {
      ...(publicKey as unknown as PublicKeyCredentialCreationOptions),
      challenge: fromB64(publicKey.challenge as string),
      user: { ...(user as unknown as PublicKeyCredentialUserEntity), id: fromB64(user.id as string) },
      excludeCredentials: ids(publicKey.excludeCredentials),
    },
  })) as PublicKeyCredential
  const r = cred.response as AuthenticatorAttestationResponse
  return {
    id: cred.id,
    rawId: toB64(cred.rawId),
    type: cred.type,
    response: {
      clientDataJSON: toB64(r.clientDataJSON),
      attestationObject: toB64(r.attestationObject),
      transports: r.getTransports?.() ?? [],
    },
  }
}

/** `navigator.credentials.get()` with the server's options; the assertion as the server wants it. */
export async function getPasskey(publicKey: Json) {
  const cred = (await navigator.credentials.get({
    publicKey: {
      ...(publicKey as unknown as PublicKeyCredentialRequestOptions),
      challenge: fromB64(publicKey.challenge as string),
      allowCredentials: ids(publicKey.allowCredentials),
    },
  })) as PublicKeyCredential
  const r = cred.response as AuthenticatorAssertionResponse
  return {
    id: cred.id,
    rawId: toB64(cred.rawId),
    type: cred.type,
    response: {
      clientDataJSON: toB64(r.clientDataJSON),
      authenticatorData: toB64(r.authenticatorData),
      signature: toB64(r.signature),
      userHandle: r.userHandle ? toB64(r.userHandle) : null,
    },
  }
}

/** A first name for a new passkey: the kind of device it is made on. */
export function deviceName(): string {
  const ua = navigator.userAgent
  if (/iPhone/.test(ua)) return 'iPhone'
  if (/iPad/.test(ua)) return 'iPad'
  if (/Android/.test(ua)) return 'Android'
  if (/Macintosh|Mac OS X/.test(ua)) return 'Mac'
  if (/Windows/.test(ua)) return 'Windows'
  if (/Linux/.test(ua)) return 'Linux'
  return 'Passkey'
}
