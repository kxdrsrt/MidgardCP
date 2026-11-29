import type { ReactNode } from 'react'
import { useTranslation } from 'react-i18next'
import { Alert, AlertDescription } from '@/components/ui/alert'
import { Input } from '@/components/ui/input'
import { Label } from '@/components/ui/label'
import { errorText } from '@/i18n'

export function Field(props: {
  id: string
  label: string
  type?: string
  value: string
  onChange: (v: string) => void
  autoComplete?: string
  hint?: ReactNode
  required?: boolean
  /** Marks the label with a star (what must be filled in). */
  star?: boolean
  inputMode?: 'numeric' | 'text' | 'email'
}) {
  return (
    <div className="grid gap-1.5">
      <Label htmlFor={props.id}>
        {props.label}
        {props.star && (
          <span className="text-destructive" aria-hidden="true">
            {' '}*
          </span>
        )}
      </Label>
      <Input
        id={props.id}
        type={props.type ?? 'text'}
        value={props.value}
        onChange={(e) => props.onChange(e.target.value)}
        autoComplete={props.autoComplete}
        required={props.required ?? true}
        inputMode={props.inputMode}
        aria-describedby={props.hint ? `${props.id}-hint` : undefined}
      />
      {props.hint && (
        <p id={`${props.id}-hint`} className="text-xs text-muted-foreground">
          {props.hint}
        </p>
      )}
    </div>
  )
}

export function FormError({ error }: { error: unknown }) {
  const { t } = useTranslation()
  if (!error) return null
  return (
    <Alert variant="destructive" role="alert">
      <AlertDescription>{errorText(t, error)}</AlertDescription>
    </Alert>
  )
}

export function Notice({ children }: { children: ReactNode }) {
  return (
    <Alert role="status">
      <AlertDescription>{children}</AlertDescription>
    </Alert>
  )
}

export function Page({ title, children, narrow, wide }: { title: string; children: ReactNode; narrow?: boolean; wide?: boolean }) {
  return (
    <section className={narrow ? 'mx-auto w-full max-w-md' : wide ? 'mx-auto w-full max-w-6xl' : 'mx-auto w-full max-w-4xl'}>
      <h1 className="mb-6 text-2xl font-semibold tracking-tight">{title}</h1>
      <div className="grid grid-cols-1 gap-6">{children}</div>
    </section>
  )
}
