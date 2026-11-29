import { Link, createFileRoute } from '@tanstack/react-router'
import { Gamepad2, Shield } from 'lucide-react'
import { useTranslation } from 'react-i18next'
import { AvatarPicker } from '@/components/avatar-picker'
import { Page } from '@/components/form'
import { PrivacyCard } from '@/components/privacy-card'
import { Badge } from '@/components/ui/badge'
import { Button } from '@/components/ui/button'
import { Card, CardContent, CardHeader, CardTitle } from '@/components/ui/card'
import { useState } from 'react'
import { FormError } from '@/components/form'
import { Label } from '@/components/ui/label'
import { api, del, upload } from '@/lib/api'
import { selectRealm, useRealm } from '@/lib/realm'
import { type SessionView, useSession, useSetSession } from '@/lib/session'

export const Route = createFileRoute('/me/')({ component: Me })

function Me() {
  const { t } = useTranslation()
  const a = useSession().data?.account
  if (!a) return null
  return (
    <Page title={t('me.title')}>
      <Card>
        <CardHeader>
          <CardTitle className="flex flex-wrap items-center gap-2">
            {a.display_name}
            {a.is_admin && <Badge>{t('me.admin')}</Badge>}
          </CardTitle>
        </CardHeader>
        <CardContent className="grid gap-2 text-sm">
          <div>
            {a.email} · <span className={a.email_verified ? 'text-success' : 'text-warning'}>{a.email_verified ? t('me.verified') : t('me.notVerified')}</span>
          </div>
          <div>
            {t('me.twoFactor')}: {a.has_totp ? t('me.on') : t('me.off')}
          </div>
          <div className="flex gap-2 pt-2">
            <Button asChild>
              <Link to="/me/accounts"><Gamepad2 /> {t('nav.gameAccounts')}</Link>
            </Button>
            <Button asChild variant="outline">
              <Link to="/me/security"><Shield /> {t('nav.security')}</Link>
            </Button>
          </div>
        </CardContent>
      </Card>
      <ProfilePicture />
      <PreferredRealm />
      <PrivacyCard />
    </Page>
  )
}

/** The profile picture of the master account: the forum shows the same one. */
function ProfilePicture() {
  const { t } = useTranslation()
  const account = useSession().data?.account
  const setSession = useSetSession()
  const [busy, setBusy] = useState(false)
  const [error, setError] = useState<unknown>(null)
  if (!account) return null

  async function run(job: () => Promise<SessionView>) {
    setBusy(true)
    setError(null)
    try {
      setSession(await job())
    } catch (e) {
      setError(e)
    } finally {
      setBusy(false)
    }
  }

  return (
    <Card>
      <CardHeader>
        <CardTitle>{t('avatar.title')}</CardTitle>
      </CardHeader>
      <CardContent className="grid gap-3">
        <AvatarPicker
          preview={account.avatar_url ?? null}
          name={account.display_name}
          busy={busy}
          onPick={(b) => run(() => upload<SessionView>('/me/avatar', b, 'PUT'))}
          onRemove={() => run(() => del<SessionView>('/me/avatar'))}
        />
        <FormError error={error} />
      </CardContent>
    </Card>
  )
}

/** Which realm the pages show first; the chips in the header still switch it for the moment. */
function PreferredRealm() {
  const { t } = useTranslation()
  const { realms } = useRealm()
  const account = useSession().data?.account
  const setSession = useSetSession()
  const [error, setError] = useState<unknown>(null)
  const [saved, setSaved] = useState(false)
  if (!account || realms.length < 2) return null

  async function save(id: string) {
    setError(null)
    setSaved(false)
    try {
      const s = await api<SessionView>('/me/preferences', { method: 'PUT', body: { preferred_realm: id || null } })
      setSession(s)
      if (id) selectRealm(id)
      setSaved(true)
    } catch (e) {
      setError(e)
    }
  }

  return (
    <Card>
      <CardHeader>
        <CardTitle>{t('me.preferredRealm')}</CardTitle>
      </CardHeader>
      <CardContent className="grid gap-2">
        <Label htmlFor="preferred-realm" className="sr-only">
          {t('me.preferredRealm')}
        </Label>
        <select
          id="preferred-realm"
          className="h-9 w-full max-w-xs rounded-md border border-input bg-transparent px-2.5 text-sm outline-none focus-visible:ring-[3px] focus-visible:ring-ring/50"
          value={account.preferred_realm ?? ''}
          onChange={(e) => void save(e.target.value)}
        >
          <option value="">{t('me.preferredRealmFirst')}</option>
          {realms.map((r) => (
            <option key={r.id} value={r.id}>
              {r.name}
            </option>
          ))}
        </select>
        <p className="text-xs text-muted-foreground" role="status">
          {saved ? t('me.preferredRealmSaved') : t('me.preferredRealmHint')}
        </p>
        <FormError error={error} />
      </CardContent>
    </Card>
  )
}
