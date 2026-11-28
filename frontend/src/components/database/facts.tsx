import type { ReactNode } from 'react'

/** Label/value pairs in two columns (one on phones); empty values are left out. */
export function Facts({ rows }: { rows: [ReactNode, ReactNode | null | undefined | false][] }) {
  const shown = rows.filter(([, v]) => v !== null && v !== undefined && v !== false && v !== '')
  return (
    <dl className="grid grid-cols-1 gap-x-8 gap-y-2.5 text-sm sm:grid-cols-2">
      {shown.map(([k, v], i) => (
        <div key={i} className="flex min-w-0 items-baseline justify-between gap-4 border-b border-border/60 pb-2.5">
          <dt className="shrink-0 text-muted-foreground">{k}</dt>
          <dd className="min-w-0 text-right font-medium tabular-nums [overflow-wrap:anywhere]">{v}</dd>
        </div>
      ))}
    </dl>
  )
}
