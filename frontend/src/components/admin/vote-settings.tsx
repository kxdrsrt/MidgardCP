import { useQuery, useQueryClient } from '@tanstack/react-query'
import { Check, Copy, Plus, RotateCw, Save, Trash2 } from 'lucide-react'
import { useEffect, useId, useState } from 'react'
import { useTranslation } from 'react-i18next'
import { RewardFields } from '@/components/admin/reward-fields'
import { selectClass } from '@/components/database/toolbar'
import { FormError, Notice } from '@/components/form'
import { Loading } from '@/components/loading'
import { Badge } from '@/components/ui/badge'
import { Button } from '@/components/ui/button'
import { Input } from '@/components/ui/input'
import { Label } from '@/components/ui/label'
import { api, post } from '@/lib/api'
import type { Schemas } from '@/lib/session'

type Site = Schemas['VoteSiteBody']
type View = Schemas['VoteSettingsView']

/**
 * Starting points per toplist. GTop100 and TopG follow their own documentation (gtop100.com/test/pingback,
 * topg.org/postback-help); Xtremetop100 and Top100Arena publish none, their fields come from open-source vote
 * scripts and are marked as unverified.
 */
const PRESETS: Record<string, { site: Omit<Site, 'reward'>; verified: boolean; hint?: string }> = {
  gtop100: {
    verified: true,
    site: { id: 'gtop100', name: 'GTop100', kind: 'gtop100', vote_url: 'https://gtop100.com/ragnarok-online-private-servers/sitedetails-SITEID?vote=1&pingUsername={user}', cooldown_hours: 12, pingback_key: '', user_param: null, allowed_ips: [] },
  },
  topg: {
    verified: true,
    site: { id: 'topg', name: 'TopG', kind: 'topg', vote_url: 'https://topg.org/ragnarok-private-servers/server-SITEID?p={user}', cooldown_hours: 6, pingback_key: null, user_param: null, allowed_ips: ['145.239.130.28'] },
  },
  xtremetop100: {
    verified: false,
    site: { id: 'xtremetop100', name: 'Xtremetop100', kind: 'generic', vote_url: 'https://www.xtremetop100.com/in.php?site=SITEID&postback={user}', cooldown_hours: 12, pingback_key: null, user_param: 'custom', allowed_ips: [] },
  },
  top100arena: {
    verified: false,
    hint: 'top100arena',
    site: { id: 'top100arena', name: 'Top100Arena', kind: 'generic', vote_url: 'https://www.top100arena.com/in.asp?id=SITEID&incentive={user}', cooldown_hours: 12, pingback_key: null, user_param: 'postback', allowed_ips: [] },
  },
  other: {
    verified: false,
    site: { id: 'toplist', name: '', kind: 'generic', vote_url: 'https://', cooldown_hours: 12, pingback_key: null, user_param: 'user', allowed_ips: [] },
  },
}

const REWARD: Site['reward'] = { kind: 'points', nameid: null, amount: 1, currency: 'vote_points' }

export function VoteSettings() {
  const { t } = useTranslation()
  const qc = useQueryClient()
  const q = useQuery({ queryKey: ['vote-settings'], queryFn: () => api<View>('/admin/vote') })
  const [draft, setDraft] = useState<Site[] | null>(null)
  const [preset, setPreset] = useState('gtop100')
  const [msg, setMsg] = useState<string | null>(null)
  const [error, setError] = useState<unknown>(null)
  const [busy, setBusy] = useState(false)
  useEffect(() => {
    if (q.data && !draft) setDraft(q.data.sites.map((s) => s.site))
  }, [q.data, draft])

  if (q.isError) return <FormError error={q.error} />
  if (!draft || !q.data) return <Loading rows={3} />
  const callbacks = new Map(q.data.sites.map((s) => [s.site.id, s.callback_url]))
  const set = (i: number, s: Site) => setDraft(draft.map((x, j) => (j === i ? s : x)))

  function add() {
    const p = PRESETS[preset]
    let id = p.site.id
    for (let n = 2; draft!.some((s) => s.id === id); n++) id = `${p.site.id}-${n}`
    setDraft([...draft!, { ...p.site, id, reward: REWARD }])
  }

  async function run(fn: () => Promise<View>, done: string) {
    setBusy(true)
    setError(null)
    setMsg(null)
    try {
      const r = await fn()
      qc.setQueryData(['vote-settings'], r)
      setDraft(r.sites.map((s) => s.site))
      setMsg(done)
    } catch (e) {
      setError(e)
    } finally {
      setBusy(false)
    }
  }

  return (
    <div className="grid gap-5">
      <p className="text-sm text-muted-foreground">{t('vote.adminLead')}</p>
      {draft.length === 0 && <p className="text-sm text-muted-foreground">{t('vote.noSites')}</p>}
      <ul className="grid gap-3">
        {draft.map((s, i) => (
          <SiteEditor key={i} site={s} saved={callbacks.has(s.id)} callback={callbacks.get(s.id)}
            onChange={(x) => set(i, x)}
            onRemove={() => setDraft(draft.filter((_, j) => j !== i))}
            onRotate={() => run(() => post<View>(`/admin/vote/${s.id}/rotate`), t('vote.rotated'))} />
        ))}
      </ul>
      <div className="flex flex-wrap items-center gap-2">
        <select aria-label={t('vote.preset')} className={selectClass} value={preset} onChange={(e) => setPreset(e.target.value)}>
          {Object.keys(PRESETS).map((k) => <option key={k} value={k}>{t(`vote.presets.${k}`)}</option>)}
        </select>
        <Button variant="outline" disabled={draft.length >= 10} onClick={add}>
          <Plus /> {t('vote.addSite')}
        </Button>
      </div>
      {msg && <Notice>{msg}</Notice>}
      <FormError error={error} />
      <Button className="justify-self-start" disabled={busy} onClick={() => run(() => api<View>('/admin/vote', { method: 'PUT', body: { sites: draft } }), t('admin.saved'))}>
        <Save /> {t('vote.save')}
      </Button>
      <VoteLog />
    </div>
  )
}

