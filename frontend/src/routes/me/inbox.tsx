import { useQuery, useQueryClient } from '@tanstack/react-query'
import { Link, createFileRoute } from '@tanstack/react-router'
import { Inbox as InboxIcon, Send } from 'lucide-react'
import { useState } from 'react'
import { useTranslation } from 'react-i18next'
import { selectClass } from '@/components/database/toolbar'
import { FormError, Notice, Page } from '@/components/form'
import { InboxRow, WAITING, itemLabel } from '@/components/inbox-row'
import { Loading } from '@/components/loading'
import { Button } from '@/components/ui/button'
import { Card, CardContent, CardHeader, CardTitle } from '@/components/ui/card'
import { Label } from '@/components/ui/label'
import { api, post } from '@/lib/api'
import { useRealm } from '@/lib/realm'
import type { Schemas } from '@/lib/session'

export const Route = createFileRoute('/me/inbox')({ component: Inbox })

type Entry = Schemas['InboxItemView']
type Deliver = Schemas['DeliverView']

function useInbox() {
  return useQuery({
    queryKey: ['inbox'],
    queryFn: () => api<Entry[]>('/me/inbox'),
    // Entries move on by themselves (collected at the courier, recalled RODEX mail).
    refetchInterval: (q) => (q.state.data?.some((e) => e.state === 'delivering' || e.state === 'in_game') ? 30_000 : false),
  })
}

function Inbox() {
  const { t } = useTranslation()
  const q = useInbox()
  const realm = useRealm().realm
  const entries = q.data ?? []
  const waiting = entries.filter((e) => WAITING.includes(e.state))
  const history = entries.filter((e) => !WAITING.includes(e.state))
  return (
    <Page title={t('inbox.title')}>
      <p className="-mt-3 max-w-2xl text-sm text-muted-foreground">{t('inbox.lead')}</p>
      {q.isPending && <Loading rows={3} />}
      {q.isError && <FormError error={q.error} />}
      {realm && waiting.some((e) => e.state === 'pending') && <Target realm={realm} entries={waiting} />}
      {(!realm || !waiting.some((e) => e.state === 'pending')) && waiting.length > 0 && (
        <ul className="grid gap-2" aria-label={t('inbox.waiting')}>
          {waiting.map((e) => <InboxRow key={e.id} e={e} />)}
        </ul>
      )}
      {q.isSuccess && waiting.length === 0 && (
        <Card>
          <CardContent className="flex items-center gap-3 py-6 text-sm text-muted-foreground">
            <InboxIcon className="size-5 shrink-0" aria-hidden />
            {t('inbox.empty')}
          </CardContent>
        </Card>
      )}
      {history.length > 0 && (
        <section className="grid gap-2">
          <h2 className="text-lg font-semibold">{t('inbox.history')}</h2>
          <ul className="grid gap-1">{history.map((e) => <InboxRow key={e.id} e={e} quiet />)}</ul>
        </section>
      )}
    </Page>
  )
}

