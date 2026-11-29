import { useQuery, useQueryClient } from '@tanstack/react-query'
import { createFileRoute } from '@tanstack/react-router'
import { ImageUp, Plus, Save, Trash2, X } from 'lucide-react'
import { useRef, useState } from 'react'
import { useTranslation } from 'react-i18next'
import { FormError, Notice } from '@/components/form'
import { Loading } from '@/components/loading'
import { MarkdownField } from '@/components/markdown-field'
import { Button } from '@/components/ui/button'
import { Card, CardContent, CardHeader, CardTitle } from '@/components/ui/card'
import { Input } from '@/components/ui/input'
import { Label } from '@/components/ui/label'
import { api, del, upload } from '@/lib/api'
import type { Schemas } from '@/lib/session'
import { useSite } from '@/lib/site'
import { FluxcpImport } from '@/components/admin/fluxcp-import'
import { usePermissions } from '@/lib/permissions'
import { useRealm } from '@/lib/realm'

export const Route = createFileRoute('/admin/site')({ component: SiteSettings })

type Body = Schemas['SiteBody']

function SiteSettings() {
  const q = useQuery({ queryKey: ['admin-site'], queryFn: () => api<Body>('/admin/site') })
  if (!q.data) return <Loading rows={6} />
  return <Form initial={q.data} />
}

function Form({ initial }: { initial: Body }) {
  const { t } = useTranslation()
  const me = usePermissions().data
  const admin = !!me?.permissions.includes('*')
  const realm = useRealm().realm
  const qc = useQueryClient()
  const [b, setB] = useState<Body>(initial)
  const [msg, setMsg] = useState('')
  const [error, setError] = useState<unknown>(null)
  const set = (p: Partial<Body>) => setB((old) => ({ ...old, ...p }))

  async function save() {
    setError(null)
    setMsg('')
    try {
      await api('/admin/site', { method: 'PUT', body: b })
      setMsg(t('admin.saved'))
      await qc.invalidateQueries({ queryKey: ['site'] })
    } catch (e) {
      setError(e)
    }
  }

  return (
    <div className="grid gap-4">
      <h1 className="text-2xl font-semibold">{t('site.title')}</h1>
      <p className="max-w-2xl text-sm text-muted-foreground">{t('site.lead')}</p>
      <Banner />
      <Card>
        <CardHeader><CardTitle className="text-base">{t('site.texts')}</CardTitle></CardHeader>
        <CardContent className="grid gap-4">
          <div className="grid gap-1.5">
            <Label htmlFor="site-name">{t('site.name')}</Label>
            <Input id="site-name" value={b.name} maxLength={60} onChange={(e) => set({ name: e.target.value })} placeholder="My RO Server" />
          </div>
          <div className="grid gap-1.5">
            <Label htmlFor="site-tagline">{t('site.tagline')}</Label>
            <Input id="site-tagline" value={b.tagline} maxLength={200} onChange={(e) => set({ tagline: e.target.value })} placeholder={t('site.taglinePlaceholder')} />
          </div>
          <MarkdownField id="site-about" label={t('site.aboutField')} value={b.about} onChange={(about) => set({ about })} onError={setError} />
        </CardContent>
      </Card>
      <Card>
        <CardHeader><CardTitle className="text-base">{t('site.links')}</CardTitle></CardHeader>
        <CardContent className="grid gap-3">
          <p className="text-xs text-muted-foreground">{t('site.linksHint')}</p>
          {b.links.map((l, i) => (
            <div key={i} className="grid grid-cols-[1fr_2fr_auto] items-end gap-2">
              <div className="grid gap-1.5">
                <Label htmlFor={`link-${i}-label`}>{t('site.linkLabel')}</Label>
                <Input id={`link-${i}-label`} value={l.label} maxLength={40} onChange={(e) => set({ links: b.links.map((x, j) => (j === i ? { ...x, label: e.target.value } : x)) })} />
              </div>
              <div className="grid gap-1.5">
                <Label htmlFor={`link-${i}-url`}>{t('downloads.url')}</Label>
                <Input id={`link-${i}-url`} type="url" inputMode="url" value={l.url} onChange={(e) => set({ links: b.links.map((x, j) => (j === i ? { ...x, url: e.target.value } : x)) })} placeholder="https://discord.gg/…" />
              </div>
              <Button variant="ghost" size="icon" aria-label={t('site.remove')} onClick={() => set({ links: b.links.filter((_, j) => j !== i) })}>
                <X />
              </Button>
            </div>
          ))}
          {b.links.length < 8 && (
            <Button variant="outline" size="sm" className="justify-self-start" onClick={() => set({ links: [...b.links, { label: '', url: '' }] })}>
              <Plus /> {t('site.addLink')}
            </Button>
          )}
        </CardContent>
      </Card>
      <Card>
        <CardHeader><CardTitle className="text-base">{t('site.highlights')}</CardTitle></CardHeader>
        <CardContent className="grid gap-3">
          <p className="text-xs text-muted-foreground">{t('site.highlightsHint')}</p>
          {b.highlights.map((h, i) => (
            <div key={i} className="grid grid-cols-[1fr_auto] items-start gap-2">
              <div className="grid gap-2">
                <Input aria-label={t('site.highlightTitle')} value={h.title} maxLength={60} placeholder={t('site.highlightTitle')} onChange={(e) => set({ highlights: b.highlights.map((x, j) => (j === i ? { ...x, title: e.target.value } : x)) })} />
                <Input aria-label={t('site.highlightText')} value={h.text} maxLength={300} placeholder={t('site.highlightText')} onChange={(e) => set({ highlights: b.highlights.map((x, j) => (j === i ? { ...x, text: e.target.value } : x)) })} />
              </div>
              <Button variant="ghost" size="icon" aria-label={t('site.remove')} onClick={() => set({ highlights: b.highlights.filter((_, j) => j !== i) })}>
                <X />
              </Button>
            </div>
          ))}
          {b.highlights.length < 6 && (
            <Button variant="outline" size="sm" className="justify-self-start" onClick={() => set({ highlights: [...b.highlights, { title: '', text: '' }] })}>
              <Plus /> {t('site.addHighlight')}
            </Button>
          )}
        </CardContent>
      </Card>
      <Card>
        <CardHeader><CardTitle className="text-base">{t('site.previews')}</CardTitle></CardHeader>
        <CardContent className="grid gap-4">
          <p className="text-xs text-muted-foreground">{t('site.previewsHint')}</p>
          {(b.preview_defaults ?? []).map((d) => {
            const own = b.previews?.[d.path] ?? { title: '', description: '' }
            const edit = (p: Partial<typeof own>) => set({ previews: { ...b.previews, [d.path]: { ...own, ...p } } })
            return (
              <div key={d.path} className="grid gap-2 rounded-md border p-3">
                <p className="text-sm font-medium">
                  {d.name} <span className="font-mono text-xs text-muted-foreground">{d.path}</span>
                </p>
                <Input aria-label={t('site.previewTitle')} value={own.title} maxLength={80} placeholder={`${b.name || 'MidgardCP'} – ${d.name}`} onChange={(e) => edit({ title: e.target.value })} />
                <Input aria-label={t('site.previewText')} value={own.description} maxLength={300} placeholder={d.description} onChange={(e) => edit({ description: e.target.value })} />
              </div>
            )
          })}
        </CardContent>
      </Card>
      {msg && <Notice>{msg}</Notice>}
      <FormError error={error} />
      <Button className="justify-self-start" onClick={save}>
        <Save /> {t('common.save')}
      </Button>
      {admin && realm && <FluxcpImport key={realm.id} realmId={realm.id} realmName={realm.name} />}
    </div>
  )
}

