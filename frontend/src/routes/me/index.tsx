import { Link, createFileRoute } from '@tanstack/react-router'
import { Gamepad2, Shield } from 'lucide-react'
import { useTranslation } from 'react-i18next'
import { Page } from '@/components/form'
import { PrivacyCard } from '@/components/privacy-card'
import { Badge } from '@/components/ui/badge'
import { Button } from '@/components/ui/button'
import { Card, CardContent, CardHeader, CardTitle } from '@/components/ui/card'
import { useState } from 'react'
import { FormError } from '@/components/form'
import { Label } from '@/components/ui/label'
import { api } from '@/lib/api'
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
      <PreferredRealm />
      <PrivacyCard />
    </Page>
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
