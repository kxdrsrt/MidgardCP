import { ImagePlus, X } from 'lucide-react'
import { useEffect, useId, useRef, useState } from 'react'
import { useTranslation } from 'react-i18next'
import { Button } from '@/components/ui/button'
import { ApiError, del, uploadWithProgress } from '@/lib/api'
import { errorText } from '@/i18n'
import type { Schemas } from '@/lib/session'

/** Pictures one message may carry (the server checks the same). */
export const MAX_PICTURES = 4
const TYPES = ['image/png', 'image/jpeg', 'image/webp', 'image/gif']
/** The server takes up to 5 MiB per picture. */
const MAX_BYTES = 5 * 1024 * 1024

interface Draft {
  key: string
  /** Local preview while it uploads. */
  url: string
  progress: number
  id?: string
  error?: unknown
}

/** Pictures for a message: uploaded at once (as drafts), sent by id with the message. */
export function usePictureDrafts() {
  const [drafts, setDrafts] = useState<Draft[]>([])
  const latest = useRef(drafts)
  latest.current = drafts
  useEffect(() => () => latest.current.forEach((d) => URL.revokeObjectURL(d.url)), [])

  const patch = (key: string, p: Partial<Draft>) => setDrafts((all) => all.map((d) => (d.key === key ? { ...d, ...p } : d)))

  function add(files: Iterable<File>) {
    const room = MAX_PICTURES - latest.current.length
    const picked = [...files].filter((f) => TYPES.includes(f.type)).slice(0, Math.max(0, room))
    for (const file of picked) {
      const key = crypto.randomUUID()
      setDrafts((all) => [...all, { key, url: URL.createObjectURL(file), progress: 0 }])
      if (file.size > MAX_BYTES) {
        patch(key, { error: new ApiError(413, 'screenshot_too_big') })
        continue
      }
      uploadWithProgress<Schemas['AttachmentUploaded']>('/me/attachments', file, file.type, (p) => patch(key, { progress: p }))
        .then((r) => patch(key, { id: r.id, progress: 1 }))
        .catch((e: unknown) => patch(key, { error: e instanceof ApiError && e.code === 'upload_too_large' ? new ApiError(413, 'screenshot_too_big') : e }))
    }
    return picked.length
  }

  function remove(key: string) {
    const d = latest.current.find((x) => x.key === key)
    if (!d) return
    URL.revokeObjectURL(d.url)
    setDrafts((all) => all.filter((x) => x.key !== key))
    // The server would drop it after a day anyway; tidy up now.
    if (d.id) void del(`/me/attachments/${d.id}`).catch(() => {})
  }

  function reset() {
    latest.current.forEach((d) => URL.revokeObjectURL(d.url))
    setDrafts([])
  }

  return {
    drafts,
    add,
    remove,
    reset,
    ids: drafts.flatMap((d) => (d.id ? [d.id] : [])),
    uploading: drafts.some((d) => !d.id && !d.error),
    full: drafts.length >= MAX_PICTURES,
    /** For a textarea: paste a screenshot, or drop picture files on it. */
    textareaProps: {
      onPaste: (e: React.ClipboardEvent) => {
        const files = [...e.clipboardData.files].filter((f) => TYPES.includes(f.type))
        if (files.length > 0) {
          e.preventDefault()
          add(files)
        }
      },
      onDragOver: (e: React.DragEvent) => {
        if ([...e.dataTransfer.items].some((i) => i.kind === 'file')) e.preventDefault()
      },
      onDrop: (e: React.DragEvent) => {
        const files = [...e.dataTransfer.files].filter((f) => TYPES.includes(f.type))
        if (files.length > 0) {
          e.preventDefault()
          add(files)
        }
      },
    },
  }
}

/** "Attach picture" and the pictures waiting to be sent. */
export function PictureAttach({ pictures, disabled }: { pictures: ReturnType<typeof usePictureDrafts>; disabled?: boolean }) {
  const { t } = useTranslation()
  const id = useId()
  const input = useRef<HTMLInputElement>(null)
  return (
    <div className="grid gap-2">
      {pictures.drafts.length > 0 && (
        <ul className="flex flex-wrap gap-2" aria-label={t('tickets.pictures')}>
          {pictures.drafts.map((d, i) => (
            <li key={d.key} className="relative">
              <img src={d.url} alt={t('tickets.pictureN', { n: i + 1 })}
                className={`size-20 rounded-md object-cover ring-1 ring-border ${d.error ? 'opacity-40' : ''}`} />
              {!d.id && !d.error && (
                <span className="absolute inset-x-1 bottom-1 h-1 overflow-hidden rounded-full bg-black/40" role="progressbar"
                  aria-valuemin={0} aria-valuemax={100} aria-valuenow={Math.round(d.progress * 100)} aria-label={t('tickets.uploading')}>
                  <span className="block h-full bg-primary transition-[width]" style={{ width: `${Math.round(d.progress * 100)}%` }} />
                </span>
              )}
              {d.error != null && (
                <span className="absolute inset-0 grid place-items-center p-1 text-center text-[10px] leading-tight text-destructive" role="alert">
                  {d.error instanceof ApiError ? errorText(t, d.error) : t('common.error')}
                </span>
              )}
              <button type="button" onClick={() => pictures.remove(d.key)} aria-label={t('tickets.removePicture', { n: i + 1 })}
                className="absolute -top-2 -right-2 grid size-6 place-items-center rounded-full bg-foreground text-background shadow ring-2 ring-background transition-transform active:scale-90">
                <X className="size-3.5" aria-hidden />
              </button>
            </li>
          ))}
        </ul>
      )}
      <div className="flex flex-wrap items-center gap-3">
        <input ref={input} id={id} type="file" accept={TYPES.join(',')} multiple hidden
          onChange={(e) => { if (e.target.files) pictures.add(e.target.files); e.target.value = '' }} />
        <Button type="button" variant="outline" size="sm" disabled={disabled || pictures.full} onClick={() => input.current?.click()}>
          <ImagePlus /> {t('tickets.attach')}
        </Button>
        <span className="text-xs text-muted-foreground">{t('tickets.attachHint', { max: MAX_PICTURES })}</span>
      </div>
    </div>
  )
}

/** Pictures in a message: thumbnails that open full size. */
export function MessagePictures({ pictures }: { pictures: Schemas['AttachmentView'][] }) {
  const { t } = useTranslation()
  if (pictures.length === 0) return null
  return (
    <ul className="mt-1 flex flex-wrap gap-2">
      {pictures.map((p, i) => (
        <li key={p.id}>
          <a href={`/api/v1/attachments/${p.id}`} target="_blank" rel="noopener" className="block rounded-md ring-1 ring-border transition-opacity hover:opacity-90">
            <img src={`/api/v1/attachments/${p.id}`} alt={t('tickets.pictureN', { n: i + 1 })} width={p.width} height={p.height} loading="lazy"
              className="h-32 w-auto max-w-56 rounded-md object-cover" />
          </a>
        </li>
      ))}
    </ul>
  )
}
