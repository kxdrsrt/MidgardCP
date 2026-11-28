import { useEffect, useState } from 'react'
import { useTranslation } from 'react-i18next'
import { TurnControls, TurnSurface, usePreloadTurns, useTurntable, withPose } from '@/components/turntable'
import { useSite } from '@/lib/site'
import { cn } from '@/lib/utils'

/**
 * The character as the game draws it (zrenderer sidecar, 150×180 with the feet at a fixed point). Nothing is shown
 * when the server draws no pictures or this one fails, so pages look the same without a renderer. `turnable` adds the
 * turntable: drag or arrow keys for the eight directions, and standing, walking or sitting.
 */
export function CharacterPicture({ src, alt, className, turnable }: { src: string; alt: string; className?: string; turnable?: boolean }) {
  const { t } = useTranslation()
  const on = useSite().data?.character_pictures
  const [failed, setFailed] = useState<string | null>(null)
  const { dir, motion, setMotion, setDir } = useTurntable()
  const posed = withPose(src, dir, motion)
  // The last picture stays while the next direction loads, so turning never flashes empty.
  const [shown, setShown] = useState(src)
  useEffect(() => {
    let live = true
    const img = new Image()
    img.onload = () => { if (live) setShown(posed) }
    img.onerror = () => { if (live) setFailed(posed) }
    img.src = posed
    return () => { live = false }
  }, [posed])
  usePreloadTurns(turnable && on ? src : null, dir, motion)
  if (!on || failed === src) return null
  const picture = (
    <img
      src={turnable ? shown : src}
      alt={alt}
      width={150}
      height={180}
      decoding="async"
      draggable={false}
      onError={() => setFailed(src)}
      className={cn('h-[180px] w-[150px] shrink-0 rounded-[var(--radius)] bg-muted/40 object-contain [image-rendering:pixelated]', !turnable && className)}
    />
  )
  if (!turnable) return picture
  return (
    <div className={cn('grid justify-items-center gap-2', className)}>
      <TurnSurface dir={dir} onDir={setDir} label={t('look.turn', { name: alt })} className="rounded-[var(--radius)]">
        {picture}
      </TurnSurface>
      {failed === posed && <p className="text-xs text-muted-foreground">{t('look.poseFailed')}</p>}
      <TurnControls dir={dir} motion={motion} onDir={setDir} onMotion={setMotion} />
    </div>
  )
}
