import { useQuery, useQueryClient } from '@tanstack/react-query'
import { createFileRoute } from '@tanstack/react-router'
import { Ban, Undo2 } from 'lucide-react'
import { useState } from 'react'
import { useTranslation } from 'react-i18next'
import { FormError, Notice } from '@/components/form'
import { Loading } from '@/components/loading'
import { Badge } from '@/components/ui/badge'
import { Button } from '@/components/ui/button'
import { Card, CardContent, CardHeader, CardTitle } from '@/components/ui/card'
import { Input } from '@/components/ui/input'
import { Label } from '@/components/ui/label'
import { Segmented } from '@/components/ui/segmented'
import { api, post } from '@/lib/api'
import { parseIpPattern } from '@/lib/ip-pattern'
import { useRealm } from '@/lib/realm'
import type { Schemas } from '@/lib/session'

export const Route = createFileRoute('/admin/ip-bans')({
  validateSearch: (s: Record<string, unknown>): { pattern?: string } => ({
    pattern: typeof s.pattern === 'string' ? s.pattern : undefined,
  }),
  component: IpBans,
})

const DURATIONS = ['1', '7', '30', 'forever'] as const
type Duration = (typeof DURATIONS)[number]

function IpBans() {
  const { t, i18n } = useTranslation()
  const realm = useRealm().realm
  const qc = useQueryClient()
  const [pattern, setPattern] = useState(Route.useSearch().pattern ?? '')
  const [duration, setDuration] = useState<Duration>('7')
  const [reason, setReason] = useState('')
  const [msg, setMsg] = useState('')
  const [error, setError] = useState<unknown>(null)
  const key = ['ip-bans', realm?.id]
  const q = useQuery({
    queryKey: key,
    queryFn: () => api<Schemas['IpBanView'][]>(`/admin/realms/${realm!.id}/ip-bans`),
    enabled: !!realm,
  })
  const parsed = parseIpPattern(pattern)
  const num = new Intl.NumberFormat(i18n.language)
  const reasonOk = reason.trim().length >= 3

  async function act(fn: () => Promise<unknown>, done: string) {
    setError(null)
    setMsg('')
    try {
      await fn()
      setMsg(done)
      await qc.invalidateQueries({ queryKey: key })
    } catch (e) {
      setError(e)
    }
  }

  if (!realm) return null
  return (
    <div className="grid gap-4">
      <h1 className="text-2xl font-semibold">{t('ipban.title')} · {realm.name}</h1>
      <p className="max-w-2xl text-sm text-muted-foreground">{t('ipban.lead')}</p>
      <Card>
        <CardHeader><CardTitle className="text-base">{t('ipban.new')}</CardTitle></CardHeader>
        <CardContent>
          <form
            className="grid gap-4"
            onSubmit={(e) => {
              e.preventDefault()
              act(
                () => post(`/admin/realms/${realm.id}/ip-bans`, { pattern, days: duration === 'forever' ? null : Number(duration), reason }),
                t('ipban.banned', { pattern: parsed?.pattern ?? pattern }),
              ).then(() => setPattern(''))
            }}
          >
            <div className="grid gap-1.5">
              <Label htmlFor="ip-pattern">{t('ipban.pattern')}</Label>
              <Input
                id="ip-pattern"
                value={pattern}
                onChange={(e) => setPattern(e.target.value)}
                placeholder="203.0.113.7 · 203.0.113.* · 203.0.113.0/24"
                className="font-mono"
                autoComplete="off"
                spellCheck={false}
                aria-invalid={pattern !== '' && !parsed}
                aria-describedby="ip-pattern-hint"
              />
              <p id="ip-pattern-hint" className="text-xs text-muted-foreground" aria-live="polite">
                {pattern === ''
                  ? t('ipban.patternHint')
                  : parsed
                    ? t('ipban.preview', { pattern: parsed.pattern, count: parsed.addresses, n: num.format(parsed.addresses) })
                    : <span className="text-destructive">{t('errors.ip_pattern_invalid')}</span>}
              </p>
            </div>
            <div className="grid gap-1.5">
              <span className="text-sm font-medium">{t('ipban.duration')}</span>
              <Segmented
                label={t('ipban.duration')}
                value={duration}
                onChange={setDuration}
                options={DURATIONS.map((d) => ({ value: d, label: d === 'forever' ? t('ipban.forever') : t('ipban.days', { count: Number(d) }) }))}
                className="self-start"
              />
            </div>
            <div className="grid gap-1.5">
              <Label htmlFor="ip-reason">{t('admin.reason')}</Label>
              <Input id="ip-reason" value={reason} onChange={(e) => setReason(e.target.value)} maxLength={500} />
            </div>
            {msg && <Notice>{msg}</Notice>}
            <FormError error={error} />
            <Button type="submit" variant="destructive" className="justify-self-start" disabled={!parsed || !reasonOk}>
              <Ban /> {t('ipban.ban')}
            </Button>
          </form>
        </CardContent>
      </Card>
      <Card className="overflow-hidden py-0">
        {q.isPending && <Loading rows={3} />}
        <FormError error={q.error} />
        {q.data?.length === 0 && <p className="p-6 text-sm text-muted-foreground">{t('ipban.none')}</p>}
        <ul className="divide-y">
          {q.data?.map((b) => (
            <li key={b.pattern + b.since} className="flex flex-wrap items-center gap-x-4 gap-y-2 px-4 py-3">
              <code className="font-mono text-sm font-medium">{b.pattern}</code>
              {b.until ? (
                <span className="text-sm text-muted-foreground tabular-nums">{t('ipban.until', { when: b.until })}</span>
              ) : (
                <Badge variant="destructive">{t('ipban.forever')}</Badge>
              )}
              <span className="min-w-0 flex-1 truncate text-sm text-muted-foreground" title={b.reason}>{b.reason}</span>
              <Button
                size="sm"
                variant="outline"
                disabled={!reasonOk}
                title={reasonOk ? undefined : t('ipban.reasonFirst')}
                onClick={() => act(() => post(`/admin/realms/${realm.id}/ip-bans/unban`, { pattern: b.pattern, reason }), t('ipban.lifted', { pattern: b.pattern }))}
              >
                <Undo2 /> {t('admin.unban')}
              </Button>
            </li>
          ))}
        </ul>
      </Card>
    </div>
  )
}
