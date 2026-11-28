import { useTranslation } from 'react-i18next'
import { Rank } from '@/components/public/pager'
import { RewardChip } from '@/lib/reward'
import type { Schemas } from '@/lib/session'

/** "1 → 5 × Old Card Album", "2–3 → 100 Event points". */
export function RewardList({ rewards }: { rewards: Schemas['RewardRangeView'][] }) {
  const { t } = useTranslation()
  if (rewards.length === 0) return <p className="text-sm text-muted-foreground">{t('seasons.noRewards')}</p>
  return (
    <ul className="grid gap-2 text-sm">
      {rewards.map((r) => (
        <li key={r.from} className="flex items-center gap-3">
          <span className="w-28 shrink-0 whitespace-nowrap tabular-nums text-muted-foreground">
            {r.from === r.to ? <>{t('seasons.place')} <Rank rank={r.from} /></> : t('seasons.places', { from: r.from, to: r.to })}
          </span>
          <RewardChip reward={r.reward} />
        </li>
      ))}
    </ul>
  )
}
