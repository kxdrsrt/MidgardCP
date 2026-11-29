import { Save, Wand2 } from 'lucide-react'
import { useId, useState } from 'react'
import { useTranslation } from 'react-i18next'
import { Button } from '@/components/ui/button'
import { Input } from '@/components/ui/input'
import { api } from '@/lib/api'

export type GroupChoice = { id: number; name: string }

/** "99 · Supreme Admin" when the realm names the group, else the number. */
export function groupLabel(groups: GroupChoice[], id: number) {
  const name = groups.find((g) => g.id === id)?.name
  return name ? `${id} · ${name}` : String(id)
}

/**
 * Sets the game group (`login.group_id`) of one game account. The reason is the one of the page (it goes to the
 * history). `expected` is the group the owner's web roles stand for in this realm; when it differs, one click applies it.
 */
export function GroupControl(props: {
  realm: string
  accountId: number
  group: number
  groups: GroupChoice[]
  expected?: number | null
  reason: string
  onChanged: (message: string) => void
  onError: (e: unknown) => void
}) {
  const { t } = useTranslation()
  const list = useId()
  const [value, setValue] = useState(String(props.group))
  const n = Number(value)
  const valid = value.trim() !== '' && Number.isInteger(n) && n >= 0 && n <= 9999

  async function save(group: number) {
    try {
      await api(`/admin/realms/${props.realm}/game-accounts/${props.accountId}/group`, { method: 'PUT', body: { group_id: group, reason: props.reason } })
      setValue(String(group))
      props.onChanged(t('admin.groupSaved', { group: groupLabel(props.groups, group) }))
    } catch (e) {
      props.onError(e)
    }
  }

  return (
    <div className="flex flex-wrap items-center gap-2">
      <label className="text-sm text-muted-foreground" htmlFor={`${list}-in`}>{t('admin.gameGroup')}</label>
      <Input
        id={`${list}-in`}
        type="number"
        min={0}
        max={9999}
        list={list}
        value={value}
        onChange={(e) => setValue(e.target.value)}
        className="h-8 w-28"
        aria-describedby={`${list}-hint`}
      />
      <datalist id={list}>
        {props.groups.map((g) => <option key={g.id} value={g.id}>{g.name}</option>)}
      </datalist>
      <Button size="sm" variant="outline" disabled={!valid || n === props.group || !props.reason.trim()} onClick={() => save(n)}>
        <Save /> {t('admin.groupSave')}
      </Button>
      {props.expected != null && props.expected !== props.group && (
        <Button size="sm" variant="secondary" disabled={!props.reason.trim()} onClick={() => save(props.expected as number)}>
          <Wand2 /> {t('admin.groupApply', { group: groupLabel(props.groups, props.expected) })}
        </Button>
      )}
      <span id={`${list}-hint`} className="text-xs text-muted-foreground">{t('admin.groupHint')}</span>
    </div>
  )
}
