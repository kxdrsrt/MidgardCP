import { useTranslation } from 'react-i18next'
import { cn } from '@/lib/utils'

/**
 * Placeholder while data loads (HIG loading.md: show something as soon as possible): grey rows in the shape of
 * the content, announced once to screen readers. Appears after a short delay so fast loads don't flash.
 */
export function Loading({ rows = 5, className }: { rows?: number; className?: string }) {
  const { t } = useTranslation()
  return (
    <div role="status" aria-busy="true" className={cn('placeholder-delay grid gap-3 p-4', className)}>
      <span className="sr-only">{t('common.loading')}</span>
      {Array.from({ length: rows }, (_, i) => (
        <div key={i} aria-hidden className="flex items-center gap-3">
          <div className="h-3.5 w-6 rounded bg-muted" />
          <div className="h-3.5 rounded bg-muted" style={{ width: `${55 - ((i * 17) % 30)}%` }} />
          <div className="ml-auto h-3.5 w-14 rounded bg-muted" />
        </div>
      ))}
    </div>
  )
}
