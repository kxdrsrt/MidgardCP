import { useState } from 'react'
import { useTranslation } from 'react-i18next'
import { AvatarPicker } from '@/components/avatar-picker'
import { Field } from '@/components/form'
import { Alert, AlertDescription, AlertTitle } from '@/components/ui/alert'
import { blobToDataUrl } from '@/lib/avatar-image'

/** The game client takes `A-Z a-z 0-9 _` (4–23) as name and printable ASCII without spaces (4–23) as password. */
const GAME_NAME = /^[A-Za-z0-9_]{4,23}$/
const GAME_PASSWORD = /^[\x21-\x7e]{4,23}$/

/**
 * The master name or password may be fine for the site but not for the game: then the game part is a must.
 * Not while the master value itself is too short (3 characters for the name, 4 for the password): the server's
 * answer to that is the useful one, and a game name would not help.
 */
export function gameMustDiffer(username: string, password: string) {
  const name = username.trim()
  return {
    name: name.length >= 3 && !GAME_NAME.test(name),
    password: password.length >= 4 && !GAME_PASSWORD.test(password),
  }
}

/** What the sign-up pages ask for besides the e-mail address: the master account's name and password. */
export function useMasterFields(initialName = '') {
  const [username, setUsername] = useState(initialName)
  const [password, setPassword] = useState('')
  const [separate, setSeparate] = useState(false)
  const [avatar, setAvatar] = useState<string | null>(null)
  const [gameUsername, setGameUsername] = useState('')
  const [gamePassword, setGamePassword] = useState('')
  const { name: mustName, password: mustPassword } = gameMustDiffer(username, password)
  const mustSeparate = mustName || mustPassword
  const showGame = separate || mustSeparate
  return {
    username,
    setUsername,
    password,
    setPassword,
    avatar,
    setAvatar,
    mustName,
    mustPassword,
    mustSeparate,
    showGame,
    separate,
    setSeparate,
    gameUsername,
    setGameUsername,
    gamePassword,
    setGamePassword,
    /** The part of the request body these fields stand for. */
    body: () => ({
      username: username.trim(),
      password,
      ...(avatar ? { avatar } : {}),
      ...(showGame && gameUsername.trim() ? { game_username: gameUsername.trim() } : {}),
      ...(showGame && gamePassword ? { game_password: gamePassword } : {}),
    }),
  }
}

export type MasterFieldsState = ReturnType<typeof useMasterFields>

/** The optional profile picture; the forms show it first. */
export function AvatarField({ state: m }: { state: MasterFieldsState }) {
  const { t } = useTranslation()
  return (
    <div className="grid gap-2">
      <p className="text-sm font-medium">{t('avatar.optional')}</p>
      <AvatarPicker
        preview={m.avatar}
        name={m.username}
        hint={t('avatar.hint')}
        onPick={async (b) => m.setAvatar(await blobToDataUrl(b))}
        onRemove={() => m.setAvatar(null)}
      />
    </div>
  )
}

export function MasterFields({ state: m }: { state: MasterFieldsState }) {
  const { t } = useTranslation()
  return (
    <>
      <Field
        id="username"
        star
        label={t('auth.username')}
        value={m.username}
        onChange={m.setUsername}
        autoComplete="username"
        hint={t('auth.usernameHint')}
      />
      <Field
        id="password"
        star
        label={t('auth.password')}
        type="password"
        value={m.password}
        onChange={m.setPassword}
        autoComplete="new-password"
        hint={t('auth.passwordHint')}
      />
      <label className="flex items-center gap-2 text-sm">
        <input
          type="checkbox"
          checked={m.showGame}
          disabled={m.mustSeparate}
          onChange={(e) => m.setSeparate(e.target.checked)}
        />
        {t('auth.separateGame')}
      </label>
      {m.showGame && (
        <>
          {m.mustSeparate && (
            <Alert role="alert" className="border-accent-ink/60">
              <AlertTitle>{t('auth.gameRequiredTitle')}</AlertTitle>
              <AlertDescription>
                {m.mustName && <p>{t('auth.gameRequiredName')}</p>}
                {m.mustPassword && <p>{t('auth.gameRequiredPassword')}</p>}
              </AlertDescription>
            </Alert>
          )}
          <Field
            id="game-username"
            star={m.mustName}
            required={m.mustName}
            label={t('auth.gameUsername')}
            value={m.gameUsername}
            onChange={m.setGameUsername}
            autoComplete="off"
            hint={t(m.mustName ? 'auth.gameUsernameHintRequired' : 'auth.gameUsernameHint')}
          />
          <Field
            id="game-password"
            star={m.mustPassword}
            required={m.mustPassword}
            label={t('auth.gamePassword')}
            type="password"
            value={m.gamePassword}
            onChange={m.setGamePassword}
            autoComplete="new-password"
            hint={t(m.mustPassword ? 'auth.gamePasswordHintRequired' : 'auth.gamePasswordHint')}
          />
        </>
      )}
      <p className="text-xs text-muted-foreground">{t('auth.masterExplain')}</p>
    </>
  )
}
