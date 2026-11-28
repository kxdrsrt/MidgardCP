import { useState } from 'react'
import { useQuery } from '@tanstack/react-query'
import { api } from '@/lib/api'
import type { Schemas } from '@/lib/session'
import { cn } from '@/lib/utils'

/** Which client assets the server has (`midgardcp assets import`); version 0 = none. */
export function useAssets() {
  return useQuery({ queryKey: ['assets'], queryFn: () => api<Schemas['Manifest']>('/assets'), staleTime: Infinity })
}

/** `/media`, or the asset bucket once it holds this version (`[assets.s3]`). */
const mediaBase = (data: Schemas['Manifest'] | undefined) => data?.media_base ?? '/media'

/**
 * A 24×24 client icon. Pixel art only scales cleanly by whole numbers, hence `scale` instead of a free size.
 * Without an icon (none imported, or the client has none for this item) a quiet placeholder keeps the layout.
 */
export function ItemIcon({ id, scale = 1, picture = false, className }: { id: number; scale?: 1 | 2; picture?: boolean; className?: string }) {
  const { data } = useAssets()
  const [failed, setFailed] = useState<string | null>(null)
  const px = 24 * scale
  const box = cn('inline-block shrink-0 rounded-[calc(var(--radius)*0.5)]', className)
  const version = data?.version ?? 0
  const src = `${mediaBase(data)}/${picture ? 'collection' : 'item'}/${id}.webp?v=${version}`
  if (version === 0 || failed === src) {
    return <span aria-hidden className={cn(box, 'bg-muted ring-1 ring-inset ring-border/60')} style={{ width: px, height: px }} />
  }
  return (
    <img
      src={src}
      alt=""
      width={px}
      height={px}
      loading="lazy"
      decoding="async"
      draggable={false}
      onError={() => setFailed(src)}
      className={cn(box, 'object-contain [image-rendering:pixelated]')}
    />
  )
}

/** The large client picture (75×100, `collection`), falling back to the icon at 2×. */
export function ItemPicture({ id, className }: { id: number; className?: string }) {
  const { data } = useAssets()
  const [failed, setFailed] = useState<string | null>(null)
  const version = data?.version ?? 0
  const src = `${mediaBase(data)}/collection/${id}.webp?v=${version}`
  if (version === 0 || failed === src) {
    return (
      <span className={cn('inline-flex h-[100px] w-[75px] shrink-0 items-center justify-center', className)}>
        <ItemIcon id={id} scale={2} />
      </span>
    )
  }
  return (
    <img
      src={src}
      alt=""
      width={75}
      height={100}
      decoding="async"
      draggable={false}
      onError={() => setFailed(src)}
      className={cn('h-[100px] w-[75px] shrink-0 object-contain [image-rendering:pixelated]', className)}
    />
  )
}

/** The client's minimap of a map; a quiet placeholder until imported or when the client has none. */
export function MapPicture({ name, className }: { name: string; className?: string }) {
  const { data } = useAssets()
  const [failed, setFailed] = useState<string | null>(null)
  const box = cn('aspect-square shrink-0 rounded-[calc(var(--radius)*0.75)] bg-muted ring-1 ring-inset ring-border/60', className)
  if (!data?.maps || failed === name) return <span aria-hidden className={cn(box, 'block')} />
  return (
    <img
      src={`${mediaBase(data)}/map/${name}.webp?v=${data.version}`}
      alt=""
      loading="lazy"
      decoding="async"
      draggable={false}
      onError={() => setFailed(name)}
      className={cn(box, 'object-cover')}
    />
  )
}

/**
 * A monster as the client draws it standing (rendered from its sprite at import). Sizes differ a lot (a Poring is
 * 41 px, an MVP over 100 px), so `box` sets a square the picture fits into without being enlarged; without a
 * picture (3D models, monsters the client does not know) the box stays empty.
 */
export function MobPicture({ id, box = 40, className }: { id: number; box?: number; className?: string }) {
  const { data } = useAssets()
  const [failed, setFailed] = useState<string | null>(null)
  const frame = cn('inline-flex shrink-0 items-center justify-center', className)
  const src = `${mediaBase(data)}/mob/${id}.webp?v=${data?.version ?? 0}`
  if (!(data?.mobs || data?.custom) || failed === src) return <span aria-hidden className={frame} style={{ width: box, height: box }} />
  return (
    <span className={frame} style={{ width: box, height: box }}>
      <img
        src={src}
        alt=""
        loading="lazy"
        decoding="async"
        draggable={false}
        onError={() => setFailed(src)}
        className="max-h-full max-w-full object-contain"
      />
    </span>
  )
}
