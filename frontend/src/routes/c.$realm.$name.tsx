import { CharacterPicture } from '@/components/character-picture'
import { useQuery } from '@tanstack/react-query'
import { createFileRoute } from '@tanstack/react-router'
import { useTranslation } from 'react-i18next'
import { EquipmentList } from '@/components/equipment-list'
import { FormError } from '@/components/form'
import { GuildEmblem } from '@/components/guild-emblem'
import { Loading } from '@/components/loading'
import { Badge } from '@/components/ui/badge'
import { Card, CardContent, CardHeader, CardTitle } from '@/components/ui/card'
import { api } from '@/lib/api'
import { useRealm } from '@/lib/realm'
import type { Schemas } from '@/lib/session'

export const Route = createFileRoute('/c/$realm/$name')({ component: Profile })

function Profile() {
  const { t } = useTranslation()
  const { realm, name } = Route.useParams()
  const realmName = useRealm().realms.find((r) => r.id === realm)?.name ?? realm
  const q = useQuery({
    queryKey: ['profile', realm, name],
    queryFn: () => api<Schemas['ProfileView']>(`/realms/${realm}/profiles/${encodeURIComponent(name)}`),
    retry: false,
  })
  const p = q.data
  return (
    <section className="mx-auto grid w-full max-w-2xl gap-6">
      {q.isPending && <Loading rows={4} />}
      {q.isError && (
        <div className="grid gap-2">
          <h1 className="text-2xl font-semibold">{name}</h1>
          <p className="text-muted-foreground">{t('profile.notPublic')}</p>
        </div>
      )}
      {p && (
        <>
          <header className="flex flex-col-reverse items-start gap-4 sm:flex-row sm:items-end">
            <div className="grid min-w-0 flex-1 gap-2">
              <p className="text-sm text-muted-foreground">{realmName}</p>
              <h1 className="flex flex-wrap items-center gap-3 text-3xl font-semibold sm:text-4xl">
                {p.name}
                {p.online && <Badge className="bg-success text-background">{t('games.online')}</Badge>}
              </h1>
              <p className="text-lg text-muted-foreground">
                {p.class_name} · <span className="tabular-nums">{t('profile.levels', { base: p.base_level, job: p.job_level })}</span>
              </p>
              {p.guild && (
                <p className="inline-flex items-center gap-2">
                  <GuildEmblem realm={realm} guildId={p.guild.id} emblemId={p.guild.emblem_id} />
                  <span>{p.guild.name}</span>
                </p>
              )}
            </div>
            <CharacterPicture src={`/api/v1/realms/${realm}/profiles/${encodeURIComponent(p.name)}/look`} alt={t('chars.picture', { name: p.name })} turnable />
          </header>
          {p.equipment && (
            <Card>
              <CardHeader><CardTitle className="text-base">{t('chars.equipment')}</CardTitle></CardHeader>
              <CardContent className="text-sm">
                <EquipmentList items={p.equipment} />
              </CardContent>
            </Card>
          )}
        </>
      )}
      <FormError error={q.isError && (q.error as { status?: number }).status !== 404 ? q.error : null} />
    </section>
  )
}
