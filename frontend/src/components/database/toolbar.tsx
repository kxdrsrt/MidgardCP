import { useNavigate } from '@tanstack/react-router'
import type { ReactNode } from 'react'
import { useTranslation } from 'react-i18next'
import { SearchField } from '@/components/search-field'
import { Segmented } from '@/components/ui/segmented'

/** Items ↔ monsters, and the search field. */
export function DbToolbar({ section, q, onQuery, children }: { section: 'items' | 'monsters' | 'maps'; q: string; onQuery: (q: string) => void; children?: ReactNode }) {
  const { t } = useTranslation()
  const navigate = useNavigate()
  return (
    <div className="grid gap-3">
      <Segmented
        className="w-fit max-w-full"
        label={t('db.title')}
        value={section}
        onChange={(s) => navigate({ to: s === 'items' ? '/database/items' : s === 'monsters' ? '/database/monsters' : '/database/maps' })}
        options={[
          { value: 'items', label: t('db.items') },
          { value: 'monsters', label: t('db.monsters') },
          { value: 'maps', label: t('db.maps') },
        ]}
      />
      <div className="flex flex-wrap items-center gap-3">
        <SearchField value={q} onChange={onQuery} label={t('db.search')} placeholder={t(section === 'items' ? 'db.searchItems' : section === 'monsters' ? 'db.searchMonsters' : 'db.searchMaps')} />
        {children}
      </div>
    </div>
  )
}

export const selectClass =
  'h-11 rounded-lg border border-input bg-transparent px-2.5 text-base outline-none focus-visible:ring-[3px] focus-visible:ring-ring/50 sm:h-10 sm:text-sm'
