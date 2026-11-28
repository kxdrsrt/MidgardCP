import { useQuery, useQueryClient } from '@tanstack/react-query'
import { ArrowRightLeft, Coins, FileText, Newspaper } from 'lucide-react'
import { type ReactNode, useId, useState } from 'react'
import { useTranslation } from 'react-i18next'
import { FormError, Notice } from '@/components/form'
import { Loading } from '@/components/loading'
import { Button } from '@/components/ui/button'
import { Card, CardContent, CardHeader, CardTitle } from '@/components/ui/card'
import { Switch } from '@/components/ui/switch'
import { api, post } from '@/lib/api'
import type { Schemas } from '@/lib/session'

type Preview = Schemas['FluxPreview']
type Pick = { news: boolean; pages: boolean; credits: boolean }

/** Staff → Site: one-time move from FluxCP (administrators only, the API refuses everyone else). */
export function FluxcpImport({ realmId, realmName }: { realmId: string; realmName: string }) {
  const { t, i18n } = useTranslation()
  const qc = useQueryClient()
  const key = ['fluxcp', realmId]
  const q = useQuery({ queryKey: key, queryFn: () => api<Preview>(`/admin/realms/${realmId}/import/fluxcp`) })
  const [pick, setPick] = useState<Pick>({ news: true, pages: true, credits: true })
  const [allRealms, setAllRealms] = useState(false)
  const [busy, setBusy] = useState(false)
  const [msg, setMsg] = useState('')
  const [error, setError] = useState<unknown>(null)
  const allRealmsId = useId()
  const num = new Intl.NumberFormat(i18n.language)
  const p = q.data
  const nothing = !p || (p.news.found == null && p.pages.found == null && p.credits.accounts == null)
  const available = {
    news: !!p && p.news.new > 0,
    pages: !!p && p.pages.new > 0,
    credits: !!p && p.credits.new_accounts > 0,
  }
  const chosen = (Object.keys(available) as (keyof Pick)[]).filter((k) => pick[k] && available[k])

  async function run() {
    setBusy(true)
    setError(null)
    setMsg('')
    try {
      const r = await post<Schemas['FluxResult']>(`/admin/realms/${realmId}/import/fluxcp`, {
        news: chosen.includes('news'),
        pages: chosen.includes('pages'),
        credits: chosen.includes('credits'),
        news_all_realms: allRealms,
      })
      setMsg(t('fluxcp.done', { news: r.news, pages: r.pages, accounts: r.credit_accounts, booked: num.format(r.booked_credits) }))
      await qc.invalidateQueries({ queryKey: key })
    } catch (e) {
      setError(e)
    } finally {
      setBusy(false)
    }
  }

  return (
    <Card>
      <CardHeader>
        <CardTitle className="flex items-center gap-2 text-base">
          <ArrowRightLeft className="size-4 text-muted-foreground" aria-hidden /> {t('fluxcp.title')} · {realmName}
        </CardTitle>
      </CardHeader>
      <CardContent className="grid gap-4 text-sm">
        <p className="max-w-2xl text-muted-foreground">{t('fluxcp.lead')}</p>
        {q.isPending && <Loading rows={3} />}
        <FormError error={q.error} />
        {p && (
          <ul className="grid gap-2">
            <Row icon={<Newspaper />} label={t('fluxcp.news')} on={pick.news} enabled={available.news} onChange={(v) => setPick({ ...pick, news: v })}>
              {p.news.found == null ? t('fluxcp.missing') : t('fluxcp.found', { found: p.news.found, new: p.news.new })}
            </Row>
            <Row icon={<FileText />} label={t('fluxcp.pages')} on={pick.pages} enabled={available.pages} onChange={(v) => setPick({ ...pick, pages: v })}>
              {p.pages.found == null ? t('fluxcp.missing') : t('fluxcp.found', { found: p.pages.found, new: p.pages.new })}
              {p.pages.taken.length > 0 && <span className="block text-xs">{t('fluxcp.taken', { slugs: p.pages.taken.join(', ') })}</span>}
            </Row>
            <Row icon={<Coins />} label={t('fluxcp.credits')} on={pick.credits} enabled={available.credits} onChange={(v) => setPick({ ...pick, credits: v })}>
              {p.credits.accounts == null
                ? t('fluxcp.missing')
                : t('fluxcp.creditsFound', { accounts: num.format(p.credits.accounts), total: num.format(p.credits.total), new: p.credits.new_accounts, linked: p.credits.linked })}
              {p.credits.accounts != null && <span className="block text-xs">{t('fluxcp.creditsHow')}</span>}
            </Row>
          </ul>
        )}
        {p && available.news && (
          <div className="flex items-center gap-3">
            <Switch checked={allRealms} onChange={setAllRealms} labelledBy={allRealmsId} />
            <span id={allRealmsId}>{t('fluxcp.allRealms')}</span>
          </div>
        )}
        {msg && <Notice>{msg}</Notice>}
        <FormError error={error} />
        {!nothing && (
          <Button className="justify-self-start" disabled={busy || chosen.length === 0} onClick={run}>
            <ArrowRightLeft /> {t('fluxcp.run')}
          </Button>
        )}
      </CardContent>
    </Card>
  )
}

function Row({ icon, label, on, enabled, onChange, children }: {
  icon: ReactNode
  label: string
  on: boolean
  enabled: boolean
  onChange: (v: boolean) => void
  children: ReactNode
}) {
  const id = useId()
  return (
    <li className="flex items-start gap-3 rounded-lg border p-3">
      <span className="mt-0.5 text-muted-foreground [&_svg]:size-4" aria-hidden>{icon}</span>
      <div className="min-w-0 flex-1">
        <span id={id} className="font-medium">{label}</span>
        <p id={`${id}-d`} className="text-muted-foreground">{children}</p>
      </div>
      <Switch checked={on && enabled} disabled={!enabled} onChange={onChange} labelledBy={id} describedBy={`${id}-d`} />
    </li>
  )
}