/** Where pending entries go in the selected realm: a game account (courier) or one of its characters (RODEX). */
function Target({ realm, entries }: { realm: Schemas['RealmView']; entries: Entry[] }) {
  const { t } = useTranslation()
  const qc = useQueryClient()
  const accounts = useQuery({
    queryKey: ['game-accounts', realm.id],
    queryFn: () => api<Schemas['GameAccountView'][]>(`/me/realms/${realm.id}/game-accounts`),
  })
  const chars = useQuery({
    queryKey: ['characters', realm.id],
    queryFn: () => api<Schemas['CharView'][]>(`/me/realms/${realm.id}/characters`),
    enabled: realm.delivery === 'rodex',
  })
  const [account, setAccount] = useState<number | null>(null)
  const [char, setChar] = useState<number | null>(null)
  const [busy, setBusy] = useState<string | null>(null)
  const [result, setResult] = useState<string | null>(null)
  const [error, setError] = useState<unknown>(null)
  const ga = account ?? accounts.data?.[0]?.account_id ?? null
  const ownChars = (chars.data ?? []).filter((c) => c.account_id === ga)
  const ch = char ?? ownChars[0]?.char_id ?? null
  const pending = entries.filter((e) => e.state === 'pending')

  if (realm.delivery === 'none') return <Notice>{t('inbox.noDelivery', { realm: realm.name })}</Notice>
  if (accounts.isSuccess && accounts.data.length === 0) {
    return (
      <Notice>
        {t('inbox.noGameAccount', { realm: realm.name })}{' '}
        <Link to="/me/accounts" className="underline underline-offset-4">{t('nav.gameAccounts')}</Link>
      </Notice>
    )
  }

  async function send(list: Entry[]) {
    if (!ga) return
    setError(null)
    setResult(null)
    let sent = 0
    let refused = ''
    for (const e of list) {
      setBusy(e.id)
      try {
        const r = await post<Deliver>(`/me/inbox/${e.id}/deliver`, { realm: realm.id, game_account_id: ga, char_id: realm.delivery === 'rodex' ? ch : null })
        if (r.outcome === 'in_game') sent++
        else if (r.outcome === 'refused') refused = r.note ?? ''
      } catch (err) {
        setError(err)
        break
      }
    }
    setBusy(null)
    if (sent) setResult(t(realm.delivery === 'claim' ? 'inbox.sentClaim' : 'inbox.sentRodex', { count: sent }))
    if (refused) setResult((r) => `${r ? r + ' ' : ''}${t('inbox.refused', { reason: refused })}`)
    await qc.invalidateQueries({ queryKey: ['inbox'] })
  }

  return (
    <Card>
      <CardHeader><CardTitle className="text-base">{t('inbox.sendTo', { realm: realm.name })}</CardTitle></CardHeader>
      <CardContent className="grid gap-4">
        <div className="flex flex-wrap items-end gap-4">
          <div className="grid gap-1.5">
            <Label htmlFor="inbox-account">{t('inbox.gameAccount')}</Label>
            <select id="inbox-account" className={selectClass} value={ga ?? ''} onChange={(ev) => { setAccount(Number(ev.target.value)); setChar(null) }}>
              {accounts.data?.map((a) => <option key={a.account_id} value={a.account_id}>{a.userid}</option>)}
            </select>
          </div>
          {realm.delivery === 'rodex' && (
            <div className="grid gap-1.5">
              <Label htmlFor="inbox-char">{t('inbox.character')}</Label>
              <select id="inbox-char" className={selectClass} value={ch ?? ''} onChange={(ev) => setChar(Number(ev.target.value))}>
                {ownChars.map((c) => <option key={c.char_id} value={c.char_id}>{c.name}</option>)}
              </select>
            </div>
          )}
          <Button disabled={!ga || (realm.delivery === 'rodex' && !ch) || busy !== null || pending.length === 0} onClick={() => send(pending)}>
            <Send /> {t('inbox.sendAll', { count: pending.length })}
          </Button>
        </div>
        <p className="text-xs text-muted-foreground">{t(realm.delivery === 'claim' ? 'inbox.howClaim' : 'inbox.howRodex')}</p>
        {result && <Notice>{result}</Notice>}
        <FormError error={error} />
        <ul className="grid gap-2" aria-label={t('inbox.waiting')}>
          {entries.map((e) => (
            <InboxRow key={e.id} e={e} action={e.state === 'pending' && (
              <Button variant="outline" size="sm" className="min-h-9" disabled={!ga || (realm.delivery === 'rodex' && !ch) || busy !== null} onClick={() => send([e])}
                aria-label={t('inbox.sendOne', { item: itemLabel(e) })}>
                <Send /> <span className="hidden sm:inline">{t('inbox.send')}</span>
              </Button>
            )} />
          ))}
        </ul>
      </CardContent>
    </Card>
  )
}
