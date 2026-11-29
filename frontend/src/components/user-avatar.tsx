import { cn } from '@/lib/utils'

/** The profile picture of a master account; without one, the first letter of the name on a plain disc. */
export function UserAvatar({ url, name, className }: { url?: string | null; name?: string | null; className?: string }) {
  if (url) return <img src={url} alt="" className={cn('size-7 shrink-0 rounded-full bg-muted object-cover', className)} />
  const letter = (name ?? '?').trim().charAt(0).toUpperCase() || '?'
  return (
    <span aria-hidden className={cn('inline-flex size-7 shrink-0 items-center justify-center rounded-full bg-muted text-xs font-semibold text-muted-foreground', className)}>
      {letter}
    </span>
  )
}
