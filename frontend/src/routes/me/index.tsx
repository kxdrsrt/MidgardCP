import { Link, createFileRoute } from '@tanstack/react-router'
import { Gamepad2, Shield } from 'lucide-react'
import { useTranslation } from 'react-i18next'
import { Page } from '@/components/form'
import { PrivacyCard } from '@/components/privacy-card'
import { Badge } from '@/components/ui/badge'
import { Button } from '@/components/ui/button'
import { Card, CardContent, CardHeader, CardTitle } from '@/components/ui/card'
import { useSession } from '@/lib/session'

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
      <PrivacyCard />
    </Page>
  )
}
