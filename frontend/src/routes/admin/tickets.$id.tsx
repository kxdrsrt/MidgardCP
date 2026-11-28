import { useQuery, useQueryClient } from '@tanstack/react-query'
import { Link, createFileRoute } from '@tanstack/react-router'
import { ChevronLeft, CircleCheck, RotateCcw, UserRound } from 'lucide-react'
import { useState } from 'react'
import { useTranslation } from 'react-i18next'
import { FormError } from '@/components/form'
import { Loading } from '@/components/loading'
import { ReplyBox, Thread, TicketState } from '@/components/ticket-thread'
import { Button } from '@/components/ui/button'
import { api, post } from '@/lib/api'
import { type Schemas, useSession } from '@/lib/session'

export const Route = createFileRoute('/admin/tickets/$id')({ component: StaffTicket })

function StaffTicket() {
  const { t } = useTranslation()
  const { id } = Route.useParams()
  const qc = useQueryClient()
  const own = useSession().data?.account?.id
  const q = useQuery({ queryKey: ['admin-ticket', id], queryFn: () => api<Schemas['AdminTicketDetail']>(`/admin/tickets/${id}`) })
  const [error, setError] = useState<unknown>(null)
  const refresh = () => Promise.all([qc.invalidateQueries({ queryKey: ['admin-ticket', id] }), qc.invalidateQueries({ queryKey: ['admin-tickets'] })])

  if (q.isError) return <FormError error={q.error} />
  if (!q.data) return <Loading rows={4} />
  const { ticket, messages, account_id } = q.data
  const closed = ticket.state === 'closed'

  async function setState(state: 'open' | 'closed') {
    setError(null)
    try {
      await post(`/admin/tickets/${id}/state`, { state })
      await refresh()
    } catch (e) {
      setError(e)
    }
  }

  return (
    <section className="grid max-w-3xl gap-6">
      <Link to="/admin/tickets" className="inline-flex items-center gap-1 text-sm text-muted-foreground hover:text-foreground">
        <ChevronLeft className="size-4" aria-hidden /> {t('tickets.title')}
      </Link>
      <div className="flex flex-wrap items-start gap-3">
        <div className="grid min-w-0 flex-1 gap-1">
          <h1 className="text-2xl font-semibold tracking-tight break-words">{ticket.subject}</h1>
          <p className="text-sm text-muted-foreground">
            #{ticket.id} · {t(`tickets.category.${ticket.category}`)}{ticket.realm_id ? ` · ${ticket.realm_id}` : ''}
          </p>
        </div>
        <TicketState state={ticket.state} />
      </div>
      <Link to="/admin/accounts/$id" params={{ id: account_id }} className="inline-flex items-center gap-2 text-sm hover:underline">
        <UserRound className="size-4" aria-hidden /> {ticket.display_name}
      </Link>
      <Thread messages={messages} />
      <FormError error={error} />
      {account_id === own ? (
        <p className="text-sm text-muted-foreground">{t('tickets.ownTicket')}</p>
      ) : (
        <ReplyBox internalOption disabled={closed}
          onSend={async (body, internal, attachments) => { await post(`/admin/tickets/${id}/messages`, { body, internal, attachments }); await refresh() }} />
      )}
      {closed ? (
        <Button variant="outline" className="justify-self-start" onClick={() => setState('open')}>
          <RotateCcw /> {t('tickets.reopen')}
        </Button>
      ) : (
        <Button variant="outline" className="justify-self-start" onClick={() => setState('closed')}>
          <CircleCheck /> {t('tickets.close')}
        </Button>
      )}
    </section>
  )
}
