import { createFileRoute } from '@tanstack/react-router'
import { Check, Copy, Download, Hourglass } from 'lucide-react'
import { useState, type ComponentType, type SVGProps } from 'react'
import { useTranslation } from 'react-i18next'
import { FormError, Page } from '@/components/form'
import { Loading } from '@/components/loading'
import { AppleIcon, LinuxIcon, WindowsIcon } from '@/components/os-icons'
import { Badge } from '@/components/ui/badge'
import { Button } from '@/components/ui/button'
import { Card, CardContent } from '@/components/ui/card'
import { useBytes, useDownloads } from '@/lib/content'
import type { Schemas } from '@/lib/session'

type View = Schemas['DownloadView']
type Os = 'windows' | 'mac' | 'linux'
type Variant = 'installer' | 'small' | 'full'

const PLATFORMS: { os: Os; icon: ComponentType<SVGProps<SVGSVGElement>>; label: string }[] = [
  { os: 'windows', icon: WindowsIcon, label: 'downloads.platformWindows' },
  { os: 'mac', icon: AppleIcon, label: 'downloads.platformMac' },
  { os: 'linux', icon: LinuxIcon, label: 'downloads.platformLinux' },
]

/** The platform a download is for, read from its title, link and note (there is no separate field). */
function osOf(d: View): Os | null {
  const text = `${d.title} ${d.url} ${d.note ?? ''}`
  if (/windows|\.exe\b|\.msi\b|\bwin(32|64)\b/i.test(text)) return 'windows'
  if (/\bmac(os)?\b|\.dmg\b|osx/i.test(text)) return 'mac'
  if (/linux|\.appimage\b|\.deb\b|\.rpm\b/i.test(text)) return 'linux'
  return null
}

/** "installer" (a small program that downloads the rest), "small" (small, lite, mini, klein) or the full client. */
function variantOf(d: View): Variant {
  const text = `${d.title} ${d.url}`
  if (/install|setup/i.test(text)) return 'installer'
  return /small|lite|mini|klein/i.test(text) ? 'small' : 'full'
}

export const Route = createFileRoute('/downloads')({ component: Downloads })

function Downloads() {
  const { t } = useTranslation()
  const q = useDownloads()
  const slots = new Map<string, View>()
  const other: View[] = []
  for (const d of q.data ?? []) {
    const os = osOf(d)
    const key = os ? `${os}/${variantOf(d)}` : ''
    if (os && !slots.has(key)) slots.set(key, d)
    else other.push(d)
  }
  // left: the installer (or the small client), right: the full client
  const tiles = (os: Os) => [slots.get(`${os}/installer`) ?? slots.get(`${os}/small`), slots.get(`${os}/full`)]
  return (
    <Page title={t('downloads.title')} wide>
      {q.isPending && <Loading rows={3} />}
      <FormError error={q.error} />
      {q.data?.length === 0 && <p className="text-muted-foreground">{t('downloads.none')}</p>}
      {q.data && q.data.length > 0 && (
        <div className="grid grid-cols-[minmax(0,1fr)] gap-8">
          {/* Platform sections only once at least one download is recognised as for a platform; otherwise they would all say "coming soon" above a file that is simply not named after its system. */}
          {(slots.size > 0 ? PLATFORMS : []).map(({ os, icon: Icon, label }) => (
            <section key={os} className="grid grid-cols-[minmax(0,1fr)] gap-3" aria-labelledby={`dl-${os}`}>
              <h2 id={`dl-${os}`} className="flex items-center gap-2.5 text-xl font-semibold">
                <Icon className="size-6 text-muted-foreground" aria-hidden /> {t(label)}
              </h2>
              {tiles(os).every((d) => !d) ? (
                <SoonRow />
              ) : slots.has(`${os}/installer`) ? (
                // One path for everyone: the installer (it brings the patcher) and asks full or small client itself.
                // Offline packages and the like are only a slim alternative below it.
                <div className="grid grid-cols-[minmax(0,1fr)] gap-3">
                  <Tile d={slots.get(`${os}/installer`)!} variant="installer" choice />
                  {[slots.get(`${os}/small`), slots.get(`${os}/full`)].flatMap((d) => (d ? [<AlternativeRow key={d.id} d={d} />] : []))}
                </div>
              ) : (
                <div className="grid grid-cols-[minmax(0,1fr)] gap-4 md:grid-cols-2">
                  {tiles(os).map((d, i) => {
                    const v = i === 0 ? 'installer' : 'full'
                    return d ? <Tile key={v} d={d} variant={variantOf(d)} /> : <SoonTile key={v} variant={v} />
                  })}
                </div>
              )}
            </section>
          ))}
          {other.length > 0 && (
            <div className="grid grid-cols-[minmax(0,1fr)] gap-4 md:grid-cols-2">
              {other.map((d) => (
                <Tile key={d.id} d={d} variant={variantOf(d)} />
              ))}
            </div>
          )}
        </div>
      )}
    </Page>
  )
}

