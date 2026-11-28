import { useState } from 'react'
import { useTranslation } from 'react-i18next'
import { Field } from '@/components/form'
import { Label } from '@/components/ui/label'

/** What the sign-up pages ask for besides the e-mail address: the master account's name and password, and the gender. */
export function useMasterFields(initialName = '') {
  const [username, setUsername] = useState(initialName)
  const [password, setPassword] = useState('')
  const [sex, setSex] = useState<'M' | 'F'>('M')
  const [separate, setSeparate] = useState(false)
  const [gamePassword, setGamePassword] = useState('')
  return {
    username,
    setUsername,
    password,
    setPassword,
    sex,
    setSex,
    separate,
    setSeparate,
    gamePassword,
    setGamePassword,
    /** The part of the request body these fields stand for. */
    body: () => ({
      username: username.trim(),
      password,
      sex,
      ...(separate && gamePassword ? { game_password: gamePassword } : {}),
    }),
  }
}

export type MasterFieldsState = ReturnType<typeof useMasterFields>

export function MasterFields({ state: m }: { state: MasterFieldsState }) {
  const { t } = useTranslation()
  return (
    <>
      <Field
        id="username"
        label={t('auth.username')}
        value={m.username}
        onChange={m.setUsername}
        autoComplete="username"
        hint={t('auth.usernameHint')}
      />
      <Field
        id="password"
        label={t('auth.password')}
        type="password"
        value={m.password}
        onChange={m.setPassword}
        autoComplete="new-password"
        hint={t('auth.passwordHint')}
      />
      <fieldset className="grid gap-1.5">
        <Label asChild>
          <legend>{t('games.sex')}</legend>
        </Label>
        <div className="flex gap-4 text-sm">
          {(['M', 'F'] as const).map((s) => (
            <label key={s} className="flex items-center gap-2">
              <input type="radio" name="sex" value={s} checked={m.sex === s} onChange={() => m.setSex(s)} />
              {s === 'M' ? t('games.male') : t('games.female')}
            </label>
          ))}
        </div>
        <p className="text-xs text-muted-foreground">{t('auth.sexHint')}</p>
      </fieldset>
      <label className="flex items-center gap-2 text-sm">
        <input type="checkbox" checked={m.separate} onChange={(e) => m.setSeparate(e.target.checked)} />
        {t('auth.separateGamePassword')}
      </label>
      {m.separate && (
        <Field
          id="game-password"
          label={t('auth.gamePassword')}
          type="password"
          value={m.gamePassword}
          onChange={m.setGamePassword}
          autoComplete="new-password"
          hint={t('auth.gamePasswordHint')}
        />
      )}
      <p className="text-xs text-muted-foreground">{t('auth.masterExplain')}</p>
    </>
  )
}
