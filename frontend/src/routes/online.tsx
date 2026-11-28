import { createFileRoute } from '@tanstack/react-router'
import { useState } from 'react'
import { useTranslation } from 'react-i18next'
import { FormError, Page } from '@/components/form'
import { Loading } from '@/components/loading'
import { PAGE, Pager, td, th } from '@/components/public/pager'
import { Badge } from '@/components/ui/badge'
import { Segmented } from '@/components/ui/segmented'
import { Card, CardContent } from '@/components/ui/card'
import { usePaged } from '@/lib/public'
import { useRealm } from '@/lib/realm'
import type { Schemas } from '@/lib/session'

export const Route = createFileRoute('/online')({ component: Online })

type Show = 'players' | 'autotraders'

function Online() {
  const { t } = useTranslation()
  const realm = useRealm().realm
  const [show, setShow] = useState<Show>('players')
  const [offset, setOffset] = useState(0)
  const q = usePaged<Schemas['OnlinePage']>(
    ['online', realm?.id, show, offset],
    realm ? `/realms/${realm.id}/online?show=${show}&offset=${offset}&limit=${PAGE}` : null,
  )
  const data = q.data
  const pick = (s: Show) => {
    setShow(s)
    setOffset(0)
  }
  return (
    <Page title={realm ? `${t('online.title')} · ${realm.name}` : t('online.title')}>
      <Segmented
        label={t('online.title')}
        value={show}
        onChange={pick}
        options={(['players', 'autotraders'] as Show[]).map((s) => ({
          value: s,
          label: (
            <>
              {t(`online.${s}`)}
              {data && <span className="ml-1.5 tabular-nums opacity-60">{s === 'players' ? data.players : data.autotraders}</span>}
            </>
          ),
        }))}
        className="self-start"
      />
      <Card className="overflow-hidden py-0">
        <CardContent className="p-0">
          {q.isError ? (
            <div className="p-6"><FormError error={q.error} /></div>
          ) : !data ? (
            <Loading />
          ) : data.entries.length === 0 ? (
            <p className="p-6 text-sm text-muted-foreground">{t(`online.none_${show}`)}</p>
          ) : (
            <table className="w-full text-sm">
              <thead className="text-muted-foreground">
                <tr className="border-b">
                  <th className={th}>{t('rankings.name')}</th>
                  <th className={th}>{t('rankings.class')}</th>
                  <th className={`${th} text-right`}>{t('rankings.level')}</th>
                  <th className={`${th} hidden sm:table-cell`}>{t('rankings.guild')}</th>
                </tr>
              </thead>
              <tbody>
                {data.entries.map((c) => (
                  <tr key={c.name} className="border-b last:border-0">
                    <td className={`${td} font-medium`}>
                      {c.name} {c.autotrade && <Badge variant="secondary" className="ml-1">{t('online.vendor')}</Badge>}
                    </td>
                    <td className={td}>{c.class_name}</td>
                    <td className={`${td} text-right tabular-nums`}>{c.base_level} / {c.job_level}</td>
                    <td className={`${td} hidden text-muted-foreground sm:table-cell`}>{c.guild ?? '–'}</td>
                  </tr>
                ))}
              </tbody>
            </table>
          )}
        </CardContent>
      </Card>
      {data && <Pager offset={offset} total={data.total} onChange={setOffset} />}
    </Page>
  )
}
