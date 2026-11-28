import { useQuery, useQueryClient } from '@tanstack/react-query'
import { Link, createFileRoute } from '@tanstack/react-router'
import { CircleCheck, FileArchive, FolderSync, ImageUp, LoaderCircle, Trash2, X } from 'lucide-react'
import { useDeferredValue, useEffect, useRef, useState } from 'react'
import { useTranslation } from 'react-i18next'
import { FormError } from '@/components/form'
import { ItemIcon, ItemPicture, MobPicture, useAssets } from '@/components/item-icon'
import { Badge } from '@/components/ui/badge'
import { Button } from '@/components/ui/button'
import { Card, CardContent, CardHeader, CardTitle } from '@/components/ui/card'
import { Input } from '@/components/ui/input'
import { Label } from '@/components/ui/label'
import { Segmented } from '@/components/ui/segmented'
import { selectClass } from '@/components/database/toolbar'
import { ApiError, api, del, post, upload, uploadWithProgress } from '@/lib/api'
import { useBytes } from '@/lib/content'
import { useDb } from '@/lib/database'
import { useRealm } from '@/lib/realm'
import type { Schemas } from '@/lib/session'

export const Route = createFileRoute('/admin/assets')({ component: ClientAssets })

type Job = Schemas['AssetJob']

/** Code pages of translated clients; UTF-8 is recognised by itself. */
const ENCODINGS = ['euc-kr', 'windows-1252', 'windows-1251'] as const

function useJob() {
  return useQuery({
    queryKey: ['asset-job'],
    queryFn: () => api<Job>('/admin/assets/import'),
    // Also while idle: an import may start by itself (assets.auto_import) or from another staff member.
    refetchInterval: (q) => (q.state.data?.state === 'running' ? 1000 : 15_000),
  })
}

function ClientAssets() {
  const { t } = useTranslation()
  return (
    <div className="grid gap-4">
      <h1 className="text-2xl font-semibold">{t('assets.title')}</h1>
      <p className="max-w-2xl text-sm text-muted-foreground">{t('assets.lead')}</p>
      <Stock />
      <ClientFolder />
      <Import />
      <CustomPictures />
    </div>
  )
}

function Stock() {
  const { t, i18n } = useTranslation()
  const m = useAssets().data
  const num = new Intl.NumberFormat(i18n.language)
  const at = m?.imported_at || (m?.item_icons || m?.mobs || m?.maps ? m.version : 0)
  const when = at ? new Intl.DateTimeFormat(i18n.language, { dateStyle: 'medium', timeStyle: 'short' }).format(at * 1000) : null
  const stats = [
    [t('assets.icons'), m?.item_icons],
    [t('assets.pictures'), m?.item_pictures],
    [t('assets.monsters'), m?.mobs],
    [t('assets.maps'), m?.maps],
  ] as const
  return (
    <Card>
      <CardHeader><CardTitle className="text-base">{t('assets.stock')}</CardTitle></CardHeader>
      <CardContent className="grid gap-3">
        <dl className="grid grid-cols-2 gap-3 sm:grid-cols-4">
          {stats.map(([label, n]) => (
            <div key={label} className="rounded-lg bg-muted/50 px-3 py-2.5">
              <dt className="text-xs text-muted-foreground">{label}</dt>
              <dd className="text-xl font-semibold tabular-nums tracking-tight">{num.format(n ?? 0)}</dd>
            </div>
          ))}
        </dl>
        <p className="text-xs text-muted-foreground">{when ? t('assets.importedAt', { when }) : t('assets.none')}</p>
      </CardContent>
    </Card>
  )
}

