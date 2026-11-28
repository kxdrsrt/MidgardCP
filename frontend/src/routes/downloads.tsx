import { createFileRoute } from '@tanstack/react-router'
import { Check, Copy, Download } from 'lucide-react'
import { useState } from 'react'
import { useTranslation } from 'react-i18next'
import { FormError, Page } from '@/components/form'
import { Loading } from '@/components/loading'
import { Badge } from '@/components/ui/badge'
import { Button } from '@/components/ui/button'
import { Card, CardContent } from '@/components/ui/card'
import { useBytes, useDownloads } from '@/lib/content'
import type { Schemas } from '@/lib/session'

export const Route = createFileRoute('/downloads')({ component: Downloads })

function Downloads() {
  const { t } = useTranslation()
  const q = useDownloads()
  return (
    <Page title={t('downloads.title')}>
      {q.isPending && <Loading rows={3} />}
      <FormError error={q.error} />
      {q.data?.length === 0 && <p className="text-muted-foreground">{t('downloads.none')}</p>}
      <div className="grid gap-4">
        {q.data?.map((d) => (
          <DownloadCard key={d.id} d={d} />
        ))}
      </div>
    </Page>
  )
}

function DownloadCard({ d }: { d: Schemas['DownloadView'] }) {
  const { t } = useTranslation()
  const bytes = useBytes()
  const [copied, setCopied] = useState(false)
  const external = /^https?:\/\//.test(d.url)
  return (
    <Card>
      <CardContent className="grid gap-3 sm:grid-cols-[1fr_auto] sm:items-center">
        <div className="grid min-w-0 gap-1">
          <div className="flex flex-wrap items-center gap-2">
            <h2 className="text-lg font-semibold">{d.title}</h2>
            {d.version && <Badge variant="secondary">{d.version}</Badge>}
            {d.size_bytes != null && <span className="text-sm text-muted-foreground tabular-nums">{bytes(d.size_bytes)}</span>}
          </div>
          {d.note && <p className="text-sm text-muted-foreground">{d.note}</p>}
          {d.sha256 && (
            <div className="flex min-w-0 items-center gap-1 text-xs text-muted-foreground">
              <span className="shrink-0">SHA-256</span>
              <code className="truncate font-mono" title={d.sha256}>{d.sha256}</code>
              <Button
                variant="ghost"
                size="icon-xs"
                aria-label={copied ? t('downloads.copied') : t('downloads.copy')}
                onClick={() => navigator.clipboard.writeText(d.sha256!).then(() => {
                  setCopied(true)
                  setTimeout(() => setCopied(false), 1500)
                })}
              >
                {copied ? <Check /> : <Copy />}
              </Button>
            </div>
          )}
        </div>
        <Button asChild size="lg" className="justify-self-start">
          <a href={d.url} {...(external ? { rel: 'noopener noreferrer nofollow' } : {})} download={external ? undefined : ''}>
            <Download /> {t('downloads.get')}
          </a>
        </Button>
      </CardContent>
    </Card>
  )
}
