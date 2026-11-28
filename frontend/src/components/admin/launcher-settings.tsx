import { Check, Copy } from 'lucide-react'
import { useId, useState } from 'react'
import { useTranslation } from 'react-i18next'
import { selectClass } from '@/components/database/toolbar'
import { Button } from '@/components/ui/button'
import { Label } from '@/components/ui/label'
import { useRealms } from '@/lib/session'

/**
 * The address to give OpenThorPatcher (`news_url`) and a preview framed the way the patcher frames it: sandboxed,
 * without same origin, so what works here works there.
 */
export function LauncherSettings({ on }: { on: boolean }) {
  const { t, i18n } = useTranslation()
  const id = useId()
  const realms = useRealms()
  const [realm, setRealm] = useState<string | null>(null)
  const [lang, setLang] = useState(i18n.language.startsWith('de') ? 'de' : 'en')
  const [copied, setCopied] = useState(false)
  const pick = realm ?? realms.data?.[0]?.id ?? ''
  const url = `${window.location.origin}/launcher?realm=${encodeURIComponent(pick)}&lang=${lang}`
  return (
    <div className="grid gap-3 text-sm">
      <div className="flex flex-wrap gap-3">
        <div className="grid gap-1.5">
          <Label htmlFor={`${id}-realm`}>{t('modules.launcherRealm')}</Label>
          <select id={`${id}-realm`} className={selectClass} value={pick} onChange={(e) => setRealm(e.target.value)}>
            {realms.data?.map((r) => <option key={r.id} value={r.id}>{r.name}</option>)}
          </select>
        </div>
        <div className="grid gap-1.5">
          <Label htmlFor={`${id}-lang`}>{t('modules.launcherLang')}</Label>
          <select id={`${id}-lang`} className={selectClass} value={lang} onChange={(e) => setLang(e.target.value)}>
            <option value="de">Deutsch</option>
            <option value="en">English</option>
          </select>
        </div>
      </div>
      <p className="text-muted-foreground">{t('modules.launcherHow')}</p>
      <div className="flex items-center gap-2">
        <code className="min-w-0 flex-1 truncate rounded bg-muted px-2 py-1.5 text-xs">{url}</code>
        <Button variant="outline" size="sm" onClick={() => void navigator.clipboard.writeText(url).then(() => setCopied(true))}>
          {copied ? <Check /> : <Copy />} {copied ? t('donate.copied') : t('donate.copy')}
        </Button>
      </div>
      {on && pick && (
        <iframe key={url} src={url} title={t('modules.launcherPreview')} sandbox="allow-scripts allow-popups" referrerPolicy="no-referrer"
          className="h-[420px] w-full max-w-[420px] rounded-md ring-1 ring-border" />
      )}
    </div>
  )
}
