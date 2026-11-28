import { useId } from 'react'
import { useTranslation } from 'react-i18next'
import { selectClass } from '@/components/database/toolbar'
import { ItemIcon } from '@/components/item-icon'
import { Input } from '@/components/ui/input'
import { Segmented } from '@/components/ui/segmented'
import { useDb } from '@/lib/database'
import { useRealm } from '@/lib/realm'
import type { Schemas } from '@/lib/session'
import { cn } from '@/lib/utils'

type RewardBody = Schemas['RewardBody']

export const CURRENCIES = ['event_points', 'vote_points', 'credits'] as const

/** Item (ID with icon and name) or points (currency), and the amount; columns line up from row to row. */
export function RewardFields({ value, onChange, points = 'event_points' }: { value: RewardBody; onChange: (r: RewardBody) => void; points?: (typeof CURRENCIES)[number] }) {
  const { t } = useTranslation()
  const id = useId()
  return (
    <>
      <Segmented
        label={t('attendance.kind')}
        value={value.kind === 'points' ? 'points' : 'item'}
        options={[{ value: 'item', label: t('attendance.kindItem') }, { value: 'points', label: t('attendance.kindPoints') }] as const}
        onChange={(k) =>
          onChange(k === 'item'
            ? { kind: 'item', nameid: 501, amount: 1, currency: null }
            : { kind: 'points', nameid: null, amount: 10, currency: points })
        }
      />
      {value.kind === 'item' ? (
        <>
          <Input aria-label={t('admin.giftItem')} inputMode="numeric" className="w-24" value={value.nameid ?? ''}
            onChange={(e) => onChange({ ...value, nameid: /^\d{1,10}$/.test(e.target.value) ? Number(e.target.value) : null })} />
          <ItemPreview nameid={value.nameid ?? null} />
        </>
      ) : (
        <select id={`${id}-cur`} aria-label={t('attendance.currency')} className={cn(selectClass, 'w-[calc(6rem+11rem+0.75rem)]')} value={value.currency ?? points}
          onChange={(e) => onChange({ ...value, currency: e.target.value })}>
          {CURRENCIES.map((c) => <option key={c} value={c}>{t(`currency.${c}`)}</option>)}
        </select>
      )}
      <Input aria-label={t('admin.giftAmount')} type="number" min={1} className="w-24" value={value.amount}
        onChange={(e) => onChange({ ...value, amount: Number(e.target.value) })} />
    </>
  )
}

export function ItemPreview({ nameid }: { nameid: number | null }) {
  const { t } = useTranslation()
  const realm = useRealm().realm
  const item = useDb<{ name: string }>(['item', realm?.id, String(nameid)], realm && nameid ? `/realms/${realm.id}/items/${nameid}` : null)
  return (
    <span className="flex w-44 min-w-0 items-center gap-2 text-sm" aria-live="polite">
      {nameid && (
        <>
          <ItemIcon id={nameid} />
          <span className="truncate">{item.isError ? <span className="text-muted-foreground">{t('assets.unknownId')}</span> : item.data?.name}</span>
        </>
      )}
    </span>
  )
}
