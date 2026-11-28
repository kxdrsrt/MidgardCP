import { useQuery, useQueryClient } from '@tanstack/react-query'
import { createFileRoute } from '@tanstack/react-router'
import { CircleAlert, CircleCheck, Download, ImageUp, RotateCcw, Save, Trash2, Type, Upload } from 'lucide-react'
import { type CSSProperties, useMemo, useRef, useState } from 'react'
import { useTranslation } from 'react-i18next'
import { selectClass } from '@/components/database/toolbar'
import { FormError, Notice } from '@/components/form'
import { Loading } from '@/components/loading'
import { Badge } from '@/components/ui/badge'
import { Button } from '@/components/ui/button'
import { Card, CardContent, CardHeader, CardTitle } from '@/components/ui/card'
import { Input } from '@/components/ui/input'
import { Label } from '@/components/ui/label'
import { Segmented } from '@/components/ui/segmented'
import { ApiError, api, del, upload } from '@/lib/api'
import { CONTRAST_CHECKS, contrast, parseColor, toHex } from '@/lib/color'
import type { Schemas } from '@/lib/session'
import { cn } from '@/lib/utils'

export const Route = createFileRoute('/admin/theme')({ component: ThemePage })

type Admin = Schemas['ThemeAdmin']
/** The editor's draft: like the API body, with both override maps always present. */
type Body = Omit<Schemas['ThemeBody'], 'dark' | 'light'> & { dark: Record<string, string>; light: Record<string, string> }
type Preset = Schemas['Preset']
type Mode = 'dark' | 'light'

/** Token groups as the editor shows them (all tokens of the server's list, in this order). */
const GROUPS: [string, string[]][] = [
  ['surfaces', ['bg-canvas', 'bg-surface', 'bg-surface-raised']],
  ['text', ['text-primary', 'text-secondary', 'text-muted', 'text-on-accent']],
  ['accent', ['accent-primary', 'accent-primary-hover', 'accent-ink', 'accent-secondary', 'ring-color']],
  ['status', ['success', 'warning', 'danger', 'info']],
  ['lines', ['border-subtle', 'border-strong']],
  ['ranks', ['rank-gold', 'rank-silver', 'rank-bronze']],
]

/** The values a mode shows: preset (light falls back to dark), then the overrides. */
function resolved(preset: Preset | undefined, body: Body, mode: Mode): Record<string, string> {
  if (!preset) return {}
  return mode === 'dark'
    ? { ...preset.dark, ...body.dark }
    : { ...preset.dark, ...preset.light, ...body.light }
}

function ThemePage() {
  const q = useQuery({ queryKey: ['admin-theme'], queryFn: () => api<Admin>('/admin/theme') })
  if (!q.data) return <Loading rows={8} />
  return <Editor admin={q.data} />
}

/** Loads the saved theme without a page reload. */
function reloadStylesheet() {
  const link = document.querySelector<HTMLLinkElement>('link[href^="/theme.css"]')
  if (link) link.href = `/theme.css?v=${Date.now()}`
}