function Import() {
  const { t } = useTranslation()
  const qc = useQueryClient()
  const bytes = useBytes()
  const job = useJob().data
  const input = useRef<HTMLInputElement>(null)
  const abort = useRef<AbortController | null>(null)
  const [encoding, setEncoding] = useState<string>('euc-kr')
  const [progress, setProgress] = useState<number | null>(null)
  const [error, setError] = useState<unknown>(null)
  const running = job?.state === 'running'
  const client = useClientSource().data?.configured

  // A finished import brings a new manifest version: icons everywhere reload.
  const last = useRef(job?.state)
  useEffect(() => {
    if (last.current === 'running' && job?.state === 'done') {
      void qc.invalidateQueries({ queryKey: ['assets'] })
      void qc.invalidateQueries({ queryKey: ['asset-client'] })
    }
    last.current = job?.state
  }, [job?.state, qc])

  async function send(file: File) {
    setError(null)
    setProgress(0)
    abort.current = new AbortController()
    try {
      const j = await uploadWithProgress<Job>(
        `/admin/assets/import?encoding=${encodeURIComponent(encoding)}`,
        file,
        'application/zip',
        setProgress,
        abort.current.signal,
      )
      qc.setQueryData(['asset-job'], j)
    } catch (e) {
      if (!(e instanceof ApiError && e.code === 'aborted')) setError(e)
      void qc.invalidateQueries({ queryKey: ['asset-job'] })
    } finally {
      setProgress(null)
      abort.current = null
      if (input.current) input.current.value = ''
    }
  }

  return (
    <Card>
      <CardHeader><CardTitle className="text-base">{t('assets.import')}</CardTitle></CardHeader>
      <CardContent className="grid gap-4">
        <ol className="grid max-w-2xl list-decimal gap-2 pl-5 text-sm marker:text-muted-foreground">
          <li>
            {t('assets.step1')}
            <code className="mt-1.5 block overflow-x-auto rounded-md bg-muted px-3 py-2 text-xs whitespace-pre">
              midgardcp assets pack --client &lt;Client&gt; --out client-assets.zip \{'\n'}  --item-info System/iteminfo_import.lua --item-info System/itemInfo_kro.lub
            </code>
          </li>
          <li>{t('assets.step2')}</li>
          <li>{t('assets.step3')}</li>
        </ol>

        <div className="grid max-w-xs gap-1.5">
          <Label htmlFor="asset-encoding">{t('assets.encoding')}</Label>
          <select id="asset-encoding" className={selectClass} value={encoding} disabled={progress !== null || running} onChange={(e) => setEncoding(e.target.value)}>
            {ENCODINGS.map((e) => <option key={e} value={e}>{t(`assets.enc.${e}`)}</option>)}
          </select>
          <p className="text-xs text-muted-foreground">{t('assets.encodingHint')}</p>
        </div>

        <input ref={input} type="file" accept=".zip,application/zip" className="hidden" onChange={(e) => e.target.files?.[0] && send(e.target.files[0])} />
        <FormError error={error} />

        {progress !== null ? (
          <div className="grid gap-2">
            <div className="flex items-center justify-between gap-3 text-sm">
              <span>{t('assets.uploading', { percent: Math.round(progress * 100) })}</span>
              <Button variant="ghost" size="sm" onClick={() => abort.current?.abort()}>
                <X /> {t('common.cancel')}
              </Button>
            </div>
            <div role="progressbar" aria-label={t('assets.uploadProgress')} aria-valuemin={0} aria-valuemax={100} aria-valuenow={Math.round(progress * 100)} className="h-1.5 overflow-hidden rounded-full bg-muted">
              <div className="h-full origin-left rounded-full bg-primary transition-transform duration-200 ease-out motion-reduce:transition-none" style={{ transform: `scaleX(${progress})` }} />
            </div>
          </div>
        ) : (
          <Button className="justify-self-start" disabled={running} onClick={() => input.current?.click()}>
            <FileArchive /> {t('assets.upload')}
          </Button>
        )}

        {job && job.state !== 'idle' && job.source === 'upload' && progress === null && <JobStatus job={job} bytes={bytes} />}
        {client === false && <p className="max-w-2xl border-t pt-4 text-xs text-muted-foreground">{t('assets.clientHint')}</p>}
      </CardContent>
    </Card>
  )
}

function useClientSource() {
  return useQuery({ queryKey: ['asset-client'], queryFn: () => api<Schemas['ClientSource']>('/admin/assets/client') })
}

/** The client folder on the server (`assets.client_dir`): what it holds, whether it changed, import now. */
function ClientFolder() {
  const { t } = useTranslation()
  const qc = useQueryClient()
  const src = useClientSource().data
  const job = useJob().data
  const bytes = useBytes()
  const [error, setError] = useState<unknown>(null)
  const running = job?.state === 'running'
  if (!src?.configured) return null

  async function start() {
    setError(null)
    try {
      qc.setQueryData(['asset-job'], await post<Job>('/admin/assets/client/import'))
    } catch (e) {
      setError(e)
    }
  }

  const fromClient = job && job.state !== 'idle' && (job.source === 'client' || job.source === 'auto')
  return (
    <Card>
      <CardHeader><CardTitle className="text-base">{t('assets.client')}</CardTitle></CardHeader>
      <CardContent className="grid gap-4">
        <dl className="grid gap-x-6 gap-y-2 text-sm sm:grid-cols-[max-content_1fr]">
          <dt className="text-muted-foreground">{t('assets.clientDir')}</dt>
          <dd className="font-mono text-xs break-all sm:text-sm">{src.dir}</dd>
          <dt className="text-muted-foreground">{t('assets.archives')}</dt>
          <dd className="flex flex-wrap gap-1.5">
            {src.archives.length ? src.archives.map((a) => <Badge key={a} variant="secondary" className="font-mono">{a}</Badge>) : '–'}
          </dd>
          <dt className="text-muted-foreground">itemInfo</dt>
          <dd className="font-mono text-xs sm:text-sm">{src.item_info.length ? src.item_info.join(' → ') : t('assets.itemInfoAuto')}</dd>
          <dt className="text-muted-foreground">{t('assets.autoImport')}</dt>
          <dd>{src.auto_import ? t('assets.autoOn') : t('assets.autoOff')}</dd>
        </dl>
        {src.error ? (
          <p role="alert" className="text-sm text-destructive">{src.error}</p>
        ) : (
          <p className="flex items-center gap-2 text-sm">
            <span aria-hidden className={src.changed ? 'size-2 rounded-full bg-amber-500' : 'size-2 rounded-full bg-emerald-500'} />
            {src.changed ? t('assets.clientChanged') : t('assets.clientCurrent')}
          </p>
        )}
        <FormError error={error} />
        <Button className="justify-self-start" disabled={running || !!src.error} onClick={start}>
          <FolderSync /> {t('assets.clientImport')}
        </Button>
        {fromClient && <JobStatus job={job} bytes={bytes} />}
      </CardContent>
    </Card>
  )
}

