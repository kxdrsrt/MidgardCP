import { Camera, Trash2 } from 'lucide-react'
import { useRef, useState } from 'react'
import { useTranslation } from 'react-i18next'
import { UserAvatar } from '@/components/user-avatar'
import { Button } from '@/components/ui/button'
import { cropSquare } from '@/lib/avatar-image'

/**
 * Choose a picture: it is cut square in the browser, then handed to `onPick` (a blob). `preview` is what shows now
 * (a stored picture's URL or a data URL of the chosen one).
 */
export function AvatarPicker({
  preview,
  name,
  busy,
  onPick,
  onRemove,
  hint,
}: {
  preview: string | null
  name: string
  busy?: boolean
  onPick: (picture: Blob) => void | Promise<void>
  onRemove: () => void | Promise<void>
  hint?: string
}) {
  const { t } = useTranslation()
  const input = useRef<HTMLInputElement>(null)
  const [failed, setFailed] = useState(false)

  async function choose(file: File | undefined) {
    if (!file) return
    setFailed(false)
    try {
      await onPick(await cropSquare(file))
    } catch {
      setFailed(true)
    }
  }

  return (
    <div className="flex items-center gap-4">
      <UserAvatar url={preview} name={name} className="size-20 text-2xl" />
      <div className="grid gap-1.5">
        <div className="flex flex-wrap gap-2">
          <Button type="button" variant="outline" size="sm" disabled={busy} onClick={() => input.current?.click()}>
            <Camera /> {preview ? t('avatar.change') : t('avatar.choose')}
          </Button>
          {preview && (
            <Button type="button" variant="ghost" size="sm" disabled={busy} onClick={() => onRemove()}>
              <Trash2 /> {t('avatar.remove')}
            </Button>
          )}
        </div>
        <p className="text-xs text-muted-foreground">{failed ? t('avatar.failed') : (hint ?? t('avatar.hint'))}</p>
        <input
          ref={input}
          type="file"
          accept="image/png,image/jpeg,image/webp,image/gif"
          className="sr-only"
          tabIndex={-1}
          onChange={(e) => {
            void choose(e.target.files?.[0])
            e.target.value = ''
          }}
        />
      </div>
    </div>
  )
}
