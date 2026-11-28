// Small JSON client for /api/v1. State-changing requests carry the session's CSRF token, or the custom
// header X-MidgardCP before there is a session (docs/04 §5, server: crates/midgard-server/src/api/mod.rs).

export class ApiError extends Error {
  readonly status: number
  readonly code: string
  constructor(status: number, code: string) {
    super(code)
    this.status = status
    this.code = code
  }
}

let csrfToken: string | null = null

export function setCsrfToken(token: string | null | undefined) {
  csrfToken = token ?? null
}

export async function api<T = unknown>(path: string, init: { method?: string; body?: unknown } = {}): Promise<T> {
  const method = init.method ?? 'GET'
  const headers: Record<string, string> = { Accept: 'application/json' }
  if (init.body !== undefined) headers['Content-Type'] = 'application/json'
  if (method !== 'GET' && method !== 'HEAD') {
    // Both: the server checks the token if the request has a session, the custom header otherwise.
    headers['X-MidgardCP'] = '1'
    if (csrfToken) headers['X-CSRF-Token'] = csrfToken
  }
  const res = await fetch(`/api/v1${path}`, {
    method,
    headers,
    credentials: 'same-origin',
    body: init.body === undefined ? undefined : JSON.stringify(init.body),
  })
  const text = await res.text()
  let data = null
  try {
    data = text ? JSON.parse(text) : null
  } catch {
    // Not JSON (e.g. an error page of a reverse proxy): handled by the status below.
  }
  if (data && typeof data === 'object' && 'csrf_token' in data) setCsrfToken(data.csrf_token as string | null)
  if (!res.ok) throw new ApiError(res.status, (data && data.code) || 'http_' + res.status)
  return data as T
}

export const post = <T = unknown>(path: string, body: unknown = {}) => api<T>(path, { method: 'POST', body })
export const del = <T = unknown>(path: string) => api<T>(path, { method: 'DELETE' })

/** Sends a file as the raw request body (e.g. the landing page banner). */
/**
 * Large upload with progress (fetch cannot report upload progress). `onProgress` gets 0..1; `signal` aborts.
 */
export function uploadWithProgress<T = unknown>(
  path: string,
  file: Blob,
  contentType: string,
  onProgress: (fraction: number) => void,
  signal?: AbortSignal,
): Promise<T> {
  return new Promise((resolve, reject) => {
    const xhr = new XMLHttpRequest()
    xhr.open('POST', `/api/v1${path}`)
    xhr.setRequestHeader('Accept', 'application/json')
    xhr.setRequestHeader('Content-Type', contentType)
    xhr.setRequestHeader('X-MidgardCP', '1')
    if (csrfToken) xhr.setRequestHeader('X-CSRF-Token', csrfToken)
    xhr.upload.onprogress = (e) => e.lengthComputable && onProgress(e.loaded / e.total)
    xhr.onload = () => {
      let data: unknown = null
      try {
        data = JSON.parse(xhr.responseText)
      } catch {
        /* empty or not JSON */
      }
      if (xhr.status >= 200 && xhr.status < 300) return resolve(data as T)
      const code = (data as { code?: string } | null)?.code
      reject(new ApiError(xhr.status, code || (xhr.status === 413 ? 'upload_too_large' : 'http_' + xhr.status)))
    }
    xhr.onerror = () => reject(new ApiError(0, 'upload_interrupted'))
    xhr.onabort = () => reject(new ApiError(0, 'aborted'))
    signal?.addEventListener('abort', () => xhr.abort())
    xhr.send(file)
  })
}

export async function upload<T = unknown>(path: string, file: Blob, method: 'POST' | 'PUT' = 'POST'): Promise<T> {
  const headers: Record<string, string> = {
    Accept: 'application/json',
    'Content-Type': file.type || 'application/octet-stream',
    'X-MidgardCP': '1',
  }
  if (csrfToken) headers['X-CSRF-Token'] = csrfToken
  const res = await fetch(`/api/v1${path}`, { method, headers, credentials: 'same-origin', body: file })
  const data = await res.json().catch(() => null)
  if (!res.ok) throw new ApiError(res.status, (data && data.code) || (res.status === 413 ? 'too_large' : 'http_' + res.status))
  return data as T
}