function SiteEditor({ site, saved, callback, onChange, onRemove, onRotate }: {
  site: Site
  saved: boolean
  callback?: string
  onChange: (s: Site) => void
  onRemove: () => void
  onRotate: () => void
}) {
  const { t } = useTranslation()
  const id = useId()
  const preset = Object.values(PRESETS).find((p) => p.site.kind === site.kind && (site.kind !== 'generic' || p.site.user_param === site.user_param))
  const verified = site.kind !== 'generic'
  return (
    <li className="grid gap-4 rounded-lg p-4 ring-1 ring-border">
      <div className="flex flex-wrap items-end gap-3">
        <div className="grid gap-1.5">
          <Label htmlFor={`${id}-name`}>{t('vote.name')}</Label>
          <Input id={`${id}-name`} className="w-44" value={site.name} onChange={(e) => onChange({ ...site, name: e.target.value })} />
        </div>
        <div className="grid gap-1.5">
          <Label htmlFor={`${id}-id`}>{t('vote.id')}</Label>
          <Input id={`${id}-id`} className="w-36 font-mono" value={site.id} disabled={saved} spellCheck={false}
            onChange={(e) => onChange({ ...site, id: e.target.value.toLowerCase() })} />
        </div>
        <div className="grid gap-1.5">
          <Label htmlFor={`${id}-cd`}>{t('vote.cooldown')}</Label>
          <Input id={`${id}-cd`} type="number" min={1} max={48} className="w-24" value={site.cooldown_hours}
            onChange={(e) => onChange({ ...site, cooldown_hours: Number(e.target.value) })} />
        </div>
        <Badge variant={verified ? 'secondary' : 'outline'} className="mb-2">
          {verified ? t('vote.verified') : t('vote.unverified')}
        </Badge>
        <Button variant="ghost" size="icon" className="mb-0.5 ml-auto" aria-label={t('vote.removeSite', { name: site.name || site.id })} onClick={onRemove}>
          <Trash2 />
        </Button>
      </div>
      <div className="grid gap-1.5">
        <Label htmlFor={`${id}-url`}>{t('vote.voteUrl')}</Label>
        <Input id={`${id}-url`} className="font-mono text-xs" spellCheck={false} value={site.vote_url} onChange={(e) => onChange({ ...site, vote_url: e.target.value })} />
        <p className="text-xs text-muted-foreground">{t('vote.voteUrlHint')}</p>
      </div>
      <div className="flex flex-wrap items-center gap-3">
        <span className="w-14 text-sm text-muted-foreground">{t('vote.reward')}</span>
        <RewardFields value={site.reward} points="vote_points" onChange={(r) => onChange({ ...site, reward: r })} />
      </div>
      <div className="flex flex-wrap items-end gap-3">
        {site.kind === 'gtop100' && (
          <div className="grid gap-1.5">
            <Label htmlFor={`${id}-key`}>{t('vote.pingbackKey')}</Label>
            <Input id={`${id}-key`} type="password" autoComplete="off" className="w-64" value={site.pingback_key ?? ''}
              onChange={(e) => onChange({ ...site, pingback_key: e.target.value })} />
          </div>
        )}
        {site.kind === 'generic' && (
          <div className="grid gap-1.5">
            <Label htmlFor={`${id}-param`}>{t('vote.userParam')}</Label>
            <Input id={`${id}-param`} className="w-36 font-mono" spellCheck={false} value={site.user_param ?? ''}
              onChange={(e) => onChange({ ...site, user_param: e.target.value })} />
          </div>
        )}
        <div className="grid gap-1.5">
          <Label htmlFor={`${id}-ips`}>{t('vote.allowedIps')}</Label>
          <Input id={`${id}-ips`} className="w-72 font-mono text-xs" spellCheck={false} placeholder={t('vote.anyAddress')}
            value={(site.allowed_ips ?? []).join(', ')}
            onChange={(e) => onChange({ ...site, allowed_ips: e.target.value.split(/[,\s]+/).filter(Boolean) })} />
        </div>
      </div>
      {callback ? (
        <CallbackUrl url={callback} hint={preset?.hint} onRotate={onRotate} />
      ) : (
        <p className="text-xs text-muted-foreground">{t('vote.saveForUrl')}</p>
      )}
    </li>
  )
}