function JobStatus({ job, bytes }: { job: Job; bytes: (n: number) => string }) {
  const { t, i18n } = useTranslation()
  const num = new Intl.NumberFormat(i18n.language)
  if (job.state === 'running') {
    return (
      <p role="status" className="flex items-center gap-2 text-sm">
        <LoaderCircle className="size-4 animate-spin motion-reduce:animate-none" aria-hidden />
        {t(`assets.running.${job.step ?? 'import'}`)}
        {job.size > 0 && <span className="text-muted-foreground">({bytes(job.size)})</span>}
      </p>
    )
  }
  if (job.state === 'failed') {
    return (
      <p role="alert" className="text-sm text-destructive">
        {t('assets.failed')}{job.error ? `: ${job.error}` : ''}
      </p>
    )
  }
  const s = job.summary
  const missing = job.client?.missing_archives ?? []
  return (
    <div role="status" className="grid gap-1 text-sm">
      <p className="flex items-center gap-2 font-medium">
        <CircleCheck className="size-4 text-emerald-600 dark:text-emerald-400" aria-hidden />
        {t(job.source === 'auto' ? 'assets.doneAuto' : 'assets.done', { seconds: num.format(Math.round(s?.seconds ?? 0)) })}
      </p>
      {missing.length > 0 && <p className="text-amber-700 dark:text-amber-400">{t('assets.missingArchives', { names: missing.join(', ') })}</p>}
      {!!job.client?.encrypted_entries && <p className="text-amber-700 dark:text-amber-400">{t('assets.encryptedEntries', { count: job.client.encrypted_entries })}</p>}
      {s && (
        <p className="text-muted-foreground">
          {t('assets.summary', {
            items: num.format(s.items),
            icons: num.format(s.icons),
            mobs: num.format(s.mobs),
            maps: num.format(s.maps),
            missing: num.format(s.missing_icons),
          })}
          {job.unzip && job.unzip.skipped > 0 && ` ${t('assets.skipped', { count: job.unzip.skipped })}`}
        </p>
      )}
    </div>
  )
}

type Kind = 'item' | 'collection' | 'mob'
/** Largest picture per kind, as the server checks it. */
const LIMITS: Record<Kind, string> = { item: '64×64', collection: '256×256', mob: '512×512' }

function Preview({ kind, id }: { kind: Kind; id: number }) {
  if (kind === 'item') return <ItemIcon id={id} scale={2} />
  if (kind === 'collection') return <ItemPicture id={id} className="h-[50px] w-[38px]" />
  return <MobPicture id={id} box={48} />
}

/** The item or monster name in the selected realm, to check the id before uploading. */
function useName(kind: Kind, id: number | null) {
  const realm = useRealm().realm
  const path = realm && id ? `/realms/${realm.id}/${kind === 'mob' ? 'monsters' : 'items'}/${id}` : null
  const q = useDb<{ name: string }>([kind === 'mob' ? 'monster' : 'item', realm?.id, String(id)], path)
  return q.isError ? null : q.data?.name
}

