import { Link } from '@tanstack/react-router'
import { ChevronDown, Megaphone } from 'lucide-react'
import { useState } from 'react'
import { useTranslation } from 'react-i18next'
import { ItemIcon } from '@/components/item-icon'
import { td } from '@/components/public/pager'
import { Button } from '@/components/ui/button'
import { Card, CardContent } from '@/components/ui/card'
import { useDbFormat } from '@/lib/database'
import type { Schemas } from '@/lib/session'

const FIRST = 20

/** What a box gives: per sub group either every entry or one of them, most likely first. */
export function GroupContents({ groups }: { groups: Schemas['GroupView'][] }) {
  const { t } = useTranslation()
  const subs = groups.flatMap((g) => g.subgroups.map((s) => ({ key: `${g.group}-${s.id}`, sub: s })))
  return (
    <section className="grid gap-3" aria-labelledby="contents">
      <h2 id="contents" className="text-lg font-semibold tracking-tight">{t('db.contents')}</h2>
      {subs.map(({ key, sub }) => (
        <SubGroup key={key} sub={sub} />
      ))}
    </section>
  )
}

function SubGroup({ sub }: { sub: Schemas['SubGroupView'] }) {
  const { t } = useTranslation()
  const f = useDbFormat()
  const [open, setOpen] = useState(false)
  const entries = [...sub.entries].sort((a, b) => (b.chance ?? 1) - (a.chance ?? 1))
  const shown = open ? entries : entries.slice(0, FIRST)
  return (
    <Card className="overflow-hidden py-0">
      <CardContent className="p-0">
        <p className="border-b px-4 py-3 text-sm text-muted-foreground">
          {sub.gives_all ? t('db.givesAll') : t('db.givesOne', { count: entries.length })}
        </p>
        <table className="w-full text-sm">
          <tbody>
            {shown.map((e, i) => (
              <tr key={`${e.item_id}-${i}`} className="border-b last:border-0 [&>td]:align-middle">
                <td className="p-0">
                  <Link
                    to="/database/items/$id"
                    params={{ id: String(e.item_id) }}
                    className="flex min-h-11 items-center gap-3 px-4 py-2 font-medium outline-none hover:text-accent-ink focus-visible:bg-muted"
                  >
                    <ItemIcon id={e.item_id} />
                    <span className="min-w-0">
                      {e.amount > 1 && <span className="tabular-nums">{e.amount} × </span>}
                      {e.name}
                      {e.slots > 0 && <span className="text-muted-foreground"> [{e.slots}]</span>}
                    </span>
                    {e.announced && (
                      <span title={t('db.announced')} className="inline-flex">
                        <Megaphone aria-label={t('db.announced')} className="size-4 shrink-0 text-muted-foreground" />
                      </span>
                    )}
                  </Link>
                </td>
                <td className={`${td} text-right font-medium whitespace-nowrap tabular-nums`}>{e.chance == null ? t('db.always') : f.share(e.chance)}</td>
              </tr>
            ))}
          </tbody>
        </table>
        {entries.length > FIRST && !open && (
          <div className="border-t p-2">
            <Button variant="ghost" className="min-h-11 w-full" onClick={() => setOpen(true)}>
              <ChevronDown /> {t('db.showAll', { count: entries.length })}
            </Button>
          </div>
        )}
      </CardContent>
    </Card>
  )
}

/** Boxes that can give this item. */
export function FoundIn({ boxes }: { boxes: Schemas['BoxSource'][] }) {
  const { t } = useTranslation()
  const f = useDbFormat()
  return (
    <section className="grid gap-3" aria-labelledby="found-in">
      <h2 id="found-in" className="text-lg font-semibold tracking-tight">{t('db.foundIn')}</h2>
      <Card className="overflow-hidden py-0">
        <CardContent className="p-0">
          <table className="w-full text-sm">
            <tbody>
              {boxes.map((b) => (
                <tr key={b.item_id} className="border-b last:border-0 [&>td]:align-middle">
                  <td className="p-0">
                    <Link
                      to="/database/items/$id"
                      params={{ id: String(b.item_id) }}
                      className="flex min-h-11 items-center gap-3 px-4 py-2 font-medium outline-none hover:text-accent-ink focus-visible:bg-muted"
                    >
                      <ItemIcon id={b.item_id} />
                      {b.name}
                    </Link>
                  </td>
                  <td className={`${td} text-right font-medium whitespace-nowrap tabular-nums`}>{b.chance == null ? t('db.always') : f.share(b.chance)}</td>
                </tr>
              ))}
            </tbody>
          </table>
        </CardContent>
      </Card>
    </section>
  )
}
