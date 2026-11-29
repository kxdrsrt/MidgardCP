import { createFileRoute } from '@tanstack/react-router'
import { Check, Copy, Download } from 'lucide-react'
import type { SVGProps } from 'react'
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
      {q.data && q.data.length > 0 && !q.data.some((d) => osOf(d) === 'mac') && (
        <p className="mt-4 flex items-center gap-2 text-sm text-muted-foreground">
          <AppleIcon className="size-4" aria-hidden /> {t('downloads.macSoon')}
        </p>
      )}
    </Page>
  )
}

type Os = 'windows' | 'mac' | null

/** The platform a download is for, read from its title, link and note (there is no separate field). */
function osOf(d: Schemas['DownloadView']): Os {
  const text = `${d.title} ${d.url} ${d.note ?? ''}`
  if (/windows|\.exe\b|\.msi\b|\bwin(32|64)\b/i.test(text)) return 'windows'
  if (/\bmac(os)?\b|\.dmg\b|osx/i.test(text)) return 'mac'
  return null
}

function WindowsIcon(props: SVGProps<SVGSVGElement>) {
  return (
    <svg viewBox="0 0 24 24" fill="currentColor" {...props}>
      <path d="M3 5.55 10.2 4.5v6.9H3zM11.1 4.37 21 3v8.4h-9.9zM3 12.6h7.2v6.9L3 18.45zM11.1 12.6H21V21l-9.9-1.37z" />
    </svg>
  )
}

function AppleIcon(props: SVGProps<SVGSVGElement>) {
  return (
    <svg viewBox="0 0 24 24" fill="currentColor" {...props}>
      <path d="M16.37 12.6c-.03-2.6 2.12-3.85 2.22-3.91-1.21-1.77-3.09-2.01-3.76-2.04-1.6-.16-3.12.94-3.93.94-.81 0-2.06-.92-3.39-.89-1.74.03-3.35 1.01-4.25 2.57-1.81 3.14-.46 7.8 1.3 10.35.86 1.25 1.89 2.65 3.24 2.6 1.3-.05 1.79-.84 3.36-.84s2.01.84 3.38.81c1.4-.02 2.29-1.27 3.14-2.52.99-1.45 1.4-2.85 1.42-2.92-.03-.01-2.72-1.04-2.75-4.15zM13.8 4.96c.72-.87 1.2-2.08 1.07-3.28-1.03.04-2.28.69-3.02 1.55-.66.77-1.24 2-1.09 3.18 1.15.09 2.32-.58 3.04-1.45z" />
    </svg>
  )
}

function DownloadCard({ d }: { d: Schemas['DownloadView'] }) {
  const { t } = useTranslation()
  const bytes = useBytes()
  const [copied, setCopied] = useState(false)
  const external = /^https?:\/\//.test(d.url)
  const os = osOf(d)
  return (
    <Card>
      <CardContent className="grid gap-3 sm:grid-cols-[1fr_auto] sm:items-center">
        <div className="grid min-w-0 gap-1">
          <div className="flex flex-wrap items-center gap-2">
            {os === 'windows' && <WindowsIcon className="size-5 shrink-0 text-muted-foreground" aria-hidden />}
            {os === 'mac' && <AppleIcon className="size-5 shrink-0 text-muted-foreground" aria-hidden />}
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
