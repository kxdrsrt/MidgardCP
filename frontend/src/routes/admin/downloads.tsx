import { useQueryClient } from '@tanstack/react-query'
import { createFileRoute } from '@tanstack/react-router'
import { Plus, Save, Trash2 } from 'lucide-react'
import { useState } from 'react'
import { useTranslation } from 'react-i18next'
import { FormError, Notice } from '@/components/form'
import { Loading } from '@/components/loading'
import { Button } from '@/components/ui/button'
import { Card, CardContent, CardHeader, CardTitle } from '@/components/ui/card'
import { Input } from '@/components/ui/input'
import { Label } from '@/components/ui/label'
import { api, post } from '@/lib/api'
import { useBytes, useDownloads } from '@/lib/content'
import type { Schemas } from '@/lib/session'

export const Route = createFileRoute('/admin/downloads')({ component: AdminDownloads })

type Body = Schemas['DownloadBody']
const EMPTY: Body = { title: '', url: '', version: '', size_bytes: null, sha256: null, note: '', sort: 0 }
const MIB = 1024 * 1024

function AdminDownloads() {
  const { t } = useTranslation()
  const q = useDownloads()
  return (
    <div className="grid gap-4">
      <h1 className="text-2xl font-semibold">{t('downloads.title')}</h1>
      {q.isPending && <Loading rows={3} />}
      <FormError error={q.error} />
      {q.data?.map((d) => (
        <DownloadForm key={d.id + d.updated_at} id={d.id} initial={{ title: d.title, url: d.url, version: d.version, size_bytes: d.size_bytes ?? null, sha256: d.sha256 ?? null, note: d.note, sort: d.sort }} />
      ))}
      {q.data && <DownloadForm id={null} initial={EMPTY} />}
    </div>
  )
}

function DownloadForm({ id, initial }: { id: number | null; initial: Body }) {
  const { t } = useTranslation()
  const qc = useQueryClient()
  const bytes = useBytes()
  const [b, setB] = useState<Body>(initial)
  const [mib, setMib] = useState(initial.size_bytes != null ? String(Math.round((initial.size_bytes / MIB) * 10) / 10) : '')
  const [error, setError] = useState<unknown>(null)
  const [msg, setMsg] = useState('')
  const [confirm, setConfirm] = useState(false)
  const set = (p: Partial<Body>) => setB((old) => ({ ...old, ...p }))
  const f = (name: string) => `dl-${id ?? 'new'}-${name}`

  async function run(fn: () => Promise<unknown>, done: string) {
    setError(null)
    setMsg('')
    try {
      await fn()
      setMsg(done)
      if (id === null) {
        setB(EMPTY)
        setMib('')
      }
      await qc.invalidateQueries({ queryKey: ['downloads'] })
    } catch (e) {
      setError(e)
    }
  }

  const body = { ...b, size_bytes: mib.trim() === '' ? null : Math.round(Number(mib.replace(',', '.')) * MIB), sha256: b.sha256?.trim() || null }
  return (
    <Card className={id === null ? 'border-dashed' : undefined}>
      <CardHeader><CardTitle className="text-base">{id === null ? t('downloads.new') : b.title}</CardTitle></CardHeader>
      <CardContent>
        <form
          className="grid gap-4"
          onSubmit={(e) => {
            e.preventDefault()
            run(() => (id === null ? post('/admin/downloads', body) : api(`/admin/downloads/${id}`, { method: 'PUT', body })), t('admin.saved'))
          }}
        >
          <div className="grid gap-3 sm:grid-cols-[2fr_1fr]">
            <div className="grid gap-1.5">
              <Label htmlFor={f('title')}>{t('news.fTitle')}</Label>
              <Input id={f('title')} value={b.title} onChange={(e) => set({ title: e.target.value })} placeholder={t('downloads.titlePlaceholder')} />
            </div>
            <div className="grid gap-1.5">
              <Label htmlFor={f('version')}>{t('downloads.version')}</Label>
              <Input id={f('version')} value={b.version ?? ''} onChange={(e) => set({ version: e.target.value })} placeholder="2026-11" />
            </div>
          </div>
          <div className="grid gap-1.5">
            <Label htmlFor={f('url')}>{t('downloads.url')}</Label>
            <Input id={f('url')} type="url" inputMode="url" className="font-mono" value={b.url} onChange={(e) => set({ url: e.target.value })} placeholder="https://cdn.example.com/client.zip" />
          </div>
          <div className="grid gap-3 sm:grid-cols-[8rem_1fr_5rem]">
            <div className="grid gap-1.5">
              <Label htmlFor={f('size')}>{t('downloads.sizeMib')}</Label>
              <Input id={f('size')} inputMode="decimal" value={mib} onChange={(e) => setMib(e.target.value)} aria-describedby={f('size-hint')} />
              <p id={f('size-hint')} className="text-xs text-muted-foreground tabular-nums">{body.size_bytes != null && Number.isFinite(body.size_bytes) ? bytes(body.size_bytes) : ' '}</p>
            </div>
            <div className="grid gap-1.5">
              <Label htmlFor={f('sha')}>SHA-256</Label>
              <Input id={f('sha')} className="font-mono" value={b.sha256 ?? ''} onChange={(e) => set({ sha256: e.target.value })} spellCheck={false} />
            </div>
            <div className="grid gap-1.5">
              <Label htmlFor={f('sort')}>{t('pages.sort')}</Label>
              <Input id={f('sort')} type="number" inputMode="numeric" value={b.sort ?? 0} onChange={(e) => set({ sort: Number(e.target.value) })} />
            </div>
          </div>
          <div className="grid gap-1.5">
            <Label htmlFor={f('note')}>{t('downloads.note')}</Label>
            <Input id={f('note')} value={b.note ?? ''} onChange={(e) => set({ note: e.target.value })} maxLength={1000} />
          </div>
          {msg && <Notice>{msg}</Notice>}
          <FormError error={error} />
          <div className="flex flex-wrap items-center gap-2">
            <Button type="submit" disabled={!b.title.trim() || !b.url.trim()}>
              {id === null ? <Plus /> : <Save />} {id === null ? t('downloads.add') : t('common.save')}
            </Button>
            {id !== null && !confirm && (
              <Button type="button" variant="ghost" className="text-destructive sm:ml-auto" onClick={() => setConfirm(true)}>
                <Trash2 /> {t('downloads.delete')}
              </Button>
            )}
            {id !== null && confirm && (
              <div className="flex flex-wrap items-center gap-2 sm:ml-auto" role="group" aria-label={t('downloads.delete')}>
                <Button type="button" variant="outline" onClick={() => setConfirm(false)}>{t('common.cancel')}</Button>
                <Button type="button" variant="destructive" onClick={() => run(() => api(`/admin/downloads/${id}`, { method: 'DELETE' }), t('admin.saved'))}>
                  <Trash2 /> {t('news.deleteNow')}
                </Button>
              </div>
            )}
          </div>
        </form>
      </CardContent>
    </Card>
  )
}
