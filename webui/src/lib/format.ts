export function fmtSize(bytes: number | null | undefined): string {
  if (bytes === null || bytes === undefined) return '—'
  if (bytes < 1024) return `${bytes} B`
  const kb = bytes / 1024
  if (kb < 1024) return `${kb.toFixed(0)} KB`
  return `${(kb / 1024).toFixed(2)} MB`
}

export function fmtTime(iso: string | null | undefined): string {
  if (!iso) return '—'
  const d = new Date(iso)
  if (Number.isNaN(d.getTime())) return iso
  return d.toLocaleString('zh-CN', {
    month: '2-digit',
    day: '2-digit',
    hour: '2-digit',
    minute: '2-digit',
    hour12: false,
  })
}

export function fmtClockTime(iso: string | null | undefined): string {
  if (!iso) return '—'
  const d = new Date(iso)
  if (Number.isNaN(d.getTime())) return iso
  return d.toLocaleTimeString('zh-CN', {
    hour: '2-digit',
    minute: '2-digit',
    hour12: false,
  })
}

export function fmtInterval(sec: number | null | undefined): string {
  const n = Number(sec)
  if (!Number.isFinite(n) || n <= 0) return '—'
  if (n % 86400 === 0) return `${n / 86400} 天`
  if (n % 3600 === 0) return `${n / 3600} 小时`
  if (n % 60 === 0) return `${n / 60} 分钟`
  return `${n} 秒`
}

export function fmtIntervalShort(sec: number | null | undefined): string {
  const n = Number(sec)
  if (!Number.isFinite(n) || n <= 0) return '—'
  if (n % 86400 === 0) return `${n / 86400}d`
  if (n % 3600 === 0) return `${n / 3600}h`
  if (n % 60 === 0) return `${n / 60}m`
  return `${n}s`
}

export const PLATFORM_META: Record<
  string,
  { label: string; dot: string; badge: string }
> = {
  netflix: {
    label: 'Netflix',
    dot: 'bg-red-600 dark:bg-red-500',
    badge: 'bg-red-500/10 text-red-700 dark:text-red-400 border-red-500/20',
  },
  amazon: {
    label: 'Amazon',
    dot: 'bg-sky-600 dark:bg-sky-400',
    badge: 'bg-sky-500/10 text-sky-700 dark:text-sky-400 border-sky-500/20',
  },
  tver: {
    label: 'TVer',
    dot: 'bg-blue-600 dark:bg-blue-400',
    badge: 'bg-blue-500/10 text-blue-700 dark:text-blue-400 border-blue-500/20',
  },
  abema: {
    label: 'ABEMA',
    dot: 'bg-emerald-600 dark:bg-emerald-400',
    badge: 'bg-emerald-500/10 text-emerald-700 dark:text-emerald-400 border-emerald-500/20',
  },
  goindex: {
    label: 'GoIndex',
    dot: 'bg-amber-600 dark:bg-amber-400',
    badge: 'bg-amber-500/10 text-amber-700 dark:text-amber-400 border-amber-500/20',
  },
  jimaku: {
    label: 'Jimaku',
    dot: 'bg-zinc-700 dark:bg-zinc-300',
    badge: 'bg-zinc-500/10 text-zinc-700 dark:text-zinc-300 border-zinc-500/20',
  },
}
