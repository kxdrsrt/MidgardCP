import { Link, createFileRoute } from '@tanstack/react-router'
import { useTranslation } from 'react-i18next'
import { Page } from '@/components/form'
import { RateLine, StateBadge } from '@/components/public/status-card'
import { Card, CardContent, CardHeader, CardTitle } from '@/components/ui/card'
import { Button } from '@/components/ui/button'
import { useLocalizedPage } from '@/lib/content'
import { useStatus } from '@/lib/public'
import { selectRealm, shortRealmName, useRealm } from '@/lib/realm'
import { useSite, useSiteName } from '@/lib/site'
import { cn } from '@/lib/utils'

export const Route = createFileRoute('/info')({ component: ServerInfo })

/** The text of an owner-written page (Staff → Pages: `info-<realm id>` for one realm, `info-common` for both). */
function Text({ slug, className }: { slug: string; className?: string }) {
  const { t } = useTranslation()
  const q = useLocalizedPage(slug)
  if (q.isPending) return <p className="text-sm text-muted-foreground">{t('common.loading')}</p>
  if (!q.data) return <p className="text-sm text-muted-foreground">{t('info.empty')}</p>
  return <div className={cn('article text-sm', className)} dangerouslySetInnerHTML={{ __html: q.data.html }} />
}

function RealmColumn({ id, name }: { id: string; name: string }) {
  const { t } = useTranslation()
  const status = (useStatus().data ?? []).find((s) => s.id === id)
  const facts = useSite().data?.realms.find((r) => r.id === id)
  return (
    <Card className="h-fit">
      <CardHeader className="flex flex-row items-start justify-between gap-3">
        <div className="grid gap-1">
          <CardTitle className="text-lg">{name}</CardTitle>
          <p className="text-xs tracking-wide text-muted-foreground uppercase">{t('info.only')}</p>
        </div>
        {status && <StateBadge state={status.state} />}
      </CardHeader>
      <CardContent className="grid gap-4">
        {facts && <RateLine facts={facts} />}
        <Text slug={`info-${id}`} />
        <Button asChild variant="outline" size="sm" className="w-fit">
          <Link to="/online" onClick={() => selectRealm(id)}>
            {t('info.details')}
          </Link>
        </Button>
      </CardContent>
    </Card>
  )
}

function ServerInfo() {
  const { t } = useTranslation()
  const { realms } = useRealm()
  const siteName = useSiteName()
  // HR on the left, the second realm on the right; what both have is the column in the middle (first on small screens)
  const [left, right] = realms
  return (
    <Page title={t('info.title')} wide>
      <p className="max-w-2xl text-muted-foreground">{t('info.lead')}</p>
      <div className="grid items-start gap-4 lg:grid-cols-[1fr_1.25fr_1fr]">
        {left && (
          <div className="lg:order-1">
            <RealmColumn id={left.id} name={shortRealmName(left.name, siteName)} />
          </div>
        )}
        <Card className="h-fit lg:order-2 max-lg:order-first">
          <CardHeader>
            <CardTitle className="text-lg">{t('info.both')}</CardTitle>
          </CardHeader>
          <CardContent>
            <Text slug="info-common" />
          </CardContent>
        </Card>
        {right && (
          <div className="lg:order-3">
            <RealmColumn id={right.id} name={shortRealmName(right.name, siteName)} />
          </div>
        )}
      </div>
    </Page>
  )
}
