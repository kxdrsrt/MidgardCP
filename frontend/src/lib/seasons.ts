import { useTranslation } from 'react-i18next'
import type { Schemas } from '@/lib/session'

export type Season = Schemas['SeasonView']

/** "3. Dez., 20:00" in the reader's language and zone. */
export function useDateTime() {
  const { i18n } = useTranslation()
  const f = new Intl.DateTimeFormat(i18n.language, { dateStyle: 'medium', timeStyle: 'short' })
  return (iso: string) => f.format(new Date(iso))
}

/** The heading over the value column: level, MVP kills or PvP kills. */
export function useMetricLabel() {
  const { t } = useTranslation()
  return (metric: string) => t(`seasons.metric.${metric}`)
}

/** `<input type="datetime-local">` value for an RFC 3339 time, in the browser's zone. */
export function toLocalInput(iso: string) {
  const d = new Date(iso)
  const p = (n: number) => String(n).padStart(2, '0')
  return `${d.getFullYear()}-${p(d.getMonth() + 1)}-${p(d.getDate())}T${p(d.getHours())}:${p(d.getMinutes())}`
}

/** RFC 3339 (UTC) for a `datetime-local` value read in the browser's zone. */
export function fromLocalInput(v: string) {
  const d = new Date(v)
  return Number.isNaN(d.getTime()) ? '' : d.toISOString()
}
