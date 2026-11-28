import { keepPreviousData, useQuery } from '@tanstack/react-query'
import { useTranslation } from 'react-i18next'
import { api } from '@/lib/api'

/** The realm's item and monster data changes only with a server update; no polling. */
export function useDb<T>(key: unknown[], path: string | null) {
  return useQuery({
    queryKey: ['db', ...key],
    queryFn: () => api<T>(path!),
    enabled: path !== null,
    placeholderData: keepPreviousData,
    staleTime: 5 * 60_000,
  })
}

export function useDbFormat() {
  const { i18n } = useTranslation()
  const pct = new Intl.NumberFormat(i18n.language, { style: 'percent', maximumFractionDigits: 2 })
  const fine = new Intl.NumberFormat(i18n.language, { style: 'percent', maximumSignificantDigits: 3 })
  const num = new Intl.NumberFormat(i18n.language)
  const dec = new Intl.NumberFormat(i18n.language, { maximumFractionDigits: 1 })
  return {
    /** Drop chance in 1/10000 → "0.01 %". */
    rate: (r: number) => pct.format(r / 10000),
    /** Chance as a fraction (item groups): small chances keep their first significant digits. */
    share: (x: number) => fine.format(x),
    /** Item weight is stored in tenths. */
    weight: (w: number) => dec.format(w / 10),
    num: (n: number) => num.format(n),
    /** Respawn delays: "5 s", "12 min", "2 h", "1 h 30 min". */
    duration: (ms: number) => {
      const s = Math.round(ms / 1000)
      if (s < 60) return `${s} s`
      const m = Math.round(s / 60)
      if (m < 60) return `${m} min`
      const h = Math.floor(m / 60)
      return m % 60 ? `${h} h ${m % 60} min` : `${h} h`
    },
  }
}

export const ITEM_TYPES = ['Weapon', 'Armor', 'Card', 'Healing', 'Usable', 'DelayConsume', 'Cash', 'Etc', 'Ammo', 'PetEgg', 'PetArmor', 'ShadowGear'] as const
/** rAthena accepts `Type` in any case (`Petegg` in the stock item_db); the i18n key uses the documented spelling. */
export function itemTypeKey(kind: string) {
  return ITEM_TYPES.find((k) => k.toLowerCase() === kind.toLowerCase()) ?? kind
}

export const RACES = ['Formless', 'Undead', 'Brute', 'Plant', 'Insect', 'Fish', 'Demon', 'Demihuman', 'Angel', 'Dragon'] as const
export const ELEMENTS = ['Neutral', 'Water', 'Earth', 'Fire', 'Wind', 'Poison', 'Holy', 'Dark', 'Ghost', 'Undead'] as const
export const SIZES = ['Small', 'Medium', 'Large'] as const
