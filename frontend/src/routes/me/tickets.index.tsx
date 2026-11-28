import { useQuery, useQueryClient } from '@tanstack/react-query'
import { Link, createFileRoute, useNavigate } from '@tanstack/react-router'
import { LifeBuoy, Plus, Send } from 'lucide-react'
import { useId, useState } from 'react'
import { useTranslation } from 'react-i18next'
import { selectClass } from '@/components/database/toolbar'
import { FormError, Page } from '@/components/form'
import { PictureAttach, usePictureDrafts } from '@/components/picture-attach'
import { Loading } from '@/components/loading'
import { TicketState, textareaClass } from '@/components/ticket-thread'
import { Button } from '@/components/ui/button'
import { Card, CardContent, CardHeader, CardTitle } from '@/components/ui/card'
import { Input } from '@/components/ui/input'
import { Label } from '@/components/ui/label'
import { api, post } from '@/lib/api'
import { useRealm } from '@/lib/realm'
import { type Schemas, useSession } from '@/lib/session'

export const Route = createFileRoute('/me/tickets/')({ component: Tickets })

const CATEGORIES = ['account', 'bug', 'report', 'item', 'other'] as const

function Tickets() {
  const { t, i18n } = useTranslation()
  const q = useQuery({ queryKey: ['tickets'], queryFn: () => api<Schemas['TicketView'][]>('/me/tickets') })
  const [writing, setWriting] = useState(false)
  const date = new Intl.DateTimeFormat(i18n.language, { dateStyle: 'medium' })
  const list = q.data ?? []
  const open = list.filter((x) => x.state !== 'closed').length
  return (
    <Page title={t('tickets.title')}>
      <p className="-mt-3 max-w-2xl text-sm text-muted-foreground">{t('tickets.lead')}</p>
      {!writing && (
        <Button className="justify-self-start" disabled={open >= 3} onClick={() => setWriting(true)}>
          <Plus /> {t('tickets.new')}
        </Button>
      )}
      {open >= 3 && <p className="-mt-3 text-sm text-muted-foreground">{t('tickets.limit')}</p>}
      {writing && <NewTicket onCancel={() => setWriting(false)} />}
      {q.isPending && <Loading rows={3} />}
      {q.isError && <FormError error={q.error} />}
      {q.isSuccess && list.length === 0 && !writing && (
        <Card>
          <CardContent className="flex items-center gap-3 py-6 text-sm text-muted-foreground">
            <LifeBuoy className="size-5 shrink-0" aria-hidden /> {t('tickets.empty')}
          </CardContent>
        </Card>
      )}
      {list.length > 0 && (
        <ul className="grid gap-2">
          {list.map((x) => (
            <li key={x.id}>
              <Link to="/me/tickets/$id" params={{ id: String(x.id) }}
                className="flex min-h-14 items-center gap-3 rounded-lg bg-card px-4 py-2 ring-1 ring-border transition-colors hover:bg-accent/40">
                <div className="grid min-w-0 flex-1">
                  <span className="truncate font-medium">{x.subject}</span>
                  <span className="truncate text-xs text-muted-foreground">
                    #{x.id} · {t(`tickets.category.${x.category}`)} · {date.format(new Date(x.updated_at))}
                  </span>
                </div>
                <TicketState state={x.state} />
              </Link>
            </li>
          ))}
        </ul>
      )}
    </Page>
  )
}

function NewTicket({ onCancel }: { onCancel: () => void }) {
  const { t } = useTranslation()
  const id = useId()
  const qc = useQueryClient()
  const navigate = useNavigate()
  const realms = useRealm().realms
  const verified = useSession().data?.account?.email_verified ?? false
  const [category, setCategory] = useState<string>('account')
  const [subject, setSubject] = useState('')
  const [realm, setRealm] = useState('')
  const [body, setBody] = useState('')
  const pictures = usePictureDrafts()
  const [busy, setBusy] = useState(false)
  const [error, setError] = useState<unknown>(null)

  async function send() {
    setBusy(true)
    setError(null)
    try {
      const r = await post<Schemas['TicketCreated']>('/me/tickets', { category, subject, realm: realm || null, body, attachments: pictures.ids })
      await qc.invalidateQueries({ queryKey: ['tickets'] })
      await navigate({ to: '/me/tickets/$id', params: { id: String(r.id) } })
    } catch (e) {
      setError(e)
      setBusy(false)
    }
  }

  return (
    <Card>
      <CardHeader><CardTitle className="text-base">{t('tickets.new')}</CardTitle></CardHeader>
      <CardContent className="grid gap-4">
        <div className="flex flex-wrap gap-4">
          <div className="grid gap-1.5">
            <Label htmlFor={`${id}-cat`}>{t('tickets.categoryLabel')}</Label>
            <select id={`${id}-cat`} className={selectClass} value={category} onChange={(e) => setCategory(e.target.value)}>
              {CATEGORIES.map((c) => <option key={c} value={c}>{t(`tickets.category.${c}`)}</option>)}
            </select>
          </div>
          {realms.length > 1 && (
            <div className="grid gap-1.5">
              <Label htmlFor={`${id}-realm`}>{t('tickets.realm')}</Label>
              <select id={`${id}-realm`} className={selectClass} value={realm} onChange={(e) => setRealm(e.target.value)}>
                <option value="">{t('tickets.anyRealm')}</option>
                {realms.map((r) => <option key={r.id} value={r.id}>{r.name}</option>)}
              </select>
            </div>
          )}
        </div>
        <div className="grid gap-1.5">
          <Label htmlFor={`${id}-subject`}>{t('tickets.subject')}</Label>
          <Input id={`${id}-subject`} maxLength={120} value={subject} onChange={(e) => setSubject(e.target.value)} />
        </div>
        <div className="grid gap-1.5">
          <Label htmlFor={`${id}-body`}>{t('tickets.message')}</Label>
          <textarea id={`${id}-body`} rows={7} maxLength={5000} className={textareaClass} value={body} onChange={(e) => setBody(e.target.value)}
            aria-describedby={`${id}-hint`} {...pictures.textareaProps} />
          <p id={`${id}-hint`} className="text-xs text-muted-foreground">{t('tickets.hint')}</p>
        </div>
        <PictureAttach pictures={pictures} disabled={!verified} />
        {!verified && <p className="text-sm text-muted-foreground">{t('attendance.verifyFirst')}</p>}
        <FormError error={error} />
        <div className="flex gap-2">
          <Button disabled={busy || !verified || pictures.uploading || subject.trim().length < 3 || body.trim().length === 0} onClick={send}>
            <Send /> {t('tickets.submit')}
          </Button>
          <Button variant="ghost" onClick={onCancel}>{t('common.cancel')}</Button>
        </div>
      </CardContent>
    </Card>
  )
}
