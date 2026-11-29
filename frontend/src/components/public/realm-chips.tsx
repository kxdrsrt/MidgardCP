import { useTranslation } from 'react-i18next'
import { useFormat, useStatus } from '@/lib/public'
import { selectRealm, shortRealmName, useRealm } from '@/lib/realm'
import { useSiteName } from '@/lib/site'
import { cn } from '@/lib/utils'

const tone: Record<string, string> = {
  online: 'bg-success',
  degraded: 'bg-warning',
  offline: 'bg-destructive',
  unknown: 'bg-muted-foreground',
}

/**
 * Every realm in one small chip: its short name, one dot each for the login, char and map server (green = reachable) and
 * the players online. The chip of the realm the pages show is highlighted; clicking another one switches to it, so this
 * is also the realm switcher. With a single realm the chip is only a display.
 */
export function RealmChips({ className }: { className?: string }) {
  const { t } = useTranslation()
  const f = useFormat()
  const query = useStatus()
  const status = query.data ?? []
  const { realm, realms } = useRealm()
  const siteName = useSiteName()
  // While the status loads the row keeps its height, so the footer does not grow when the chips arrive.
  if (query.isPending) return <div className="h-10 w-28 shrink-0" aria-hidden />
  if (status.length === 0) return null
  const switchable = realms.length > 1
  return (
    <ul className={cn('flex shrink-0 items-center gap-1', className)} aria-label={t('status.title')}>
      {status.map((s) => {
        const name = realms.find((r) => r.id === s.id)?.name ?? s.name
        const short = shortRealmName(name, siteName)
        const servers = ['login', 'char', 'map'].map((k) => s.servers.find((x) => x.server === k))
        const label = `${name}: ${t(`status.state.${s.state}`)}, ${t('status.players')}: ${f.num(s.players)}`
        const active = switchable && realm?.id === s.id
        const body = (
          <>
            <span className="flex items-center gap-1.5">
              <span className="font-medium">{short}</span>
              <span className="flex gap-0.5" aria-hidden>
                {servers.map((x, i) => (
                  <span key={i} className={cn('size-1.5 rounded-full', x ? (x.up ? 'bg-success' : 'bg-destructive') : tone.unknown)} />
                ))}
              </span>
            </span>
            <span className="tabular-nums text-[0.7rem] leading-none text-muted-foreground">{f.num(s.players)}</span>
          </>
        )
        const cls = cn(
          'inline-flex h-10 shrink-0 flex-col items-center justify-center gap-0.5 rounded-xl border px-2.5 text-xs whitespace-nowrap outline-none transition-colors',
          active ? 'border-accent-ink/50 bg-accent/40' : 'border-transparent',
          switchable && 'hover:bg-accent/30 focus-visible:ring-[3px] focus-visible:ring-ring/50',
        )
        return (
          <li key={s.id}>
            {switchable ? (
              <button type="button" className={cls} title={label} aria-label={label} aria-pressed={active} onClick={() => selectRealm(s.id)}>
                {body}
              </button>
            ) : (
              <span className={cls} title={label} aria-label={label} role="img">
                {body}
              </span>
            )}
          </li>
        )
      })}
    </ul>
  )
}