/** A platform without any download yet: one slim row instead of two empty tiles. */
function SoonRow() {
  const { t } = useTranslation()
  return (
    <div className="flex items-center gap-3 rounded-xl border border-dashed px-5 py-4 text-muted-foreground">
      <Hourglass className="size-5 shrink-0" aria-hidden />
      <p className="font-medium">{t('downloads.soon')}</p>
    </div>
  )
}

/** A further file next to the installer (an offline package): one slim row, not a tile of its own. */
function AlternativeRow({ d }: { d: View }) {
  const { t } = useTranslation()
  const bytes = useBytes()
  const external = /^https?:\/\//.test(d.url)
  return (
    <div className="flex flex-wrap items-center gap-x-4 gap-y-2 rounded-xl border px-5 py-3 text-sm">
      <div className="min-w-0 flex-1">
        <p className="font-medium">{t('downloads.alternative')}: {d.title}</p>
        {d.note && <p className="text-muted-foreground">{d.note}</p>}
      </div>
      {d.size_bytes != null && <span className="font-semibold tabular-nums">{bytes(d.size_bytes)}</span>}
      <Button asChild variant="outline">
        <a href={d.url} {...(external ? { rel: 'noopener noreferrer nofollow' } : {})} download={external ? undefined : ''}>
          <Download /> {t('downloads.get')}
        </a>
      </Button>
    </div>
  )
}

function SoonTile({ variant }: { variant: Variant }) {
  const { t } = useTranslation()
  return (
    <div className="grid min-h-48 place-content-center justify-items-center gap-2 rounded-xl border border-dashed p-6 text-center text-muted-foreground">
      <Badge variant="outline">{t(`downloads.${variant}`)}</Badge>
      <Hourglass className="size-7" aria-hidden />
      <p className="text-lg font-medium">{t('downloads.soon')}</p>
    </div>
  )
}

function Tile({ d, variant, choice }: { d: View; variant: Variant; choice?: boolean }) {
  const { t } = useTranslation()
  const bytes = useBytes()
  const [copied, setCopied] = useState(false)
  const external = /^https?:\/\//.test(d.url)
  return (
    <Card className="h-full">
      <CardContent className="flex h-full min-h-48 flex-col gap-3">
        <div className="flex flex-wrap items-center gap-2">
          <Badge variant={variant === 'installer' ? 'default' : 'secondary'}>{t(`downloads.${variant}`)}</Badge>
          {d.version && <Badge variant="outline">{d.version}</Badge>}
        </div>
        <div className="flex flex-wrap items-baseline justify-between gap-x-3">
          <h3 className="text-lg font-semibold">{d.title}</h3>
          {d.size_bytes != null && <span className="text-2xl font-semibold tabular-nums">{bytes(d.size_bytes)}</span>}
        </div>
        {d.note && <p className="text-sm text-muted-foreground">{d.note}</p>}
        {choice && (
          <div className="grid gap-1.5 rounded-lg bg-muted/50 px-4 py-3 text-sm">
            <p className="font-medium">{t('downloads.choiceTitle')}</p>
            <ul className="grid gap-1 text-muted-foreground sm:grid-cols-2">
              <li><span className="font-medium text-foreground">{t('downloads.choiceFull')}</span> – {t('downloads.choiceFullText')}</li>
              <li><span className="font-medium text-foreground">{t('downloads.choiceSmall')}</span> – {t('downloads.choiceSmallText')}</li>
            </ul>
          </div>
        )}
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
        <Button asChild size="lg" className="mt-auto w-full">
          <a href={d.url} {...(external ? { rel: 'noopener noreferrer nofollow' } : {})} download={external ? undefined : ''}>
            <Download /> {t('downloads.get')}
          </a>
        </Button>
      </CardContent>
    </Card>
  )
}
