import { useMutation, useQueryClient } from '@tanstack/react-query'
import { createFileRoute } from '@tanstack/react-router'
import { useEffect } from 'react'
import { useTranslation } from 'react-i18next'
import { Notice, Page } from '@/components/form'
import { post } from '@/lib/api'
import { sessionKey } from '@/lib/session'

export const Route = createFileRoute('/verify')({
  validateSearch: (s: Record<string, unknown>) => ({ token: typeof s.token === 'string' ? s.token : '' }),
  component: Verify,
})

function Verify() {
  const { t } = useTranslation()
  const { token } = Route.useSearch()
  const qc = useQueryClient()
  const verify = useMutation({
    mutationFn: () => post('/auth/verify-email', { token }),
    onSuccess: () => qc.invalidateQueries({ queryKey: sessionKey }),
  })
  const { mutate } = verify
  useEffect(() => {
    if (token) mutate()
  }, [token, mutate])
  return (
    <Page title={t('auth.verifyTitle')} narrow>
      {verify.isPending && <p>{t('common.loading')}</p>}
      {verify.isSuccess && <Notice>{t('auth.verifyOk')}</Notice>}
      {(verify.isError || !token) && <Notice>{t('auth.verifyBad')}</Notice>}
    </Page>
  )
}