function CallbackUrl({ url, hint, onRotate }: { url: string; hint?: string; onRotate: () => void }) {
  const { t } = useTranslation()
  const [copied, setCopied] = useState(false)
  async function copy() {
    await navigator.clipboard.writeText(url)
    setCopied(true)
    setTimeout(() => setCopied(false), 1500)
  }
  return (
    <div className="grid gap-1.5">
      <span className="text-sm font-medium">{t('vote.callbackUrl')}</span>
      <div className="flex flex-wrap items-center gap-2">
        <code className="min-w-0 flex-1 truncate rounded-md bg-muted px-2 py-1.5 text-xs">{url}</code>
        <Button variant="outline" size="sm" onClick={copy}>
          {copied ? <Check /> : <Copy />} {copied ? t('vote.copied') : t('vote.copy')}
        </Button>
        <Button variant="ghost" size="sm" onClick={onRotate}>
          <RotateCw /> {t('vote.rotate')}
        </Button>
      </div>
      <p className="text-xs text-muted-foreground">{hint ? t(`vote.hint.${hint}`) : t('vote.callbackHint')}</p>
    </div>
  )
}

function VoteLog() {
  const { t, i18n } = useTranslation()
  const q = useQuery({
    queryKey: ['vote-events'],
    queryFn: () => api<Schemas['VoteEventView'][]>('/admin/vote/events'),
    refetchInterval: 30_000,
  })
  const time = new Intl.DateTimeFormat(i18n.language, { dateStyle: 'short', timeStyle: 'medium' })
  const events = q.data ?? []
  return (
    <section className="grid gap-2">
      <h3 className="text-sm font-semibold">{t('vote.log')}</h3>
      {q.isSuccess && events.length === 0 && <p className="text-sm text-muted-foreground">{t('vote.logEmpty')}</p>}
      {events.length > 0 && (
        <div className="overflow-x-auto">
          <table className="w-full text-sm">
            <thead className="text-left text-xs text-muted-foreground">
              <tr>
                <th className="py-1.5 pr-3 font-medium">{t('vote.when')}</th>
                <th className="py-1.5 pr-3 font-medium">{t('vote.site')}</th>
                <th className="py-1.5 pr-3 font-medium">{t('vote.player')}</th>
                <th className="py-1.5 pr-3 font-medium">{t('vote.result')}</th>
                <th className="py-1.5 pr-3 font-medium">{t('vote.from')}</th>
              </tr>
            </thead>
            <tbody>
              {events.map((e, i) => (
                <tr key={i} className="border-t border-border/60">
                  <td className="py-1.5 pr-3 whitespace-nowrap tabular-nums">{time.format(new Date(e.at))}</td>
                  <td className="py-1.5 pr-3">{e.site_id}</td>
                  <td className="py-1.5 pr-3">{e.display_name ?? '—'}</td>
                  <td className="py-1.5 pr-3">
                    <Badge variant={e.result === 'credited' ? 'secondary' : 'outline'}>{t(`vote.results.${e.result}`)}</Badge>
                    {e.detail && <span className="ml-2 text-xs text-muted-foreground">{e.detail}</span>}
                  </td>
                  <td className="py-1.5 pr-3 font-mono text-xs text-muted-foreground">{e.source_ip ?? '—'}</td>
                </tr>
              ))}
            </tbody>
          </table>
        </div>
      )}
    </section>
  )
}
