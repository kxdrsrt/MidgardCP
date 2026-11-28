import { useInfiniteQuery } from '@tanstack/react-query'
import { createFileRoute, useNavigate } from '@tanstack/react-router'
import { ChevronDown, Search } from 'lucide-react'
import { type FormEvent, useState } from 'react'
import { useTranslation } from 'react-i18next'
import { FormError, Notice } from '@/components/form'
import { ItemIcon } from '@/components/item-icon'
import { Loading } from '@/components/loading'
import { td, th } from '@/components/public/pager'
import { Button } from '@/components/ui/button'
import { Card, CardContent } from '@/components/ui/card'
import { Input } from '@/components/ui/input'
import { Label } from '@/components/ui/label'
import { api } from '@/lib/api'
import { useDbFormat } from '@/lib/database'
import { can, usePermissions } from '@/lib/permissions'
import { useRealm } from '@/lib/realm'
import type { Schemas } from '@/lib/session'

const KINDS = ['pick', 'zeny', 'cash', 'mvp', 'command', 'npc', 'branch', 'chat', 'login', 'feeding'] as const
type Kind = (typeof KINDS)[number]

/** Which filters a log table supports (the server ignores the others). */
const FILTERS: Record<Kind, readonly ('char_id' | 'account_id' | 'item_id' | 'map' | 'user' | 'ip')[]> = {
  pick: ['char_id', 'item_id', 'map'],
  zeny: ['char_id', 'map'],
  cash: ['char_id', 'map'],
  mvp: ['char_id', 'item_id', 'map'],
  command: ['char_id', 'account_id', 'map'],
  npc: ['char_id', 'account_id', 'map'],
  branch: ['char_id', 'account_id', 'map'],
  chat: ['char_id', 'account_id', 'map'],
  login: ['user', 'ip'],
  feeding: ['char_id', 'item_id', 'map'],
}

type Filters = Partial<Record<'char_id' | 'account_id' | 'item_id' | 'map' | 'user' | 'ip', string>>

interface Search extends Filters {
  kind?: Kind
}

export const Route = createFileRoute('/admin/logs')({
  validateSearch: (s: Record<string, unknown>): Search => {
    const out: Search = { kind: KINDS.includes(s.kind as Kind) ? (s.kind as Kind) : undefined }
    for (const k of ['char_id', 'account_id', 'item_id', 'map', 'user', 'ip'] as const) {
      const v = s[k]
      if (typeof v === 'string' || typeof v === 'number') out[k] = String(v)
    }
    return out
  },
  component: Logs,
})

function Logs() {
  const { t } = useTranslation()
  const realm = useRealm().realm
  const me = usePermissions().data
  const search = Route.useSearch()
  const navigate = useNavigate({ from: '/admin/logs' })
  const kind = search.kind ?? 'pick'
  const kinds = KINDS.filter((k) => (k === 'chat' ? can(me, 'logs.chat') : can(me, 'logs.view')))
  const [draft, setDraft] = useState<Filters>(search)
  const fields = FILTERS[kind]

  const params = new URLSearchParams({ limit: '50' })
  for (const f of fields) if (search[f]) params.set(f, search[f]!)
  const q = useInfiniteQuery({
    queryKey: ['logs', realm?.id, kind, params.toString()],
    queryFn: ({ pageParam }) =>
      api<Schemas['LogPage']>(`/admin/realms/${realm!.id}/logs/${kind}?${params}${pageParam ? `&cursor=${encodeURIComponent(pageParam)}` : ''}`),
    initialPageParam: '',
    getNextPageParam: (last) => last.next ?? undefined,
    enabled: !!realm && can(me, kind === 'chat' ? 'logs.chat' : 'logs.view'),
  })

  function submit(e: FormEvent) {
    e.preventDefault()
    const next: Search = { kind }
    for (const f of fields) if (draft[f]?.trim()) next[f] = draft[f]!.trim()
    navigate({ search: next })
  }

  if (!realm || !me) return null
  if (kinds.length === 0) return <Notice>{t('logs.noPermission')}</Notice>
  const entries = q.data?.pages.flatMap((p) => p.entries) ?? []

  return (
    <section className="grid gap-6">
      <h1 className="text-2xl font-semibold tracking-tight">{t('logs.title')}</h1>
      <form onSubmit={submit} className="grid gap-4 sm:grid-cols-[minmax(0,14rem)_1fr] sm:items-end">
        <div className="grid gap-1.5">
          <Label htmlFor="log-kind">{t('logs.kind')}</Label>
          <select
            id="log-kind"
            value={kind}
            onChange={(e) => {
              setDraft({})
              navigate({ search: { kind: e.target.value as Kind } })
            }}
            className="h-11 rounded-lg border border-input bg-transparent px-2.5 text-base outline-none focus-visible:ring-[3px] focus-visible:ring-ring/50 sm:h-10 sm:text-sm"
          >
            {kinds.map((k) => (
              <option key={k} value={k}>
                {t(`logs.kinds.${k}`)}
              </option>
            ))}
          </select>
        </div>
        <div className="flex flex-wrap items-end gap-3">
          {fields.map((f) => (
            <div key={f} className="grid min-w-0 flex-1 basis-32 gap-1.5">
              <Label htmlFor={`log-${f}`}>{t(`logs.filter.${f}${f === 'item_id' && kind === 'mvp' ? '_mvp' : ''}`)}</Label>
              <Input
                id={`log-${f}`}
                inputMode={f.endsWith('_id') ? 'numeric' : undefined}
                maxLength={f === 'map' ? 11 : 23}
                value={draft[f] ?? ''}
                onChange={(e) => setDraft({ ...draft, [f]: e.target.value })}
              />
            </div>
          ))}
          <Button type="submit" className="min-h-11 sm:min-h-10">
            <Search /> {t('logs.search')}
          </Button>
        </div>
      </form>
      {kind === 'chat' && <Notice>{t('logs.chatAudited')}</Notice>}
      <Card className="overflow-hidden py-0">
        <CardContent className="overflow-x-auto p-0">
          {q.isError ? (
            <div className="p-6"><FormError error={q.error} /></div>
          ) : q.isPending ? (
            <Loading rows={8} />
          ) : entries.length === 0 ? (
            <p className="p-6 text-sm text-muted-foreground">{t('logs.empty')}</p>
          ) : (
            <LogTable kind={kind} entries={entries} />
          )}
        </CardContent>
      </Card>
      {q.hasNextPage && (
        <Button variant="outline" className="min-h-11 justify-self-center" disabled={q.isFetchingNextPage} onClick={() => q.fetchNextPage()}>
          <ChevronDown /> {t('logs.older')}
        </Button>
      )}
      <p className="text-xs text-muted-foreground">{t('logs.note')}</p>
    </section>
  )
}