function Editor({ admin }: { admin: Admin }) {
  const { t } = useTranslation()
  const qc = useQueryClient()
  const [body, setBody] = useState<Body>({ ...admin.current, dark: { ...admin.current.dark }, light: { ...admin.current.light } })
  const [mode, setMode] = useState<Mode>(() => (document.documentElement.classList.contains('light') ? 'light' : 'dark'))
  const [msg, setMsg] = useState('')
  const [error, setError] = useState<unknown>(null)
  const importInput = useRef<HTMLInputElement>(null)
  const preset = admin.presets.find((p) => p.id === body.preset) ?? admin.presets[0]
  const values = { dark: resolved(preset, body, 'dark'), light: resolved(preset, body, 'light') }
  const overrides = Object.keys(body.dark).length + Object.keys(body.light).length
  const fontStack = (id: string | null | undefined) => admin.fonts.find((f) => f.id === id)?.stack
  const tracking = admin.fonts.find((f) => f.id === (body.font_heading ?? preset?.font_heading))?.tracking
  const heading = body.font_heading ?? preset?.font_heading
  const bodyFont = body.font_body ?? preset?.font_body
  const radius = body.radius ?? preset?.radius ?? '0.625rem'

  function set(p: Partial<Body>) {
    setMsg('')
    setBody((b) => ({ ...b, ...p }))
  }

  function setToken(token: string, value: string | null) {
    setMsg('')
    setBody((b) => {
      const m = { ...b[mode] }
      if (value === null) delete m[token]
      else m[token] = value
      return { ...b, [mode]: m }
    })
  }

  async function save() {
    setError(null)
    setMsg('')
    try {
      await api('/admin/theme', { method: 'PUT', body })
      reloadStylesheet()
      setMsg(t('admin.saved'))
      await qc.invalidateQueries({ queryKey: ['admin-theme'] })
    } catch (e) {
      setError(e)
    }
  }

  /** The effective theme as a preset file (for `<data_dir>/themes/` or another server). */
  function exportJson() {
    if (!preset) return
    const out = {
      id: 'custom',
      name: `${preset.name} (custom)`,
      description: preset.description,
      radius,
      font_heading: heading,
      font_body: bodyFont,
      dark: values.dark,
      light: values.light,
    }
    const url = URL.createObjectURL(new Blob([JSON.stringify(out, null, 2) + '\n'], { type: 'application/json' }))
    const a = document.createElement('a')
    a.href = url
    a.download = 'theme.json'
    a.click()
    URL.revokeObjectURL(url)
  }

  /** A preset file: known id → that preset; otherwise its colours as overrides of the current preset. */
  async function importJson(file: File) {
    setError(null)
    try {
      const p = JSON.parse(await file.text()) as Partial<Preset>
      const known = admin.presets.find((x) => x.id === p.id)
      if (known) {
        set({ preset: known.id, dark: {}, light: {}, radius: null, font_heading: null, font_body: null })
        return
      }
      const pick = (m: Record<string, string> | undefined) =>
        Object.fromEntries(Object.entries(m ?? {}).filter(([k, v]) => admin.tokens.includes(k) && typeof v === 'string' && parseColor(v)))
      set({
        dark: pick(p.dark),
        light: pick(p.light),
        radius: typeof p.radius === 'string' ? p.radius : null,
        font_heading: admin.fonts.some((f) => f.id === p.font_heading) ? p.font_heading : null,
        font_body: admin.fonts.some((f) => f.id === p.font_body) ? p.font_body : null,
      })
    } catch {
      setError(new ApiError(0, 'theme_import_invalid'))
    } finally {
      if (importInput.current) importInput.current.value = ''
    }
  }

  return (
    <div className="grid gap-4">
      <h1 className="text-2xl font-semibold">{t('theme.title')}</h1>
      <p className="max-w-2xl text-sm text-muted-foreground">{t('theme.lead')}</p>

      <Card>
        <CardHeader><CardTitle className="text-base">{t('theme.presets')}</CardTitle></CardHeader>
        <CardContent>
          <div role="radiogroup" aria-label={t('theme.presets')} className="grid gap-3 sm:grid-cols-2 lg:grid-cols-3">
            {admin.presets.map((p) => (
              <PresetCard key={p.id} preset={p} selected={p.id === body.preset} onSelect={() => set({ preset: p.id, dark: {}, light: {}, radius: null, font_heading: null, font_body: null })} />
            ))}
          </div>
          <p className="mt-3 text-xs text-muted-foreground">{t('theme.presetsHint')}</p>
        </CardContent>
      </Card>

      <div className="grid gap-4 lg:grid-cols-[minmax(0,1fr)_minmax(0,1fr)]">
        <Card>
          <CardHeader><CardTitle className="text-base">{t('theme.colours')}</CardTitle></CardHeader>
          <CardContent className="grid gap-4">
            <Segmented value={mode} onChange={setMode} label={t('theme.appearance')} options={[{ value: 'dark', label: t('theme.dark') }, { value: 'light', label: t('theme.light') }]} className="justify-self-start" />
            {GROUPS.map(([group, tokens]) => (
              <fieldset key={group} className="grid gap-1">
                <legend className="mb-1 text-xs font-medium text-muted-foreground">{t(`theme.group.${group}`)}</legend>
                {tokens.filter((tk) => admin.tokens.includes(tk)).map((tk) => (
                  <TokenRow key={tk} token={tk} value={values[mode][tk] ?? ''} overridden={tk in body[mode]} onChange={(v) => setToken(tk, v)} />
                ))}
              </fieldset>
            ))}
          </CardContent>
        </Card>

        <div className="grid content-start gap-4">
          <Card>
            <CardHeader><CardTitle className="text-base">{t('theme.preview')}</CardTitle></CardHeader>
            <CardContent className="grid gap-3 sm:grid-cols-2 lg:grid-cols-1 xl:grid-cols-2">
              <Preview mode="dark" values={values.dark} radius={radius} tracking={tracking} heading={fontStack(heading)} body={fontStack(bodyFont)} label={t('theme.dark')} />
              <Preview mode="light" values={values.light} radius={radius} tracking={tracking} heading={fontStack(heading)} body={fontStack(bodyFont)} label={t('theme.light')} />
            </CardContent>
          </Card>
          <Contrast values={values[mode]} />
          <Card>
            <CardHeader><CardTitle className="text-base">{t('theme.shapeAndType')}</CardTitle></CardHeader>
            <CardContent className="grid gap-4">
              <div className="grid gap-1.5">
                <Label htmlFor="theme-radius">{t('theme.radius', { value: radius })}</Label>
                <input id="theme-radius" type="range" min={0} max={1.25} step={0.125} value={parseFloat(radius) / (radius.endsWith('px') ? 16 : 1)} onChange={(e) => set({ radius: `${e.target.value}rem` })} className="h-11 w-full accent-[var(--accent-primary)]" />
              </div>
              <div className="grid gap-4 sm:grid-cols-2">
                <FontSelect id="theme-heading" label={t('theme.fontHeading')} value={heading ?? 'system'} fonts={admin.fonts} onChange={(v) => set({ font_heading: v })} />
                <FontSelect id="theme-body" label={t('theme.fontBody')} value={bodyFont ?? 'system'} fonts={admin.fonts} onChange={(v) => set({ font_body: v })} />
              </div>
            </CardContent>
          </Card>
        </div>
      </div>

      <FormError error={error} />
      {msg && <Notice>{msg}</Notice>}
      <div className="flex flex-wrap gap-2">
        <Button onClick={save}><Save /> {t('common.save')}</Button>
        <Button variant="outline" disabled={!overrides && body.radius == null && body.font_heading == null && body.font_body == null} onClick={() => set({ dark: {}, light: {}, radius: null, font_heading: null, font_body: null })}>
          <RotateCcw /> {t('theme.reset')}
        </Button>
        <Button variant="outline" onClick={exportJson}><Download /> {t('theme.export')}</Button>
        <Button variant="outline" onClick={() => importInput.current?.click()}><Upload /> {t('theme.import')}</Button>
        <input ref={importInput} type="file" accept="application/json,.json" className="hidden" onChange={(e) => e.target.files?.[0] && importJson(e.target.files[0])} />
      </div>

      <Uploads admin={admin} />
    </div>
  )
}

