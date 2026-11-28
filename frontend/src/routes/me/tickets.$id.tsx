import { useQuery, useQueryClient } from '@tanstack/react-query'
import { Link, createFileRoute } from '@tanstack/react-router'
import { ChevronLeft, CircleCheck } from 'lucide-react'
import { useState } from 'react'
import { useTranslation } from 'react-i18next'
import { FormError } from '@/components/form'
import { Loading } from '@/components/loading'
import { ReplyBox, Thread, TicketState } from '@/components/ticket-thread'
import { Button } from '@/components/ui/button'
import { api, post } from '@/lib/api'
import type { Schemas } from '@/lib/session'

export const Route = createFileRoute('/me/tickets/$id')({ component: Ticket })

function Ticket() {
  const { t } = useTranslation()
  const { id } = Route.useParams()
  const qc = useQueryClient()
  const q = useQuery({
    queryKey: ['ticket', id],
    queryFn: () => api<Schemas['TicketDetail']>(`/me/tickets/${id}`),
    // A reply from the team shows up without a reload.
    refetchInterval: 60_000,
  })
  const [error, setError] = useState<unknown>(null)
  const refresh = () => Promise.all([qc.invalidateQueries({ queryKey: ['ticket', id] }), qc.invalidateQueries({ queryKey: ['tickets'] })])

  if (q.isError) return <FormError error={q.error} />
  if (!q.data) return <Loading rows={4} />
  const { ticket, messages } = q.data
  const closed = ticket.state === 'closed'

  async function close() {
    setError(null)
    try {
      await post(`/me/tickets/${id}/close`)
      await refresh()
    } catch (e) {
      setError(e)
    }
  }

  return (
    <section className="mx-auto grid w-full max-w-3xl gap-6">
      <Link to="/me/tickets" className="inline-flex items-center gap-1 text-sm text-muted-foreground hover:text-foreground">
        <ChevronLeft className="size-4" aria-hidden /> {t('tickets.title')}
      </Link>
      <div className="flex flex-wrap items-start gap-3">
        <div className="grid min-w-0 flex-1 gap-1">
          <h1 className="text-2xl font-semibold tracking-tight break-words">{ticket.subject}</h1>
          <p className="text-sm text-muted-foreground">#{ticket.id} · {t(`tickets.category.${ticket.category}`)}</p>
        </div>
        <TicketState state={ticket.state} />
      </div>
      <Thread messages={messages} />
      <FormError error={error} />
      {closed ? (
        <p className="text-sm text-muted-foreground">{t('tickets.closedHint')}</p>
      ) : (
        <>
          <ReplyBox onSend={async (body, _internal, attachments) => { await post(`/me/tickets/${id}/messages`, { body, attachments }); await refresh() }} />
          <Button variant="outline" className="justify-self-start" onClick={close}>
            <CircleCheck /> {t('tickets.solved')}
          </Button>
        </>
      )}
    </section>
  )
}
