import { ChevronLeft, ChevronRight } from 'lucide-react'
import { useTranslation } from 'react-i18next'
import { Button } from '@/components/ui/button'

export const PAGE = 50

export function Pager({ offset, total, onChange, size = PAGE }: { offset: number; total: number; onChange: (offset: number) => void; size?: number }) {
  const { t } = useTranslation()
  if (total <= size) return null
  return (
    <nav className="flex items-center justify-between text-sm text-muted-foreground" aria-label={t('common.pages')}>
      <span className="tabular-nums">
        {offset + 1}–{Math.min(offset + size, total)} / {total}
      </span>
      <div className="flex gap-2">
        <Button variant="outline" size="sm" disabled={offset === 0} onClick={() => onChange(Math.max(0, offset - size))}>
          <ChevronLeft /> {t('common.prev')}
        </Button>
        <Button variant="outline" size="sm" disabled={offset + size >= total} onClick={() => onChange(offset + size)}>
          {t('common.next')} <ChevronRight />
        </Button>
      </div>
    </nav>
  )
}

/** Gold, silver and bronze for the first three places. */
export function Rank({ rank }: { rank: number }) {
  const color = rank === 1 ? 'text-rank-gold' : rank === 2 ? 'text-rank-silver' : rank === 3 ? 'text-rank-bronze' : 'text-muted-foreground'
  return <span className={`font-semibold tabular-nums ${color}`}>{rank}</span>
}

export const th = 'px-4 py-3 text-left font-medium'
export const td = 'px-4 py-2.5'
