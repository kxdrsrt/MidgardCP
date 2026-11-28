import { Coins } from 'lucide-react'
import { useTranslation } from 'react-i18next'
import { ItemIcon } from '@/components/item-icon'
import type { Schemas } from '@/lib/session'

type Reward = Schemas['RewardView']

/** "10 × Red Potion", "5 Event points". */
export function useRewardLabel() {
  const { t, i18n } = useTranslation()
  const n = new Intl.NumberFormat(i18n.language)
  return (r: Reward) =>
    r.kind === 'points'
      ? t('attendance.points', { amount: n.format(r.amount), currency: t(`currency.${r.currency}`) })
      : `${r.amount > 1 ? `${n.format(r.amount)} × ` : ''}${r.name ?? `#${r.nameid}`}`
}

/** A reward with its item icon (or a coin for points). */
export function RewardChip({ reward }: { reward: Reward }) {
  const label = useRewardLabel()
  return (
    <span className="inline-flex min-w-0 items-center gap-1.5">
      {reward.kind === 'item' && reward.nameid ? (
        <ItemIcon id={reward.nameid} />
      ) : (
        <Coins className="size-4 shrink-0 text-accent-ink" aria-hidden="true" />
      )}
      <span className="truncate">{label(reward)}</span>
    </span>
  )
}
