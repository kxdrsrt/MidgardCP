import { createFileRoute } from '@tanstack/react-router'
import { FormError } from '@/components/form'
import { Loading } from '@/components/loading'
import { usePage } from '@/lib/content'

export const Route = createFileRoute('/p/$slug')({ component: StaticPage })

function StaticPage() {
  const { slug } = Route.useParams()
  const q = usePage(slug)
  return (
    <article className="mx-auto grid w-full max-w-2xl gap-6">
      {q.isPending && <Loading rows={6} />}
      <FormError error={q.error} />
      {q.data && (
        <>
          <h1 className="text-3xl font-semibold sm:text-4xl">{q.data.title}</h1>
          <div className="article" dangerouslySetInnerHTML={{ __html: q.data.html }} />
        </>
      )}
    </article>
  )
}
