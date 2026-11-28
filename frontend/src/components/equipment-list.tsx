import { useTranslation } from 'react-i18next'
import { ItemIcon } from '@/components/item-icon'
import type { Schemas } from '@/lib/session'

/** Equipment in the order of the game's equipment window, with icons, refine level, slots and cards. */
export function EquipmentList({ items }: { items: Schemas['EquipView'][] }) {
  const { t } = useTranslation()
  if (items.length === 0) return <p className="text-sm text-muted-foreground">{t('chars.noEquipment')}</p>
  return (
    <ul className="grid gap-3">
      {items.map((e, i) => (
        <li key={i} className="flex items-start gap-3">
          <ItemIcon id={e.item_id} className="mt-0.5" />
          <div className="grid min-w-0 gap-0.5">
            <span className="text-xs text-muted-foreground">{e.positions.map((p) => t(`chars.pos.${p}`)).join(' + ')}</span>
            <span className="font-medium">
              {e.refine > 0 && <span className="text-accent-ink tabular-nums">+{e.refine} </span>}
              {e.name}
              {e.slots > 0 && <span className="text-muted-foreground tabular-nums"> [{e.slots}]</span>}
            </span>
            {e.cards.length > 0 && (
              <ul className="flex flex-wrap gap-x-3 gap-y-1 text-xs text-muted-foreground">
                {e.cards.map((x, j) => (
                  <li key={j} className="flex items-center gap-1.5">
                    <ItemIcon id={x.item_id} />
                    {x.name}
                  </li>
                ))}
              </ul>
            )}
          </div>
        </li>
      ))}
    </ul>
  )
}
