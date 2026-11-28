import { useEffect, useState } from 'react'
import { useTranslation } from 'react-i18next'
import { Label } from '@/components/ui/label'
import { Segmented } from '@/components/ui/segmented'
import { post } from '@/lib/api'
import type { Schemas } from '@/lib/session'

/** Markdown text with a Write/Preview switch; the preview is rendered by the server exactly as it will be saved. */
export function MarkdownField({ id, label, value, onChange, onError }: { id: string; label: string; value: string; onChange: (v: string) => void; onError: (e: unknown) => void }) {
  const { t } = useTranslation()
  const [tab, setTab] = useState<'write' | 'preview'>('write')
  const [preview, setPreview] = useState('')
  useEffect(() => {
    if (tab !== 'preview') return
    post<Schemas['PreviewView']>('/admin/news/preview', { markdown: value })
      .then((r) => setPreview(r.html))
      .catch(onError)
  }, [tab, value, onError])
  return (
    <div className="grid gap-2">
      <div className="flex items-center justify-between gap-3">
        <Label htmlFor={id}>{label}</Label>
        <Segmented
          label={label}
          value={tab}
          onChange={setTab}
          options={[
            { value: 'write', label: t('news.write') },
            { value: 'preview', label: t('news.preview') },
          ]}
        />
      </div>
      {tab === 'write' ? (
        <textarea
          id={id}
          value={value}
          onChange={(e) => onChange(e.target.value)}
          rows={16}
          className="min-h-64 w-full rounded-md border border-input bg-transparent px-3 py-2 font-mono text-sm leading-relaxed outline-none focus-visible:ring-[3px] focus-visible:ring-ring/50"
          aria-describedby={`${id}-hint`}
        />
      ) : (
        <div className="article min-h-64 rounded-md border px-4 py-3" dangerouslySetInnerHTML={{ __html: preview }} />
      )}
      <p id={`${id}-hint`} className="text-xs text-muted-foreground">{t('news.markdownHint')}</p>
    </div>
  )
}
