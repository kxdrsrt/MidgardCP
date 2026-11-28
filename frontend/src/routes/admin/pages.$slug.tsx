import { useQueryClient } from '@tanstack/react-query'
import { Link, createFileRoute, useNavigate } from '@tanstack/react-router'
import { ChevronLeft, Save, Trash2 } from 'lucide-react'
import { useState } from 'react'
import { useTranslation } from 'react-i18next'
import { FormError } from '@/components/form'
import { Loading } from '@/components/loading'
import { MarkdownField } from '@/components/markdown-field'
import { Button } from '@/components/ui/button'
import { Card, CardContent } from '@/components/ui/card'
import { Input } from '@/components/ui/input'
import { Label } from '@/components/ui/label'
import { api } from '@/lib/api'
import type { Schemas } from '@/lib/session'
import { useAdminPages } from './pages.index'

export const Route = createFileRoute('/admin/pages/$slug')({ component: Editor })

type Body = Schemas['PageBody']

function Editor() {
  const { t } = useTranslation()
  const { slug } = Route.useParams()
  const list = useAdminPages()
  const isNew = slug === 'new'
  const existing = list.data?.find((p) => p.slug === slug)
  if (!isNew && list.isPending) return <Loading rows={6} />
  if (!isNew && !existing) return <p className="text-muted-foreground">{t('errors.not_found')}</p>
  return (
    <Form
      key={slug}
      slug={isNew ? null : slug}
      initial={existing ? { title: existing.title, markdown: existing.markdown, published: existing.published, in_nav: existing.in_nav, sort: existing.sort } : { title: '', markdown: '', published: false, in_nav: true, sort: 0 }}
    />
  )
}

function Form({ slug, initial }: { slug: string | null; initial: Body }) {
  const { t } = useTranslation()
  const qc = useQueryClient()
  const navigate = useNavigate()
  const [b, setB] = useState<Body>(initial)
  const [newSlug, setNewSlug] = useState('')
  const [error, setError] = useState<unknown>(null)
  const [busy, setBusy] = useState(false)
  const [confirm, setConfirm] = useState(false)
  const set = (p: Partial<Body>) => setB((old) => ({ ...old, ...p }))
  const target = slug ?? newSlug
  const slugOk = /^[a-z0-9][a-z0-9-]{0,63}$/.test(target)

  async function done(fn: () => Promise<unknown>) {
    setBusy(true)
    setError(null)
    try {
      await fn()
      await qc.invalidateQueries({ queryKey: ['admin-pages'] })
      await qc.invalidateQueries({ queryKey: ['pages'] })
      await navigate({ to: '/admin/pages' })
    } catch (e) {
      setError(e)
    } finally {
      setBusy(false)
    }
  }

  return (
    <div className="grid gap-4">
      <Link to="/admin/pages" className="inline-flex w-fit items-center gap-1 text-sm text-muted-foreground hover:text-foreground">
        <ChevronLeft className="size-4" aria-hidden /> {t('pages.title')}
      </Link>
      <h1 className="text-2xl font-semibold">{slug === null ? t('pages.new') : b.title || slug}</h1>
      <Card>
        <CardContent className="grid gap-5">
          <div className="grid gap-3 sm:grid-cols-[2fr_1fr]">
            <div className="grid gap-1.5">
              <Label htmlFor="page-title">{t('news.fTitle')}</Label>
              <Input id="page-title" value={b.title} maxLength={200} onChange={(e) => set({ title: e.target.value })} />
            </div>
            <div className="grid gap-1.5">
              <Label htmlFor="page-slug">{t('pages.slug')}</Label>
              <Input
                id="page-slug"
                className="font-mono"
                value={target}
                disabled={slug !== null}
                onChange={(e) => setNewSlug(e.target.value.toLowerCase().replace(/[^a-z0-9-]/g, '-'))}
                placeholder="rules"
                aria-invalid={target !== '' && !slugOk}
                aria-describedby="page-slug-hint"
              />
              <p id="page-slug-hint" className="text-xs text-muted-foreground">/p/{target || '…'}</p>
            </div>
          </div>
          <div className="flex flex-wrap items-center gap-x-6 gap-y-3">
            <label className="flex items-center gap-2 text-sm">
              <input type="checkbox" className="size-4 accent-[var(--accent-primary)]" checked={b.published} onChange={(e) => set({ published: e.target.checked })} />
              {t('news.published')}
            </label>
            <label className="flex items-center gap-2 text-sm">
              <input type="checkbox" className="size-4 accent-[var(--accent-primary)]" checked={b.in_nav} onChange={(e) => set({ in_nav: e.target.checked })} />
              {t('pages.inNav')}
            </label>
            <label className="flex items-center gap-2 text-sm">
              {t('pages.sort')}
              <Input type="number" inputMode="numeric" className="w-20" value={b.sort} onChange={(e) => set({ sort: Number(e.target.value) })} />
            </label>
          </div>
          <MarkdownField id="page-body" label={t('news.fBody')} value={b.markdown} onChange={(markdown) => set({ markdown })} onError={setError} />
          <FormError error={error} />
          <div className="flex flex-wrap items-center gap-2">
            <Button disabled={busy || !b.title.trim() || !slugOk} onClick={() => done(() => api(`/admin/pages/${target}`, { method: 'PUT', body: b }))}>
              <Save /> {t('common.save')}
            </Button>
            {slug !== null && !confirm && (
              <Button variant="ghost" className="text-destructive sm:ml-auto" onClick={() => setConfirm(true)}>
                <Trash2 /> {t('pages.delete')}
              </Button>
            )}
            {slug !== null && confirm && (
              <div className="flex flex-wrap items-center gap-2 sm:ml-auto" role="group" aria-label={t('pages.delete')}>
                <span className="text-sm text-muted-foreground">{t('news.deleteConfirm')}</span>
                <Button variant="outline" onClick={() => setConfirm(false)}>{t('common.cancel')}</Button>
                <Button variant="destructive" disabled={busy} onClick={() => done(() => api(`/admin/pages/${slug}`, { method: 'DELETE' }))}>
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
