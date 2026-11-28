import { Check, Copy } from 'lucide-react'
import { useId, useState } from 'react'
import { useTranslation } from 'react-i18next'
import { selectClass } from '@/components/database/toolbar'
import { Button } from '@/components/ui/button'
import { Label } from '@/components/ui/label'
import { useRealms } from '@/lib/session'

const WIDGETS = ['status', 'news', 'rankings'] as const
type Widget = (typeof WIDGETS)[number]
const RANKINGS = ['base', 'job', 'zeny', 'pvp', 'mvp', 'guild'] as const
const HEIGHT: Record<Widget, number> = { status: 150, news: 420, rankings: 460 }

/** Builds the `<iframe>` code for another website and shows the widget the way that site will. */
export function WidgetSettings({ on }: { on: boolean }) {
  const { t, i18n } = useTranslation()
  const id = useId()
  const realms = useRealms()
  const [widget, setWidget] = useState<Widget>('status')
  const [realm, setRealm] = useState<string | null>(null)
  const [lang, setLang] = useState(i18n.language.startsWith('de') ? 'de' : 'en')
  const [appearance, setAppearance] = useState<'dark' | 'light'>('dark')
  const [ranking, setRanking] = useState<(typeof RANKINGS)[number]>('base')
  const [copied, setCopied] = useState(false)
  const pick = realm ?? realms.data?.[0]?.id ?? ''
  const params = new URLSearchParams({ realm: pick, lang, appearance })
  if (widget === 'rankings') params.set('type', ranking)
  const url = `${window.location.origin}/embed/${widget}?${params}`
  const code = `<iframe src="${url}" title="${t(`modules.widget.${widget}`)}" width="360" height="${HEIGHT[widget]}" style="border:0" loading="lazy"></iframe>`
  const field = (key: string, label: string, value: string, set: (v: string) => void, options: [string, string][]) => (
    <div className="grid gap-1.5">
      <Label htmlFor={`${id}-${key}`}>{label}</Label>
      <select id={`${id}-${key}`} className={selectClass} value={value} onChange={(e) => { set(e.target.value); setCopied(false) }}>
        {options.map(([v, l]) => <option key={v} value={v}>{l}</option>)}
      </select>
    </div>
  )
  return (
    <div className="grid gap-3 text-sm">
      <div className="flex flex-wrap gap-3">
        {field('widget', t('modules.widgetKind'), widget, (v) => setWidget(v as Widget), WIDGETS.map((w) => [w, t(`modules.widget.${w}`)]))}
        {widget === 'rankings' && field('ranking', t('modules.widgetRanking'), ranking, (v) => setRanking(v as (typeof RANKINGS)[number]), RANKINGS.map((r) => [r, t(`modules.widgetRankings.${r}`)]))}
        {field('realm', t('modules.launcherRealm'), pick, setRealm, (realms.data ?? []).map((r) => [r.id, r.name]))}
        {field('lang', t('modules.launcherLang'), lang, setLang, [['de', 'Deutsch'], ['en', 'English']])}
        {field('appearance', t('modules.widgetAppearance'), appearance, (v) => setAppearance(v as 'dark' | 'light'), [['dark', t('modules.widgetDark')], ['light', t('modules.widgetLight')]])}
      </div>
      <p className="text-muted-foreground">{t('modules.widgetsHow')}</p>
      <div className="flex items-start gap-2">
        <code className="min-w-0 flex-1 rounded bg-muted px-2 py-1.5 text-xs break-all">{code}</code>
        <Button variant="outline" size="sm" onClick={() => void navigator.clipboard.writeText(code).then(() => setCopied(true))}>
          {copied ? <Check /> : <Copy />} {copied ? t('donate.copied') : t('donate.copy')}
        </Button>
      </div>
      {on && pick && (
        <iframe key={url} src={url} title={t('modules.widgetPreview')} referrerPolicy="no-referrer" loading="lazy"
          style={{ height: HEIGHT[widget] }} className="w-full max-w-[360px] rounded-md" />
      )}
    </div>
  )
}