function PresetCard({ preset, selected, onSelect }: { preset: Preset; selected: boolean; onSelect: () => void }) {
  const { t } = useTranslation()
  const sw = ['bg-canvas', 'bg-surface', 'accent-primary', 'accent-secondary', 'text-primary']
  return (
    <button type="button" role="radio" aria-checked={selected} onClick={onSelect}
      className={cn('grid gap-2 rounded-lg border p-3 text-left transition-colors hover:bg-muted/50 focus-visible:ring-[3px] focus-visible:ring-ring/50 focus-visible:outline-none',
        selected ? 'border-primary ring-1 ring-primary' : 'border-border')}>
      <span className="flex gap-1" aria-hidden>
        {(['dark', 'light'] as const).map((m) => (
          <span key={m} className="flex overflow-hidden rounded-md ring-1 ring-border">
            {sw.map((k) => <span key={k} className="size-5" style={{ background: (m === 'dark' ? preset.dark : { ...preset.dark, ...preset.light })[k] }} />)}
          </span>
        ))}
      </span>
      <span className="flex items-center gap-2 font-medium">
        {preset.name}
        {!preset.built_in && <Badge variant="outline">{t('theme.own')}</Badge>}
      </span>
      {preset.description && <span className="text-xs text-muted-foreground">{preset.description}</span>}
    </button>
  )
}

function TokenRow({ token, value, overridden, onChange }: { token: string; value: string; overridden: boolean; onChange: (v: string | null) => void }) {
  const { t } = useTranslation()
  const rgb = parseColor(value)
  const id = `token-${token}`
  return (
    <div className="flex min-h-11 items-center gap-3">
      <input id={id} type="color" value={rgb ? toHex(rgb) : '#000000'} onChange={(e) => onChange(e.target.value)}
        className="h-9 w-11 shrink-0 cursor-pointer rounded-md border border-input bg-transparent p-0.5" />
      <label htmlFor={id} className="grid min-w-0 flex-1 cursor-pointer">
        <span className="truncate text-sm">{t(`theme.token.${token}`)}</span>
        <span className="truncate font-mono text-xs text-muted-foreground">--{token}: {value}</span>
      </label>
      {overridden && (
        <Button variant="ghost" size="icon" className="size-11 text-muted-foreground" aria-label={t('theme.resetToken', { name: t(`theme.token.${token}`) })} onClick={() => onChange(null)}>
          <RotateCcw />
        </Button>
      )}
    </div>
  )
}

