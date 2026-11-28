import { useTranslation } from 'react-i18next'
import { useFormat } from '@/lib/public'
import type { Schemas } from '@/lib/session'

export function AuditList({ entries }: { entries: Schemas['AuditView'][] }) {
  const { t } = useTranslation()
  const f = useFormat()
  if (entries.length === 0) return <p className="text-sm text-muted-foreground">{t('admin.noEntries')}</p>
  return (
    <ul className="grid gap-2 text-sm">
      {entries.map((a, i) => {
        const reason = (a.details as { reason?: string } | null)?.reason
        return (
          <li key={i} className="grid gap-0.5 border-b pb-2 last:border-0">
            <span className="font-medium">
              {a.action}
              {a.realm && <span className="text-muted-foreground"> · {a.realm}</span>}
              {a.target && <span className="font-mono text-xs text-muted-foreground"> · {a.target}</span>}
            </span>
            <span className="text-xs text-muted-foreground">
              {f.ago(a.at)} · {a.actor ?? '–'}
              {a.ip && ` · ${a.ip}`}
              {reason && ` · „${reason}“`}
            </span>
          </li>
        )
      })}
    </ul>
  )
}
