import { createFileRoute, redirect } from '@tanstack/react-router'

// Castles live in the WoE tab of the rankings page now; old links keep working.
export const Route = createFileRoute('/castles')({
  beforeLoad: () => {
    throw redirect({ to: '/rankings', search: { kind: 'woe' }, replace: true })
  },
})