/** Sample UI with the edited tokens (scoped: `.theme-scope` recomputes the component colours inside). */
function Preview({ mode, values, radius, tracking, heading, body, label }: { mode: Mode; values: Record<string, string>; radius: string; tracking?: string; heading?: string; body?: string; label: string }) {
  const { t } = useTranslation()
  const style = {
    ...Object.fromEntries(Object.entries(values).map(([k, v]) => [`--${k}`, v])),
    '--radius': radius,
    '--heading-tracking': tracking ?? '0em',
    ...(heading ? { '--font-heading': heading } : {}),
    ...(body ? { '--font-body': body, fontFamily: body } : {}),
  } as CSSProperties
  return (
    <figure className={`theme-scope ${mode} grid gap-3 rounded-[var(--radius)] p-4 ring-1 ring-border`} style={{ ...style, background: values['bg-canvas'], color: values['text-primary'] }}>
      <figcaption className="text-xs" style={{ color: values['text-muted'] }}>{label}</figcaption>
      <div className="grid gap-2 rounded-[var(--radius)] p-3" style={{ background: values['bg-surface'], border: `1px solid ${values['border-subtle']}` }}>
        <p className="text-lg font-semibold" style={{ fontFamily: 'var(--font-heading)', letterSpacing: 'calc(-0.012em + var(--heading-tracking))' }}>{t('theme.sample.title')}</p>
        <p className="text-sm" style={{ color: values['text-secondary'] }}>{t('theme.sample.text')}</p>
        <p className="text-xs" style={{ color: values['text-muted'] }}>{t('theme.sample.muted')}</p>
        <p className="text-sm">
          <a href="#preview" onClick={(e) => e.preventDefault()} className="underline underline-offset-4" style={{ color: values['accent-ink'] }}>{t('theme.sample.link')}</a>
          {' · '}
          <span style={{ color: values['rank-gold'] }}>#1</span> <span style={{ color: values['rank-silver'] }}>#2</span> <span style={{ color: values['rank-bronze'] }}>#3</span>
        </p>
        <Input readOnly value={t('theme.sample.input')} aria-label={t('theme.sample.input')} />
        <div className="flex flex-wrap gap-2">
          <Button size="sm" type="button"><Save /> {t('common.save')}</Button>
          <Button size="sm" type="button" variant="outline">{t('common.cancel')}</Button>
          <Badge variant="destructive">{t('theme.sample.banned')}</Badge>
        </div>
      </div>
    </figure>
  )
}

function Contrast({ values }: { values: Record<string, string> }) {
  const { t, i18n } = useTranslation()
  const num = useMemo(() => new Intl.NumberFormat(i18n.language, { maximumFractionDigits: 1, minimumFractionDigits: 1 }), [i18n.language])
  const rows = CONTRAST_CHECKS.map(([fg, bg, min]) => ({ fg, bg, min, ratio: contrast(values[fg] ?? '', values[bg] ?? '') }))
  const failed = rows.filter((r) => r.ratio !== null && r.ratio < r.min).length
  return (
    <Card>
      <CardHeader><CardTitle className="text-base">{t('theme.contrast')}</CardTitle></CardHeader>
      <CardContent className="grid gap-2">
        <p className={cn('flex items-center gap-2 text-sm', failed ? 'text-amber-700 dark:text-amber-400' : '')}>
          {failed ? <CircleAlert className="size-4" aria-hidden /> : <CircleCheck className="size-4 text-emerald-600 dark:text-emerald-400" aria-hidden />}
          {failed ? t('theme.contrastFailed', { count: failed }) : t('theme.contrastOk')}
        </p>
        <ul className="grid gap-1 text-sm">
          {rows.map((r) => {
            const bad = r.ratio !== null && r.ratio < r.min
            return (
              <li key={`${r.fg}-${r.bg}`} className="flex items-center justify-between gap-3">
                <span className="min-w-0 truncate">{t(`theme.token.${r.fg}`)} / {t(`theme.token.${r.bg}`)}</span>
                <span className={cn('shrink-0 tabular-nums', bad ? 'font-medium text-amber-700 dark:text-amber-400' : 'text-muted-foreground')}>
                  {r.ratio === null ? '–' : `${num.format(r.ratio)} : 1`} {bad && <span className="sr-only">{t('theme.belowMin', { min: r.min })}</span>}
                  {bad && <span aria-hidden> &lt; {r.min}</span>}
                </span>
              </li>
            )
          })}
        </ul>
      </CardContent>
    </Card>
  )
}

