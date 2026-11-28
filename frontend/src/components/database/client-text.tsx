import type { CSSProperties } from 'react'

const CODE = /\^([0-9a-fA-F]{6})/g

/** Splits a line at its colour codes; `color` is lower-case hex, `null` for the normal text colour. */
export function parseClientLine(line: string) {
  const parts: { color: string | null; text: string }[] = []
  let color: string | null = null
  let last = 0
  for (const m of line.matchAll(CODE)) {
    if (m.index > last) parts.push({ color, text: line.slice(last, m.index) })
    const hex = m[1].toLowerCase()
    color = hex === '000000' ? null : hex
    last = m.index + m[0].length
  }
  if (last < line.length) parts.push({ color, text: line.slice(last) })
  return parts
}

/**
 * One line of client text with the game's `^RRGGBB` colour codes. The client draws on a white tooltip, so its
 * colours are tuned for that: `^000000` means "back to normal" (our text colour), `^FFFFFF` is used to hide filler
 * characters (stays invisible), anything else is mixed towards the text colour so it keeps its hue but reaches
 * readable contrast on both light and dark surfaces (`.ro-color` in index.css).
 */
export function ClientLine({ line }: { line: string }) {
  const parts = parseClientLine(line)
  if (parts.length === 0) return <br />
  return (
    <>
      {parts.map((p, i) =>
        p.color === null ? (
          <span key={i}>{p.text}</span>
        ) : p.color === 'ffffff' ? (
          <span key={i} className="text-transparent select-none" aria-hidden>
            {p.text}
          </span>
        ) : (
          <span key={i} className="ro-color" style={{ '--rc': `#${p.color}` } as CSSProperties}>
            {p.text}
          </span>
        ),
      )}
    </>
  )
}

export function ClientText({ lines }: { lines: string[] }) {
  return (
    <div className="grid gap-0.5 text-sm leading-relaxed text-secondary-foreground">
      {lines.map((l, i) => (
        <p key={i} className="min-h-[1lh]">
          <ClientLine line={l} />
        </p>
      ))}
    </div>
  )
}
