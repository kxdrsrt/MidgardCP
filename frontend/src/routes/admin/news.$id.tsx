import { useQueryClient } from '@tanstack/react-query'
import { Link, createFileRoute, useNavigate } from '@tanstack/react-router'
import { ChevronLeft, Save, Send, Trash2 } from 'lucide-react'
import { useState } from 'react'
import { useTranslation } from 'react-i18next'
import { FormError } from '@/components/form'
import { MarkdownField } from '@/components/markdown-field'
import { Loading } from '@/components/loading'
import { Button } from '@/components/ui/button'
import { Card, CardContent } from '@/components/ui/card'
import { Input } from '@/components/ui/input'
import { Label } from '@/components/ui/label'
import { api, del, post } from '@/lib/api'
import { useRealm } from '@/lib/realm'
import type { Schemas } from '@/lib/session'
import { useAdminNews } from './news.index'

export const Route = createFileRoute('/admin/news/$id')({ component: Editor })

type Body = Schemas['NewsBody']
const EMPTY: Body = { title: '', markdown: '', realm: null, pinned: false, published: false }

function Editor() {
  const { t } = useTranslation()
  const { id } = Route.useParams()
  const isNew = id === 'new'
  const list = useAdminNews()
  const existing = list.data?.find((n) => String(n.id) === id)
  if (!isNew && list.isPending) return <Loading rows={6} />
  if (!isNew && !existing) return <p className="text-muted-foreground">{t('errors.not_found')}</p>
  return (
    <Form
      key={id}
      id={isNew ? null : Number(id)}
      initial={existing ? { title: existing.title, markdown: existing.markdown, realm: existing.realm ?? null, pinned: existing.pinned, published: !!existing.published_at } : EMPTY}
    />
  )
}

function Form({ id, initial }: { id: number | null; initial: Body }) {
  const { t } = useTranslation()
  const qc = useQueryClient()
  const navigate = useNavigate()
  const realms = useRealm().realms
  const [b, setB] = useState<Body>(initial)
  const [error, setError] = useState<unknown>(null)
  const [busy, setBusy] = useState(false)
  const [confirmDelete, setConfirmDelete] = useState(false)
  const set = (p: Partial<Body>) => setB((old) => ({ ...old, ...p }))

  async function done(fn: () => Promise<unknown>) {
    setBusy(true)
    setError(null)
    try {
      await fn()
      await qc.invalidateQueries({ queryKey: ['admin-news'] })
      await qc.invalidateQueries({ queryKey: ['news'] })
      await navigate({ to: '/admin/news' })
    } catch (e) {
      setError(e)
    } finally {
      setBusy(false)
    }
  }

  const save = () => done(() => (id === null ? post('/admin/news', b) : api(`/admin/news/${id}`, { method: 'PUT', body: b })))

  return (
    <div className="grid gap-4">
      <Link to="/admin/news" className="inline-flex w-fit items-center gap-1 text-sm text-muted-foreground hover:text-foreground">
        <ChevronLeft className="size-4" aria-hidden /> {t('news.title')}
      </Link>
      <h1 className="text-2xl font-semibold">{id === null ? t('news.new') : t('news.edit')}</h1>
      <Card>
        <CardContent className="grid gap-5">
          <div className="grid gap-1.5">
            <Label htmlFor="news-title">{t('news.fTitle')}</Label>
            <Input id="news-title" value={b.title} maxLength={200} onChange={(e) => set({ title: e.target.value })} required />
          </div>
          <div className="grid gap-3 sm:grid-cols-[1fr_auto_auto] sm:items-end">
            <div className="grid gap-1.5">
              <Label htmlFor="news-realm">{t('news.fRealm')}</Label>
              <select
                id="news-realm"
                className="h-9 rounded-md border border-input bg-transparent px-2.5 text-sm outline-none focus-visible:ring-[3px] focus-visible:ring-ring/50"
                value={b.realm ?? ''}
                onChange={(e) => set({ realm: e.target.value || null })}
              >
                <option value="">{t('news.allRealms')}</option>
                {realms.map((r) => (
                  <option key={r.id} value={r.id}>{r.name}</option>
                ))}
              </select>
            </div>
            <label className="flex h-9 items-center gap-2 text-sm">
              <input type="checkbox" className="size-4 accent-[var(--accent-primary)]" checked={b.pinned} onChange={(e) => set({ pinned: e.target.checked })} />
              {t('news.pinned')}
            </label>
            <label className="flex h-9 items-center gap-2 text-sm">
              <input type="checkbox" className="size-4 accent-[var(--accent-primary)]" checked={b.published} onChange={(e) => set({ published: e.target.checked })} />
              {t('news.published')}
            </label>
          </div>
          <MarkdownField id="news-body" label={t('news.fBody')} value={b.markdown} onChange={(markdown) => set({ markdown })} onError={setError} />
          <FormError error={error} />
          <div className="flex flex-wrap items-center gap-2">
            <Button onClick={save} disabled={busy || !b.title.trim()}>
              {b.published ? <Send /> : <Save />}
              {b.published ? t('news.savePublish') : t('news.saveDraft')}
            </Button>
            {id !== null && !confirmDelete && (
              <Button variant="ghost" className="text-destructive sm:ml-auto" onClick={() => setConfirmDelete(true)}>
                <Trash2 /> {t('news.delete')}
              </Button>
            )}
            {id !== null && confirmDelete && (
              <div className="flex flex-wrap items-center gap-2 sm:ml-auto" role="group" aria-label={t('news.delete')}>
                <span className="text-sm text-muted-foreground">{t('news.deleteConfirm')}</span>
                <Button variant="outline" onClick={() => setConfirmDelete(false)}>{t('common.cancel')}</Button>
                <Button variant="destructive" disabled={busy} onClick={() => done(() => del(`/admin/news/${id}`))}>
                  <Trash2 /> {t('news.deleteNow')}
                </Button>
              </div>
            )}
          </div>
        </CardContent>
      </Card>
    </div>
  )
}
