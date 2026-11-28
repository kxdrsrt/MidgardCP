import { useTranslation } from 'react-i18next'
import { useDbFormat } from '@/lib/database'

/** Respawn time after death; with variance as a range ("1 h – 1 h 10 min"). */
export function Respawn({ delay, variance }: { delay: number; variance: number }) {
  const { t } = useTranslation()
  const f = useDbFormat()
  if (variance > 0) {
    return (
      <span title={t('db.respawnRange')}>
        {f.duration(delay)} – {f.duration(delay + variance)}
      </span>
    )
  }
  return <>{f.duration(delay)}</>
}