function FontSelect({ id, label, value, fonts, onChange }: { id: string; label: string; value: string; fonts: Schemas['FontChoice'][]; onChange: (v: string) => void }) {
  const { t } = useTranslation()
  return (
    <div className="grid gap-1.5">
      <Label htmlFor={id}>{label}</Label>
      <select id={id} className={cn(selectClass, 'w-full min-w-0')} value={value} onChange={(e) => onChange(e.target.value)}>
        {fonts.map((f) => <option key={f.id} value={f.id} style={{ fontFamily: f.stack }}>{t(`theme.font.${f.id}`)}</option>)}
      </select>
    </div>
  )
}

/** Logo (header + tab icon) and heading font: stored right away, independent of Save. */
function Uploads({ admin }: { admin: Admin }) {
  const { t } = useTranslation()
  const qc = useQueryClient()
  const logoInput = useRef<HTMLInputElement>(null)
  const fontInput = useRef<HTMLInputElement>(null)
  const [busy, setBusy] = useState(false)
  const [error, setError] = useState<unknown>(null)

  async function run(f: () => Promise<unknown>) {
    setBusy(true)
    setError(null)
    try {
      await f()
      reloadStylesheet()
      await Promise.all([qc.invalidateQueries({ queryKey: ['admin-theme'] }), qc.invalidateQueries({ queryKey: ['site'] })])
    } catch (e) {
      setError(e)
    } finally {
      setBusy(false)
      for (const i of [logoInput.current, fontInput.current]) if (i) i.value = ''
    }
  }

  return (
    <Card>
      <CardHeader><CardTitle className="text-base">{t('theme.brand')}</CardTitle></CardHeader>
      <CardContent className="grid gap-5 sm:grid-cols-2">
        <div className="grid content-start gap-3">
          <p className="text-sm font-medium">{t('theme.logo')}</p>
          <div className="grid size-20 place-items-center rounded-lg bg-muted/50 ring-1 ring-border">
            <img src={admin.logo_url ?? '/favicon.svg'} alt="" className="max-h-16 max-w-16 object-contain" />
          </div>
          <p className="text-xs text-muted-foreground">{t('theme.logoHint')}</p>
          <input ref={logoInput} type="file" accept="image/png,image/jpeg,image/webp,image/gif" className="hidden" onChange={(e) => e.target.files?.[0] && run(() => upload('/admin/theme/logo', e.target.files![0]))} />
          <div className="flex flex-wrap gap-2">
            <Button variant="outline" disabled={busy} onClick={() => logoInput.current?.click()}><ImageUp /> {admin.logo_url ? t('theme.replaceLogo') : t('theme.uploadLogo')}</Button>
            {admin.logo_url && <Button variant="ghost" className="text-destructive" disabled={busy} onClick={() => run(() => del('/admin/theme/logo'))}><Trash2 /> {t('theme.removeLogo')}</Button>}
          </div>
        </div>
        <div className="grid content-start gap-3">
          <p className="text-sm font-medium">{t('theme.headingFont')}</p>
          <p className="text-2xl font-semibold tracking-tight" style={{ fontFamily: 'var(--font-heading)' }}>{t('theme.fontSample')}</p>
          <p className="text-xs text-muted-foreground">{admin.font_url ? t('theme.fontHint') : `${t('theme.noFont')} ${t('theme.fontHint')}`}</p>
          <input ref={fontInput} type="file" accept=".woff2,font/woff2" className="hidden" onChange={(e) => e.target.files?.[0] && run(() => upload('/admin/theme/font', e.target.files![0]))} />
          <div className="flex flex-wrap gap-2">
            <Button variant="outline" disabled={busy} onClick={() => fontInput.current?.click()}><Type /> {admin.font_url ? t('theme.replaceFont') : t('theme.uploadFont')}</Button>
            {admin.font_url && <Button variant="ghost" className="text-destructive" disabled={busy} onClick={() => run(() => del('/admin/theme/font'))}><Trash2 /> {t('theme.removeFont')}</Button>}
          </div>
        </div>
        <div className="sm:col-span-2"><FormError error={error} /></div>
      </CardContent>
    </Card>
  )
}
