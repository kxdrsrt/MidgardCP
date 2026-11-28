import { Lock, Send } from 'lucide-react'
import { useId, useState } from 'react'
import { useTranslation } from 'react-i18next'
import { FormError } from '@/components/form'
import { MessagePictures, PictureAttach, usePictureDrafts } from '@/components/picture-attach'
import { Badge } from '@/components/ui/badge'
import { Button } from '@/components/ui/button'
import type { Schemas } from '@/lib/session'
import { cn } from '@/lib/utils'

type Message = Schemas['TicketMessageView']

export const textareaClass =
  'min-h-28 w-full rounded-md border border-input bg-transparent px-3 py-2 text-sm leading-relaxed outline-none focus-visible:ring-[3px] focus-visible:ring-ring/50'

/** Ticket state as a badge: waiting on the team stands out, closed recedes. */
export function TicketState({ state }: { state: string }) {
  const { t } = useTranslation()
  return (
    <Badge variant={state === 'open' ? 'default' : state === 'answered' ? 'secondary' : 'outline'} className="shrink-0">
      {t(`tickets.state.${state}`)}
    </Badge>
  )
}

/** The conversation, oldest first. Text is shown as typed (no HTML); team notes are marked and set apart. */
export function Thread({ messages }: { messages: Message[] }) {
  const { t, i18n } = useTranslation()
  const time = new Intl.DateTimeFormat(i18n.language, { dateStyle: 'medium', timeStyle: 'short' })
  return (
    <ol className="grid gap-3">
      {messages.map((m) => (
        <li
          key={m.id}
          className={cn(
            'grid gap-1.5 rounded-xl px-4 py-3 ring-1',
            m.internal ? 'border border-dashed border-border bg-muted/40 ring-0' : m.staff ? 'bg-card ring-primary/40' : 'bg-card ring-border',
            m.staff ? 'sm:ml-10' : 'sm:mr-10',
          )}
        >
          <div className="flex flex-wrap items-center gap-2 text-xs text-muted-foreground">
            <span className="font-medium text-foreground">{m.author_name ?? t('tickets.deleted')}</span>
            {m.staff && !m.internal && <Badge variant="secondary">{t('tickets.team')}</Badge>}
            {m.internal && (
              <Badge variant="outline" className="gap-1"><Lock className="size-3" aria-hidden /> {t('tickets.note')}</Badge>
            )}
            <time dateTime={m.created_at} className="ml-auto tabular-nums">{time.format(new Date(m.created_at))}</time>
          </div>
          <p className="text-sm leading-relaxed break-words whitespace-pre-wrap">{m.body}</p>
          <MessagePictures pictures={m.attachments} />
        </li>
      ))}
    </ol>
  )
}

/** Answer box with pictures; `internal` adds the "team note" switch for staff. */
export function ReplyBox({ onSend, internalOption, disabled }: {
  onSend: (body: string, internal: boolean, attachments: string[]) => Promise<void>
  internalOption?: boolean
  disabled?: boolean
}) {
  const { t } = useTranslation()
  const id = useId()
  const [body, setBody] = useState('')
  const [internal, setInternal] = useState(false)
  const [busy, setBusy] = useState(false)
  const [error, setError] = useState<unknown>(null)
  const pictures = usePictureDrafts()
  async function send() {
    setBusy(true)
    setError(null)
    try {
      await onSend(body, internal, pictures.ids)
      setBody('')
      pictures.reset()
    } catch (e) {
      setError(e)
    } finally {
      setBusy(false)
    }
  }
  return (
    <div className="grid gap-2">
      <label htmlFor={id} className="text-sm font-medium">{internal ? t('tickets.noteLabel') : t('tickets.replyLabel')}</label>
      <textarea id={id} rows={5} maxLength={5000} value={body} disabled={disabled} onChange={(e) => setBody(e.target.value)}
        className={cn(textareaClass, internal && 'border-dashed bg-muted/40')} {...pictures.textareaProps} />
      <PictureAttach pictures={pictures} disabled={disabled} />
      <FormError error={error} />
      <div className="flex flex-wrap items-center gap-3">
        <Button disabled={disabled || busy || pictures.uploading || body.trim().length === 0} onClick={send}>
          {internal ? <Lock /> : <Send />} {internal ? t('tickets.addNote') : t('tickets.send')}
        </Button>
        {internalOption && (
          <label className="inline-flex items-center gap-2 text-sm">
            <input type="checkbox" checked={internal} onChange={(e) => setInternal(e.target.checked)} />
            {t('tickets.internal')}
          </label>
        )}
      </div>
    </div>
  )
}