function LogTable({ kind, entries }: { kind: Kind; entries: Schemas['LogEntry'][] }) {
  const { t } = useTranslation()
  const f = useDbFormat()
  const code = (c: string | null | undefined) => {
    if (!c) return ''
    const group = kind === 'chat' ? 'chat' : 'pick'
    const main = t(`logs.code.${group}.${c[0]}`, { defaultValue: c[0] })
    return kind === 'cash' && c[1] ? `${main} · ${t(`logs.code.cash.${c[1]}`, { defaultValue: c[1] })}` : main
  }
  return (
    <table className="w-full text-sm">
      <thead className="text-muted-foreground">
        <tr className="border-b">
          <th className={`${th} whitespace-nowrap`}>{t('logs.time')}</th>
          <th className={th}>{kind === 'login' ? t('logs.filter.user') : t('logs.character')}</th>
          <th className={th}>{t('logs.what')}</th>
          <th className={`${th} hidden md:table-cell`}>{t('logs.where')}</th>
        </tr>
      </thead>
      <tbody>
        {entries.map((e, i) => (
          <tr key={`${e.id}-${i}`} className="border-b align-top last:border-0">
            <td className={`${td} font-mono text-xs whitespace-nowrap text-muted-foreground`}>{e.time.replace('T', ' ')}</td>
            <td className={td}>
              <span className="font-medium">{e.char_name ?? (e.char_id ? `#${e.char_id}` : '–')}</span>
              {e.char_id && e.char_name && <span className="block font-mono text-xs text-muted-foreground">#{e.char_id}</span>}
            </td>
            <td className={`${td} min-w-56`}>
              {e.item_id ? (
                <span className="flex items-center gap-2">
                  {kind !== 'mvp' && <ItemIcon id={e.item_id} />}
                  <span>
                    {e.amount != null && kind !== 'mvp' && kind !== 'feeding' && (
                      <span className={`tabular-nums ${e.amount < 0 ? 'text-destructive' : 'text-success'}`}>
                        {e.amount > 0 ? '+' : ''}
                        {f.num(e.amount)}{' '}
                      </span>
                    )}
                    {e.refine ? `+${e.refine} ` : ''}
                    {e.item_name ?? `#${e.item_id}`}
                    {e.cards.length > 0 && <span className="text-muted-foreground"> [{e.cards.map((c) => c.name ?? `#${c.item_id}`).join(', ')}]</span>}
                  </span>
                </span>
              ) : e.amount != null && (kind === 'zeny' || kind === 'cash') ? (
                <span className={`tabular-nums ${e.amount < 0 ? 'text-destructive' : 'text-success'}`}>
                  {e.amount > 0 ? '+' : ''}
                  {f.num(e.amount)} {kind === 'zeny' ? 'z' : ''}
                </span>
              ) : null}
              {e.text && <span className="block [overflow-wrap:anywhere] whitespace-pre-wrap">{kind === 'chat' && e.text.includes('\t') ? `→ ${e.text.replace('\t', ': ')}` : e.text}</span>}
              {kind === 'login' && <span className="block font-mono text-xs text-muted-foreground">{e.ip} · {e.result}</span>}
              {e.code && <span className="mt-0.5 block text-xs text-muted-foreground">{code(e.code)}</span>}
            </td>
            <td className={`${td} hidden font-mono text-xs text-muted-foreground md:table-cell`}>{e.map ?? ''}</td>
          </tr>
        ))}
      </tbody>
    </table>
  )
}
