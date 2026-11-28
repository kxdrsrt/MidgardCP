import { type KeyboardEvent, type ReactNode, useEffect, useRef } from 'react'
import { useEdgeFade } from '@/lib/use-edge-fade'
import { cn } from '@/lib/utils'

/**
 * Segmented control for switching closely related views (HIG segmented-controls.md): one track, the selected
 * segment raised, arrow keys move the selection. More segments than fit scroll sideways with a fade at the edge
 * instead of wrapping into a second row.
 */
export function Segmented<T extends string>({
  value,
  options,
  onChange,
  label,
  className,
}: {
  value: T
  options: readonly { value: T; label: ReactNode }[]
  onChange: (v: T) => void
  label: string
  className?: string
}) {
  const ref = useRef<HTMLDivElement>(null)
  useEdgeFade(ref)

  useEffect(() => {
    ref.current?.querySelector<HTMLElement>('[aria-selected="true"]')?.scrollIntoView({ block: 'nearest', inline: 'nearest' })
  }, [value])

  function onKeyDown(e: KeyboardEvent) {
    const i = options.findIndex((o) => o.value === value)
    const next =
      e.key === 'ArrowRight' ? (i + 1) % options.length
      : e.key === 'ArrowLeft' ? (i - 1 + options.length) % options.length
      : e.key === 'Home' ? 0
      : e.key === 'End' ? options.length - 1
      : -1
    if (next < 0) return
    e.preventDefault()
    onChange(options[next].value)
    ref.current?.querySelectorAll<HTMLElement>('[role="tab"]')[next]?.focus()
  }

  return (
    <div
      ref={ref}
      role="tablist"
      aria-label={label}
      onKeyDown={onKeyDown}
      className={cn('edge-fade inline-flex max-w-full min-w-0 overflow-x-auto rounded-lg bg-muted p-0.5 dark:bg-card dark:ring-1 dark:ring-border', className)}
    >
      {options.map((o) => {
        const selected = o.value === value
        return (
          <button
            key={o.value}
            type="button"
            role="tab"
            data-slot="segment"
            aria-selected={selected}
            tabIndex={selected ? 0 : -1}
            onClick={() => onChange(o.value)}
            className={cn(
              'h-8 shrink-0 rounded-md px-3.5 text-sm font-medium whitespace-nowrap outline-none',
              'transition-[background-color,color,box-shadow,transform] duration-150 ease-out',
              'focus-visible:ring-[3px] focus-visible:ring-ring/50',
              selected
                ? 'bg-background text-foreground shadow-sm ring-1 ring-border dark:bg-[var(--bg-surface-raised)]'
                : 'text-muted-foreground hover:text-foreground',
            )}
          >
            {o.label}
          </button>
        )
      })}
    </div>
  )
}
