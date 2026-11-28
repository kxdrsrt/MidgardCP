import { useQuery } from '@tanstack/react-query'
import { Fingerprint, KeyRound, Mail } from 'lucide-react'
import { useId, useState } from 'react'
import { useTranslation } from 'react-i18next'
import { FormError } from '@/components/form'
import { ProviderIcon } from '@/components/provider-buttons'
import { Button, buttonVariants } from '@/components/ui/button'
import { Input } from '@/components/ui/input'
import { Label } from '@/components/ui/label'
import { api, post } from '@/lib/api'
import { providerName, startUrl, useIdentities } from '@/lib/auth'
import { cancelled, getPasskey, passkeysSupported } from '@/lib/passkey'
import { type Schemas, useSession } from '@/lib/session'

/**
 * Fresh confirmation before a sensitive step (valid 10 minutes on the server). With a password: the password.
 * Without one: a code by e-mail, or a linked account (that leaves the page and comes back to `back`).
 */
export function ReauthForm({ onDone, onCancel, back }: { onDone: () => void; onCancel?: () => void; back: string }) {
  const { t } = useTranslation()
  const id = useId()
  const account = useSession().data?.account
  const hasPassword = account?.has_password ?? true
  const identities = useIdentities(!hasPassword).data ?? []
  const [value, setValue] = useState('')
  const [sent, setSent] = useState(false)
  const [busy, setBusy] = useState(false)
  const [error, setError] = useState<unknown>(null)
  const passkeys = useQuery({
    queryKey: ['passkeys'],
    queryFn: () => api<Schemas['PasskeyView'][]>('/me/passkeys'),
    enabled: passkeysSupported(),
  }).data

  async function run(action: () => Promise<unknown>) {
    setBusy(true)
    setError(null)
    try {
      await action()
    } catch (e) {
      setError(e)
    } finally {
      setBusy(false)
    }
  }

  async function submit(e: React.FormEvent) {
    e.preventDefault()
    await run(async () => {
      await post('/auth/reauth', hasPassword ? { password: value } : { mail_code: value })
      setValue('')
      onDone()
    })
  }

  const withPasskey = passkeys && passkeys.length > 0 && (
    <Button type="button" variant="outline" className="justify-self-start" disabled={busy} onClick={() => run(async () => {
      const o = await post<Schemas['PasskeyOptions']>('/auth/reauth/passkey/options')
      let credential
      try {
        credential = await getPasskey(o.public_key as Record<string, unknown>)
      } catch (e) {
        if (cancelled(e)) return
        throw e
      }
      await post('/auth/reauth/passkey', { challenge_id: o.challenge_id, credential })
      onDone()
    })}>
      <Fingerprint /> {t('passkey.confirm')}
    </Button>
  )

  const cancel = onCancel && (
    <Button type="button" variant="ghost" onClick={onCancel}>{t('common.cancel')}</Button>
  )

  if (hasPassword) {
    return (
      <form onSubmit={submit} className="grid max-w-md gap-3">
        <p className="text-sm">{t('security.reauth')}</p>
        <div className="grid gap-1.5">
          <Label htmlFor={`${id}-pw`}>{t('auth.password')}</Label>
          <Input id={`${id}-pw`} type="password" autoComplete="current-password" value={value} onChange={(e) => setValue(e.target.value)} />
        </div>
        <FormError error={error} />
        <div className="flex flex-wrap gap-2">
          <Button type="submit" disabled={busy || !value}><KeyRound /> {t('security.reauthButton')}</Button>
          {withPasskey}
          {cancel}
        </div>
      </form>
    )
  }

  return (
    <div className="grid max-w-md gap-3">
      <p className="text-sm">{t('security.reauthNoPassword')}</p>
      {withPasskey}
      {account?.email_verified && (sent ? (
        <form onSubmit={submit} className="grid gap-3">
          <p className="text-sm text-muted-foreground" role="status">{t('security.reauthCodeSent', { email: account.email })}</p>
          <div className="grid max-w-xs gap-1.5">
            <Label htmlFor={`${id}-code`}>{t('auth.mailCode')}</Label>
            <Input id={`${id}-code`} autoComplete="one-time-code" inputMode="numeric" value={value} onChange={(e) => setValue(e.target.value)} />
          </div>
          <div className="flex gap-2">
            <Button type="submit" disabled={busy || !value}><KeyRound /> {t('security.reauthButton')}</Button>
            {cancel}
          </div>
        </form>
      ) : (
        <Button className="justify-self-start" disabled={busy} onClick={() => run(async () => {
          await post('/auth/reauth/mail')
          setSent(true)
        })}>
          <Mail /> {t('security.reauthSendCode')}
        </Button>
      ))}
      {identities.length > 0 && (
        <div className="flex flex-wrap gap-2">
          {identities.map((i) => (
            <a key={i.provider} href={startUrl(i.provider, 'reauth', back)} className={buttonVariants({ variant: 'outline' })}>
              <ProviderIcon provider={i.provider} />
              {t('security.reauthWith', { provider: providerName(i.provider) })}
            </a>
          ))}
        </div>
      )}
      {!sent && cancel && <div>{cancel}</div>}
      <FormError error={error} />
    </div>
  )
}