function CustomPictures() {
  const { t } = useTranslation()
  const qc = useQueryClient()
  const list = useQuery({ queryKey: ['custom-pictures'], queryFn: () => api<Schemas['CustomPicture'][]>('/admin/assets/custom') })
  const [kind, setKind] = useState<Kind>('item')
  const [raw, setRaw] = useState('')
  const id = /^[1-9][0-9]{0,9}$/.test(raw) ? Number(raw) : null
  const name = useName(kind, useDeferredValue(id))
  const input = useRef<HTMLInputElement>(null)
  const [busy, setBusy] = useState(false)
  const [error, setError] = useState<unknown>(null)

  async function refresh() {
    await Promise.all([qc.invalidateQueries({ queryKey: ['assets'] }), qc.invalidateQueries({ queryKey: ['custom-pictures'] })])
  }

  async function send(file: File) {
    if (!id) return
    setBusy(true)
    setError(null)
    try {
      await upload(`/admin/assets/custom/${kind}/${id}`, file, 'PUT')
      await refresh()
    } catch (e) {
      setError(e instanceof ApiError && e.status === 413 ? new ApiError(413, 'picture_too_large') : e)
    } finally {
      setBusy(false)
      if (input.current) input.current.value = ''
    }
  }

  async function remove(p: Schemas['CustomPicture']) {
    setError(null)
    try {
      await del(`/admin/assets/custom/${p.kind}/${p.id}`)
      await refresh()
    } catch (e) {
      setError(e)
    }
  }

  const kinds = [
    { value: 'item' as const, label: t('assets.kind.item') },
    { value: 'collection' as const, label: t('assets.kind.collection') },
    { value: 'mob' as const, label: t('assets.kind.mob') },
  ]
  return (
    <Card>
      <CardHeader><CardTitle className="text-base">{t('assets.custom')}</CardTitle></CardHeader>
      <CardContent className="grid gap-4">
        <p className="max-w-2xl text-sm text-muted-foreground">{t('assets.customLead')}</p>
        <Segmented value={kind} options={kinds} onChange={setKind} label={t('assets.kindLabel')} className="justify-self-start" />
        <div className="flex flex-wrap items-end gap-4">
          <div className="grid gap-1.5">
            <Label htmlFor="custom-id">{kind === 'mob' ? t('assets.mobId') : t('assets.itemId')}</Label>
            <Input id="custom-id" inputMode="numeric" autoComplete="off" className="w-36" value={raw} onChange={(e) => setRaw(e.target.value.trim())} placeholder={kind === 'mob' ? '20400' : '501'} />
          </div>
          <div className="flex min-h-11 items-center gap-3" aria-live="polite">
            {id && <Preview kind={kind} id={id} />}
            {id && <span className="text-sm">{name ?? <span className="text-muted-foreground">{t('assets.unknownId')}</span>}</span>}
          </div>
        </div>
        <p className="text-xs text-muted-foreground">{t('assets.customHint', { size: LIMITS[kind] })}</p>
        <input ref={input} type="file" accept="image/png,image/bmp,image/gif,image/webp,.bmp" className="hidden" onChange={(e) => e.target.files?.[0] && send(e.target.files[0])} />
        <FormError error={error} />
        <Button className="justify-self-start" disabled={!id || busy} onClick={() => input.current?.click()}>
          {busy ? <LoaderCircle className="animate-spin motion-reduce:animate-none" /> : <ImageUp />} {t('assets.customUpload')}
        </Button>

        {!!list.data?.length && (
          <div className="grid gap-2 border-t pt-4">
            <h3 className="text-sm font-medium">{t('assets.customList', { count: list.data.length })}</h3>
            <ul className="grid gap-1">
              {list.data.map((p) => <CustomRow key={`${p.kind}-${p.id}`} p={p} onRemove={() => remove(p)} />)}
            </ul>
          </div>
        )}
      </CardContent>
    </Card>
  )
}

function CustomRow({ p, onRemove }: { p: Schemas['CustomPicture']; onRemove: () => void }) {
  const { t, i18n } = useTranslation()
  const kind = p.kind as Kind
  const name = useName(kind, p.id)
  const when = p.updated_at ? new Intl.DateTimeFormat(i18n.language, { dateStyle: 'medium' }).format(new Date(p.updated_at)) : ''
  const label = `${name ?? '#' + p.id}`
  return (
    <li className="flex min-h-14 items-center gap-3 rounded-lg px-2 hover:bg-muted/50">
      <span className="grid w-12 shrink-0 place-items-center"><Preview kind={kind} id={p.id} /></span>
      <span className="grid min-w-0 flex-1">
        {kind === 'mob' ? (
          <Link to="/database/monsters/$id" params={{ id: String(p.id) }} className="truncate text-sm hover:underline">{label}</Link>
        ) : (
          <Link to="/database/items/$id" params={{ id: String(p.id) }} className="truncate text-sm hover:underline">{label}</Link>
        )}
        <span className="text-xs text-muted-foreground">{t(`assets.kind.${kind}`)} · #{p.id} · {when}</span>
      </span>
      <Button variant="ghost" size="icon" className="size-11 text-muted-foreground hover:text-destructive" aria-label={t('assets.customRemove', { name: label })} onClick={onRemove}>
        <Trash2 />
      </Button>
    </li>
  )
}
