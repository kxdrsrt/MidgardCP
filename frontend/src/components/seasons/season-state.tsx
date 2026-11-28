import { useTranslation } from 'react-i18next'
import { Badge } from '@/components/ui/badge'

/** Running is the only state that asks for attention; the rest stay quiet. */
export function SeasonState({ state }: { state: string }) {
  const { t } = useTranslation()
  return (
    <Badge variant={state === 'running' ? 'default' : 'outline'} className={state === 'cancelled' ? 'text-muted-foreground' : undefined}>
      {state === 'running' && <span className="size-1.5 rounded-full bg-current motion-safe:animate-pulse" aria-hidden="true" />}
      {t(`seasons.state.${state}`)}
    </Badge>
  )
}
