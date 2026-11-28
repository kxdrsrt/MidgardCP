import { cn } from '@/lib/utils'

/**
 * On/off switch (HIG toggles: for settings that take effect at once). A native button with `role="switch"`, so it
 * works with keyboard and screen readers; the thumb slides with a short, critically damped transition.
 */
export function Switch({ checked, onChange, disabled, id, labelledBy, describedBy }: { checked: boolean; onChange: (v: boolean) => void; disabled?: boolean; id?: string; labelledBy?: string; describedBy?: string }) {
  return (
    <button
      id={id}
      type="button"
      role="switch"
      aria-checked={checked}
      aria-labelledby={labelledBy}
      aria-describedby={describedBy}
      disabled={disabled}
      data-slot="segment"
      onClick={() => onChange(!checked)}
      className={cn(
        'relative inline-flex h-7 w-12 shrink-0 items-center rounded-full outline-none transition-colors duration-200 ease-out',
        'focus-visible:ring-[3px] focus-visible:ring-ring/50 disabled:opacity-50',
        checked ? 'bg-primary' : 'bg-input',
      )}
    >
      <span
        aria-hidden
        className={cn(
          'inline-block size-6 rounded-full bg-white shadow-sm transition-transform duration-200 ease-out',
          checked ? 'translate-x-[22px]' : 'translate-x-0.5',
        )}
      />
    </button>
  )
}
