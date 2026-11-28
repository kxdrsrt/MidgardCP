import { useLocation, useNavigate } from '@tanstack/react-router'
import { Download, Trash2 } from 'lucide-react'
import { useId, useState } from 'react'
import { useTranslation } from 'react-i18next'
import { FormError } from '@/components/form'
import { ReauthForm } from '@/components/reauth-form'
import { Button } from '@/components/ui/button'
import { Card, CardContent, CardHeader, CardTitle } from '@/components/ui/card'
import { Input } from '@/components/ui/input'
import { Label } from '@/components/ui/label'
import { ApiError, api, post } from '@/lib/api'
import { useSetSession } from '@/lib/session'

/** Download your data and delete your account (GDPR). Both ask for a fresh confirmation when the last one is old. */
export function PrivacyCard() {
  const { t } = useTranslation()
  const id = useId()
  const navigate = useNavigate()
  const back = useLocation({ select: (l) => l.pathname })
  const setSession = useSetSession()
  const [pending, setPending] = useState<(() => Promise<void>) | null>(null)
  const [deleting, setDeleting] = useState(false)
  const [deleted, setDeleted] = useState(false)
  const [word, setWord] = useState('')
  const [busy, setBusy] = useState(false)
  const [error, setError] = useState<unknown>(null)
  const confirmWord = t('privacy.word')

  /** Runs `action`; if the server wants a fresh confirmation, asks for it and runs it again. */
  async function guarded(action: () => Promise<void>) {
    setError(null)
    setBusy(true)
    try {
      await action()
    } catch (e) {
      if (e instanceof ApiError && e.code === 'reauth_required') setPending(() => action)
      else setError(e)
    } finally {
      setBusy(false)
    }
  }

  async function download() {
    const data = await api<unknown>('/me/export')
    const url = URL.createObjectURL(new Blob([JSON.stringify(data, null, 2)], { type: 'application/json' }))
    const a = document.createElement('a')
    a.href = url
    a.download = `midgardcp-data-${new Date().toISOString().slice(0, 10)}.json`
    document.body.append(a)
    a.click()
    a.remove()
    // Freed later: revoking right after click() can cancel the download before it starts.
    setTimeout(() => URL.revokeObjectURL(url), 1000)
  }

  async function remove() {
    await post('/me/delete', { confirm: true })
    // Say what happened before the signed-out session sends this page away.
    setDeleted(true)
  }

  async function leave() {
    // Leave the account pages first; signing out on them would send the browser to the sign-in page.
    await navigate({ to: '/' })
    setSession({ authenticated: false, mfa_required: false, must_enroll_2fa: false, csrf_token: null, account: null })
  }

  if (deleted) {
    return (
      <Card>
        <CardContent className="grid gap-3 py-6">
          <p className="font-medium">{t('privacy.doneTitle')}</p>
          <p className="text-sm text-muted-foreground">{t('privacy.doneText')}</p>
          <Button className="justify-self-start" onClick={leave}>{t('privacy.doneButton')}</Button>
        </CardContent>
      </Card>
    )
  }

  return (
    <Card>
      <CardHeader><CardTitle className="text-base">{t('privacy.title')}</CardTitle></CardHeader>
      <CardContent className="grid gap-4">
        <p className="text-sm text-muted-foreground">{t('privacy.lead')}</p>
        {pending ? (
          <ReauthForm
            back={back}
            onDone={() => {
              const action = pending
              setPending(null)
              void guarded(action)
            }}
            onCancel={() => setPending(null)}
          />
        ) : deleting ? (
          <div className="grid gap-3 rounded-lg border border-destructive/40 p-4">
            <p className="font-medium">{t('privacy.deleteTitle')}</p>
            <ul className="list-disc space-y-1 pl-5 text-sm text-muted-foreground">
              <li>{t('privacy.gone')}</li>
              <li>{t('privacy.inbox')}</li>
              <li>{t('privacy.stays')}</li>
              <li>{t('privacy.game')}</li>
            </ul>
            <div className="grid max-w-xs gap-1.5">
              <Label htmlFor={`${id}-word`}>{t('privacy.type', { word: confirmWord })}</Label>
              <Input id={`${id}-word`} autoComplete="off" value={word} onChange={(e) => setWord(e.target.value)} />
            </div>
            <div className="flex flex-wrap gap-2">
              <Button variant="destructive" disabled={busy || word.trim().toUpperCase() !== confirmWord} onClick={() => guarded(remove)}>
                <Trash2 /> {t('privacy.deleteNow')}
              </Button>
              <Button variant="ghost" onClick={() => { setDeleting(false); setWord('') }}>{t('common.cancel')}</Button>
            </div>
          </div>
        ) : (
          <div className="flex flex-wrap gap-2">
            <Button variant="outline" disabled={busy} onClick={() => guarded(download)}>
              <Download /> {t('privacy.export')}
            </Button>
            <Button variant="ghost" className="text-destructive hover:text-destructive" onClick={() => setDeleting(true)}>
              <Trash2 /> {t('privacy.delete')}
            </Button>
          </div>
        )}
        <FormError error={error} />
      </CardContent>
    </Card>
  )
}
