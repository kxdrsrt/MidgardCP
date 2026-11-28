import { useState } from 'react'
import { cn } from '@/lib/utils'

/**
 * A guild emblem (24×24 pixel art from the realm database), or a quiet placeholder of the same size when the guild
 * has none. `emblemId` versions the URL, so a new emblem shows at once and an old one stays cached.
 */
export function GuildEmblem({ realm, guildId, emblemId, className }: { realm: string; guildId: number; emblemId: number; className?: string }) {
  const [failed, setFailed] = useState(false)
  const box = cn('inline-block size-6 shrink-0 rounded-sm', className)
  if (!guildId || !emblemId || failed) {
    return <span aria-hidden className={cn(box, 'bg-muted ring-1 ring-inset ring-border/60')} />
  }
  return (
    <img
      src={`/media/emblem/${realm}/${guildId}.webp?v=${emblemId}`}
      alt=""
      width={24}
      height={24}
      loading="lazy"
      decoding="async"
      draggable={false}
      onError={() => setFailed(true)}
      className={cn(box, 'object-contain [image-rendering:pixelated]')}
    />
  )
}
