import { useQuery, useQueryClient } from '@tanstack/react-query'
import { Save, Send } from 'lucide-react'
import { useEffect, useId, useState } from 'react'
import { useTranslation } from 'react-i18next'
import { FormError, Notice } from '@/components/form'
import { Loading } from '@/components/loading'
import { Button } from '@/components/ui/button'
import { Input } from '@/components/ui/input'
import { Label } from '@/components/ui/label'
import { api, post } from '@/lib/api'
import type { Schemas } from '@/lib/session'

type View = Schemas['DiscordSettingsView']
const EVENTS = ['ticket', 'registration', 'staff', 'delivery', 'realm'] as const

export function DiscordSettings() {
  const { t } = useTranslation()
  const id = useId()
  const qc = useQueryClient()
  const q = useQuery({ queryKey: ['discord-settings'], queryFn: () => api<View>('/admin/discord') })
  const [webhook, setWebhook] = useState('')
  const [events, setEvents] = useState<string[] | null>(null)
  const [role, setRole] = useState('')
  const [msg, setMsg] = useState<string | null>(null)
  const [error, setError] = useState<unknown>(null)
  const [busy, setBusy] = useState(false)
  useEffect(() => {
    if (q.data && events === null) {
      setEvents(q.data.events)
      setRole(q.data.mention_role ?? '')
    }
  }, [q.data, events])

  if (q.isError) return <FormError error={q.error} />
  if (!q.data || events === null) return <Loading rows={2} />
  const toggle = (e: string) => setEvents(events.includes(e) ? events.filter((x) => x !== e) : [...events, e])

  async function run(fn: () => Promise<unknown>, done: string) {
    setBusy(true)
    setError(null)
    setMsg(null)
    try {
      await fn()
      setMsg(done)
    } catch (e) {
      setError(e)
    } finally {
      setBusy(false)
    }
  }

  async function save() {
    const r = await api<View>('/admin/discord', { method: 'PUT', body: { webhook: webhook.trim() || null, events, mention_role: role || null } })
    qc.setQueryData(['discord-settings'], r)
    setWebhook('')
  }

  return (
    <div className="grid gap-5">
      <div className="grid gap-1.5">
        <Label htmlFor={`${id}-hook`}>{t('discord.webhook')}</Label>
        <Input id={`${id}-hook`} type="password" autoComplete="off" spellCheck={false} className="font-mono text-xs"
          placeholder={q.data.webhook ?? 'https://discord.com/api/webhooks/…'} value={webhook} onChange={(e) => setWebhook(e.target.value)} />
        <p className="text-xs text-muted-foreground">{q.data.webhook ? t('discord.webhookSet') : t('discord.webhookHint')}</p>
      </div>
      <fieldset className="grid gap-2">
        <legend className="mb-1 text-sm font-medium">{t('discord.events')}</legend>
        {EVENTS.map((e) => (
          <label key={e} className="flex items-start gap-2 text-sm">
            <input type="checkbox" className="mt-1" checked={events.includes(e)} onChange={() => toggle(e)} />
            <span className="grid">
              <span>{t(`discord.event.${e}`)}</span>
              <span className="text-xs text-muted-foreground">{t(`discord.eventHint.${e}`)}</span>
            </span>
          </label>
        ))}
      </fieldset>
      <div className="grid gap-1.5">
        <Label htmlFor={`${id}-role`}>{t('discord.role')}</Label>
        <Input id={`${id}-role`} inputMode="numeric" className="w-56 font-mono" value={role} onChange={(e) => setRole(e.target.value.trim())} />
        <p className="text-xs text-muted-foreground">{t('discord.roleHint')}</p>
      </div>
      {msg && <Notice>{msg}</Notice>}
      <FormError error={error} />
      <div className="flex flex-wrap gap-2">
        <Button disabled={busy} onClick={() => run(save, t('admin.saved'))}>
          <Save /> {t('discord.save')}
        </Button>
        <Button variant="outline" disabled={busy || !q.data.webhook} onClick={() => run(() => post('/admin/discord/test'), t('discord.tested'))}>
          <Send /> {t('discord.test')}
        </Button>
        {q.data.webhook && (
          <Button variant="ghost" disabled={busy} onClick={() => run(async () => {
            const r = await api<View>('/admin/discord', { method: 'PUT', body: { webhook: '', events, mention_role: role || null } })
            qc.setQueryData(['discord-settings'], r)
          }, t('discord.removed'))}>
            {t('discord.remove')}
          </Button>
        )}
      </div>
    </div>
  )
}