function Banner() {
  const { t } = useTranslation()
  const qc = useQueryClient()
  const url = useSite().data?.hero_url ?? null
  const input = useRef<HTMLInputElement>(null)
  const [busy, setBusy] = useState(false)
  const [error, setError] = useState<unknown>(null)

  async function send(file: File) {
    setBusy(true)
    setError(null)
    try {
      await upload('/admin/site/hero', file)
      await qc.invalidateQueries({ queryKey: ['site'] })
    } catch (e) {
      setError(e)
    } finally {
      setBusy(false)
    }
  }

  return (
    <Card>
      <CardHeader><CardTitle className="text-base">{t('site.banner')}</CardTitle></CardHeader>
      <CardContent className="grid gap-3">
        {url ? (
          <img src={url} alt="" className="aspect-[3/1] w-full rounded-lg object-cover ring-1 ring-border" />
        ) : (
          <div className="grid aspect-[3/1] w-full place-items-center rounded-lg border border-dashed text-sm text-muted-foreground">{t('site.noBanner')}</div>
        )}
        <p className="text-xs text-muted-foreground">{t('site.bannerHint')}</p>
        <input ref={input} type="file" accept="image/png,image/jpeg,image/webp,image/gif" className="hidden" onChange={(e) => e.target.files?.[0] && send(e.target.files[0])} />
        <FormError error={error} />
        <div className="flex flex-wrap gap-2">
          <Button variant="outline" disabled={busy} onClick={() => input.current?.click()}>
            <ImageUp /> {url ? t('site.replaceBanner') : t('site.uploadBanner')}
          </Button>
          {url && (
            <Button variant="ghost" className="text-destructive" disabled={busy} onClick={async () => {
              try {
                await del('/admin/site/hero')
                await qc.invalidateQueries({ queryKey: ['site'] })
              } catch (e) {
                setError(e)
              }
            }}>
              <Trash2 /> {t('site.removeBanner')}
            </Button>
          )}
        </div>
      </CardContent>
    </Card>
  )
}
