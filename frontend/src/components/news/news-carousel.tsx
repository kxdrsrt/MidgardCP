import { Link } from '@tanstack/react-router'
import { ChevronLeft, ChevronRight, Pin } from 'lucide-react'
import { useCallback, useEffect, useMemo, useRef, useState } from 'react'
import { useTranslation } from 'react-i18next'
import { Badge } from '@/components/ui/badge'
import { Button } from '@/components/ui/button'
import { type News, useDate } from '@/lib/news'
import { useRealm } from '@/lib/realm'
import { cn } from '@/lib/utils'

const AUTOPLAY_MS = 8000

function plainText(html: string) {
  const doc = new DOMParser().parseFromString(html, 'text/html')
  doc.querySelectorAll('h1, h2, h3, h4, li, p, th, td').forEach((el) => el.append(' '))
  return (doc.body.textContent ?? '').replace(/\s+/g, ' ').trim()
}

/**
 * The latest news as slides you can swipe or step through (arrow buttons, dots, the keyboard). It moves on by itself every
 * few seconds, but never while the pointer or the keyboard focus is inside, and not at all with "reduce motion".
 */
export function NewsCarousel({ items, className }: { items: News[]; className?: string }) {
  const { t } = useTranslation()
  const date = useDate()
  const realms = useRealm().realms
  const track = useRef<HTMLUListElement>(null)
  const [index, setIndex] = useState(0)
  const [paused, setPaused] = useState(false)
  const count = items.length

  const go = useCallback(
    (to: number) => {
      const el = track.current
      if (!el || count === 0) return
      const i = (to + count) % count
      const slide = el.children[i] as HTMLElement | undefined
      el.scrollTo({ left: slide?.offsetLeft ?? 0, behavior: matchMedia('(prefers-reduced-motion: reduce)').matches ? 'auto' : 'smooth' })
      setIndex(i)
    },
    [count],
  )

  // Follow manual scrolling (swipe) so the dots and the next step start from the slide that is really in view.
  useEffect(() => {
    const el = track.current
    if (!el) return
    let raf = 0
    const onScroll = () => {
      cancelAnimationFrame(raf)
      raf = requestAnimationFrame(() => {
        const w = el.clientWidth || 1
        setIndex(Math.min(count - 1, Math.max(0, Math.round(el.scrollLeft / w))))
      })
    }
    el.addEventListener('scroll', onScroll, { passive: true })
    return () => {
      cancelAnimationFrame(raf)
      el.removeEventListener('scroll', onScroll)
    }
  }, [count])

  useEffect(() => {
    if (paused || count < 2 || matchMedia('(prefers-reduced-motion: reduce)').matches) return
    const id = setInterval(() => go(index + 1), AUTOPLAY_MS)
    return () => clearInterval(id)
  }, [paused, count, index, go])

  const excerpts = useMemo(() => items.map((n) => plainText(n.html)), [items])
  if (count === 0) return null

  return (
    <section
      className={cn('grid gap-3', className)}
      aria-roledescription="carousel"
      aria-label={t('news.title')}
      onMouseEnter={() => setPaused(true)}
      onMouseLeave={() => setPaused(false)}
      onFocusCapture={() => setPaused(true)}
      onBlurCapture={() => setPaused(false)}
      onKeyDown={(e) => {
        if (e.key === 'ArrowLeft') go(index - 1)
        if (e.key === 'ArrowRight') go(index + 1)
      }}
    >
      <ul ref={track} className="flex snap-x snap-mandatory overflow-x-auto rounded-2xl border bg-card [scrollbar-width:none] [&::-webkit-scrollbar]:hidden">
        {items.map((n, i) => {
          const realmName = n.realm ? (realms.find((r) => r.id === n.realm)?.name ?? n.realm) : null
          return (
            <li key={n.id} className="relative grid min-w-full snap-start content-center gap-2 px-6 py-7 sm:px-10 sm:py-9" aria-roledescription="slide" aria-label={`${i + 1} / ${count}`}>
              <div className="flex flex-wrap items-center gap-2 text-xs text-muted-foreground">
                {n.pinned && (
                  <span className="inline-flex items-center gap-1 font-medium text-accent-ink">
                    <Pin className="size-3.5" aria-hidden /> {t('news.pinned')}
                  </span>
                )}
                <time dateTime={n.published_at ?? undefined}>{date(n.published_at)}</time>
                {realmName && <Badge variant="outline">{realmName}</Badge>}
              </div>
              <h3 className="text-xl font-semibold text-balance sm:text-2xl">
                <Link to="/news/$id" params={{ id: String(n.id) }} className="outline-none after:absolute after:inset-0 after:content-[''] hover:underline focus-visible:underline underline-offset-4">
                  {n.title}
                </Link>
              </h3>
              <p className="line-clamp-3 max-w-3xl text-muted-foreground">{excerpts[i]}</p>
            </li>
          )
        })}
      </ul>
      {count > 1 && (
        <div className="flex items-center justify-between gap-3">
          <div className="flex items-center gap-1.5" role="group" aria-label={t('news.slides')}>
            {items.map((n, i) => (
              <button
                key={n.id}
                type="button"
                aria-label={`${i + 1} / ${count}`}
                aria-current={i === index}
                onClick={() => go(i)}
                className={cn('h-2 rounded-full transition-all outline-none focus-visible:ring-[3px] focus-visible:ring-ring/50', i === index ? 'w-6 bg-accent-ink' : 'w-2 bg-border hover:bg-muted-foreground')}
              />
            ))}
          </div>
          <div className="flex gap-1">
            <Button type="button" variant="outline" size="icon-sm" aria-label={t('news.previous')} onClick={() => go(index - 1)}>
              <ChevronLeft />
            </Button>
            <Button type="button" variant="outline" size="icon-sm" aria-label={t('news.next')} onClick={() => go(index + 1)}>
              <ChevronRight />
            </Button>
          </div>
        </div>
      )}
    </section>
  )
}
