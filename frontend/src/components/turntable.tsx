import { RotateCcw, RotateCw } from 'lucide-react'
import { type ReactNode, useEffect, useRef, useState } from 'react'
import { useTranslation } from 'react-i18next'
import { Button } from '@/components/ui/button'
import { Segmented } from '@/components/ui/segmented'
import { cn } from '@/lib/utils'

/** What the character does: standing, walking (an animated picture) or sitting. */
export type Motion = 'stand' | 'walk' | 'sit'
const MOTIONS: readonly Motion[] = ['stand', 'walk', 'sit']

/**
 * The game's eight directions: 0 faces the viewer, then counting toward the viewer's left (1 front-left, 2 left,
 * 4 back, 6 right). Turning left = +1.
 */
const turn = (dir: number, by: number) => (((dir + by) % 8) + 8) % 8

/** Adds direction and motion to a picture URL; the defaults stay off, so the plain URL keeps its cache. */
export function withPose(src: string, dir: number, motion: Motion): string {
  const q = [dir ? `dir=${dir}` : '', motion !== 'stand' ? `pose=${motion}` : ''].filter(Boolean).join('&')
  return q ? `${src}${src.includes('?') ? '&' : '?'}${q}` : src
}

export function useTurntable() {
  const [dir, setDir] = useState(0)
  const [motion, setMotion] = useState<Motion>('stand')
  return { dir, motion, setMotion, turnBy: (by: number) => setDir((d) => turn(d, by)), setDir }
}

/** Loads the next directions in the background, so turning shows the picture at once. */
export function usePreloadTurns(src: string | null, dir: number, motion: Motion) {
  useEffect(() => {
    if (!src) return
    for (const by of [1, -1, 2, -2]) new Image().src = withPose(src, turn(dir, by), motion)
  }, [src, dir, motion])
}

/** Pixels of drag per direction step: about one finger width, so a short swipe turns by one or two. */
const STEP_PX = 28

/**
 * The picture as a turntable: drag sideways (mouse or finger) or use the arrow keys to turn the character. It turns
 * while the pointer moves, not when it lets go, and follows the grab point – a drag of the same length always turns
 * by the same amount.
 */
export function TurnSurface({ dir, onDir, label, className, children }: {
  dir: number
  onDir: (dir: number) => void
  label: string
  className?: string
  children: ReactNode
}) {
  const { t } = useTranslation()
  const grab = useRef<{ x: number; dir: number } | null>(null)
  const [dragging, setDragging] = useState(false)
  return (
    <div
      role="slider"
      tabIndex={0}
      aria-label={label}
      aria-valuemin={0}
      aria-valuemax={7}
      aria-valuenow={dir}
      aria-valuetext={t(`look.dir.${dir}`)}
      title={t('look.dragHint')}
      onPointerDown={(e) => {
        if (e.button !== 0) return
        e.currentTarget.setPointerCapture(e.pointerId)
        grab.current = { x: e.clientX, dir }
        setDragging(true)
      }}
      onPointerMove={(e) => {
        const g = grab.current
        if (!g) return
        // Dragging to the left turns the character to the viewer's left (+1), like spinning a figure on a plate.
        const next = turn(g.dir, -Math.round((e.clientX - g.x) / STEP_PX))
        if (next !== dir) onDir(next)
      }}
      onPointerUp={() => { grab.current = null; setDragging(false) }}
      onPointerCancel={() => { grab.current = null; setDragging(false) }}
      onKeyDown={(e) => {
        const by = e.key === 'ArrowLeft' ? 1 : e.key === 'ArrowRight' ? -1 : 0
        if (by) {
          e.preventDefault()
          onDir(turn(dir, by))
        } else if (e.key === 'Home') {
          e.preventDefault()
          onDir(0)
        }
      }}
      className={cn(
        'touch-pan-y select-none outline-none focus-visible:ring-[3px] focus-visible:ring-ring/50',
        dragging ? 'cursor-grabbing' : 'cursor-grab',
        className,
      )}
    >
      {children}
    </div>
  )
}

/** Turn buttons and the motion switch under a picture. */
export function TurnControls({ dir, motion, onDir, onMotion, className }: {
  dir: number
  motion: Motion
  onDir: (dir: number) => void
  onMotion: (m: Motion) => void
  className?: string
}) {
  const { t } = useTranslation()
  return (
    <div className={cn('flex flex-wrap items-center justify-center gap-2', className)}>
      <Button type="button" variant="outline" size="icon-sm" aria-label={t('look.turnLeft')} onClick={() => onDir(turn(dir, 1))}>
        <RotateCcw />
      </Button>
      <Segmented
        label={t('look.motion')}
        value={motion}
        onChange={onMotion}
        options={MOTIONS.map((m) => ({ value: m, label: t(`look.motions.${m}`) }))}
      />
      <Button type="button" variant="outline" size="icon-sm" aria-label={t('look.turnRight')} onClick={() => onDir(turn(dir, -1))}>
        <RotateCw />
      </Button>
    </div>
  )
}
