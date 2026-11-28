import { Link } from '@tanstack/react-router'
import { useTranslation } from 'react-i18next'
import { ItemIcon } from '@/components/item-icon'
import { Badge } from '@/components/ui/badge'
import type { Schemas } from '@/lib/session'
import { cn } from '@/lib/utils'

type Entry = Schemas['InboxItemView']

export const WAITING = ['pending', 'delivering', 'in_game', 'needs_review']

export function itemLabel(e: Entry) {
  return `${e.refine ? `+${e.refine} ` : ''}${e.name ?? `#${e.nameid}`}`
}

export function InboxRow({ e, quiet, action }: { e: Entry; quiet?: boolean; action?: React.ReactNode }) {
  const { t, i18n } = useTranslation()
  const date = new Intl.DateTimeFormat(i18n.language, { dateStyle: 'medium' }).format(new Date(e.created_at))
  // Staff entries carry their reason; others say where they came from.
  const origin = e.note ?? (e.source === 'staff' ? '' : t(`inbox.source.${e.source}`, { defaultValue: '' }))
  return (
    <li className={cn('flex min-h-14 items-center gap-3 rounded-lg px-3 py-2', quiet ? 'text-sm' : 'bg-card ring-1 ring-border')}>
      <ItemIcon id={e.nameid} scale={quiet ? 1 : 2} />
      <div className="grid min-w-0 flex-1">
        <span className="truncate font-medium">
          {e.amount > 1 && <span className="tabular-nums">{e.amount} × </span>}
          <Link to="/database/items/$id" params={{ id: String(e.nameid) }} className="hover:underline">{itemLabel(e)}</Link>
        </span>
        <span className="truncate text-xs text-muted-foreground">
          {origin ? `${origin} · ` : ''}{date}
        </span>
      </div>
      <Badge variant={e.state === 'needs_review' ? 'destructive' : 'secondary'} className="shrink-0">{t(`inbox.state.${e.state}`)}</Badge>
      {action}
    </li>
  )
}
