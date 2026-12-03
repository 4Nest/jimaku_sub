import { PLATFORM_META } from '@/lib/format'
import { cn } from '@/lib/utils'

export function PlatformBadge({
  platform,
  className,
}: {
  platform: string
  className?: string
}) {
  const key = platform.toLowerCase()
  const meta = PLATFORM_META[key] || {
    label: platform,
    dot: 'bg-zinc-500',
    badge: 'bg-muted text-muted-foreground border-border',
  }
  return (
    <span
      className={cn(
        'inline-flex items-center gap-1.5 rounded-md border px-2 py-0.5 text-xs font-medium whitespace-nowrap',
        meta.badge,
        className
      )}
    >
      <span className={cn('h-1.5 w-1.5 rounded-full shrink-0', meta.dot)} />
      {meta.label}
    </span>
  )
}
