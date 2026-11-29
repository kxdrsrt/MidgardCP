import { useQuery, useQueryClient } from '@tanstack/react-query'
import { Link2, Plus } from 'lucide-react'
import { createFileRoute } from '@tanstack/react-router'
import { useState } from 'react'
import { useTranslation } from 'react-i18next'
import { Field, FormError, Notice, Page } from '@/components/form'
import { Loading } from '@/components/loading'
import { Badge } from '@/components/ui/badge'
import { Button } from '@/components/ui/button'
import { Card, CardContent, CardHeader, CardTitle } from '@/components/ui/card'
import { Label } from '@/components/ui/label'
import { api, post } from '@/lib/api'
import { useRealm } from '@/lib/realm'
import type { Schemas } from '@/lib/session'

type GameAccount = Schemas['GameAccountView']

export const Route = createFileRoute('/me/accounts')({ component: Accounts })

function Accounts() {
  const { t } = useTranslation()
  const current = useRealm().realm
  const realm = current?.id
  const qc = useQueryClient()
  const key = ['game-accounts', realm]
  const list = useQuery({ queryKey: key, queryFn: () => api<GameAccount[]>(`/me/realms/${realm}/game-accounts`), enabled: !!realm })
  const [notice, setNotice] = useState<string | null>(null)
  const max = current?.max_game_accounts ?? 0
  const used = list.data?.length ?? 0
  const full = max > 0 && used >= max

  return (
    <Page title={current ? `${t('games.title')} · ${current.name}` : t('games.title')}>
      {notice && <Notice>{notice}</Notice>}
      <Card className="overflow-hidden py-0">
        <CardContent className="p-0">
          {list.isPending ? (
            <Loading />
          ) : list.data && list.data.length > 0 ? (
            <table className="w-full text-sm">
              <thead className="text-left text-muted-foreground">
                <tr className="border-b">
                  <th className="px-4 py-3 font-medium">{t('games.userid')}</th>
                  <th className="px-4 py-3 font-medium">{t('games.characters')}</th>
                  <th className="hidden px-4 py-3 font-medium sm:table-cell">{t('games.lastLogin')}</th>
                </tr>
              </thead>
              <tbody>
                {list.data.map((g) => (
                  <tr key={g.account_id} className="border-b last:border-0">
                    <td className="px-4 py-3 font-medium">
                      {g.userid} {g.online && <Badge className="ml-2 bg-success text-background">{t('games.online')}</Badge>}
                      {g.blocked && <Badge variant="destructive" className="ml-2">{t('games.blocked')}</Badge>}
                    </td>
                    <td className="px-4 py-3">{g.characters}</td>
                    <td className="hidden px-4 py-3 text-muted-foreground sm:table-cell">{g.last_login ?? '–'}</td>
                  </tr>
                ))}
              </tbody>
            </table>
          ) : (
            <p className="p-6 text-sm text-muted-foreground">{list.isError ? <FormError error={list.error} /> : t('games.none')}</p>
          )}
        </CardContent>
      </Card>
      {realm && max > 0 && (
        <p className="text-sm text-muted-foreground" role="status">
          {full ? t('games.full', { max }) : t('games.count', { count: used, max })}
        </p>
      )}
      {realm && !full && (
        <div className="grid gap-6 md:grid-cols-2">
          <CreateForm realm={realm} onDone={(m) => { setNotice(m); void qc.invalidateQueries({ queryKey: key }) }} />
          <LinkForm realm={realm} onDone={(m) => { setNotice(m); void qc.invalidateQueries({ queryKey: key }) }} />
        </div>
      )}
    </Page>
  )
}

function CreateForm({ realm, onDone }: { realm: string; onDone: (m: string) => void }) {
  const { t } = useTranslation()
  const [userid, setUserid] = useState('')
  const [password, setPassword] = useState('')
  const [sex, setSex] = useState('')
  const [error, setError] = useState<unknown>(null)
  async function submit(e: React.FormEvent) {
    e.preventDefault()
    setError(null)
    try {
      await post(`/me/realms/${realm}/game-accounts`, { userid, password, sex })
      setUserid('')
      setPassword('')
      onDone(t('games.created'))
    } catch (err) {
      setError(err)
    }
  }
  return (
    <Card>
      <CardHeader>
        <CardTitle className="text-base">{t('games.createTitle')}</CardTitle>
      </CardHeader>
      <CardContent>
        <form onSubmit={submit} className="grid gap-4">
          <Field id="c-userid" label={t('games.userid')} value={userid} onChange={setUserid} autoComplete="off" hint={t('games.createHint')} />
          <Field id="c-password" label={t('auth.password')} type="password" value={password} onChange={setPassword} autoComplete="new-password" />
          <fieldset className="grid gap-1.5">
            <Label asChild>
              <legend>{t('games.sex')}</legend>
            </Label>
            <div className="flex gap-4 text-sm">
              {(['M', 'F'] as const).map((s) => (
                <label key={s} className="flex items-center gap-2">
                  <input type="radio" name="sex" value={s} checked={sex === s} onChange={() => setSex(s)} required />
                  {s === 'M' ? t('games.male') : t('games.female')}
                </label>
              ))}
            </div>
          </fieldset>
          <FormError error={error} />
          <Button type="submit">
            <Plus /> {t('games.create')}
          </Button>
        </form>
      </CardContent>
    </Card>
  )
}

function LinkForm({ realm, onDone }: { realm: string; onDone: (m: string) => void }) {
  const { t } = useTranslation()
  const [userid, setUserid] = useState('')
  const [password, setPassword] = useState('')
  const [error, setError] = useState<unknown>(null)
  async function submit(e: React.FormEvent) {
    e.preventDefault()
    setError(null)
    try {
      const r = await post<Schemas['GameAccountRef']>(`/me/realms/${realm}/game-accounts/link`, { userid, password })
      setUserid('')
      setPassword('')
      onDone(r.imported_credits ? t('games.linkedCredits', { count: r.imported_credits }) : t('games.linked'))
    } catch (err) {
      setError(err)
    }
  }
  return (
    <Card>
      <CardHeader>
        <CardTitle className="text-base">{t('games.linkTitle')}</CardTitle>
      </CardHeader>
      <CardContent>
        <form onSubmit={submit} className="grid gap-4">
          <Field id="l-userid" label={t('games.userid')} value={userid} onChange={setUserid} autoComplete="username" />
          <Field id="l-password" label={t('auth.password')} type="password" value={password} onChange={setPassword} autoComplete="current-password" />
          <FormError error={error} />
          <Button type="submit" variant="outline">
            <Link2 /> {t('games.link')}
          </Button>
        </form>
      </CardContent>
    </Card>
  )
}
