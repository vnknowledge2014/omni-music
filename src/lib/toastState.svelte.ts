/**
 * Application-wide toast notifications.
 *
 * Replaces the blocking `window.alert()` calls that were scattered across the
 * views: alert() freezes the whole WebView (audio position events queue up
 * behind it) and cannot be styled or auto-dismissed.
 */
export type ToastKind = 'info' | 'success' | 'error'

export interface Toast {
  id: number
  kind: ToastKind
  message: string
}

let nextId = 1
let items: Toast[] = $state([])

const timers = new Map<number, ReturnType<typeof setTimeout>>()

function push(kind: ToastKind, message: string, ttlMs: number) {
  // Deduplicate: batch operations (e.g. pushing all 10 EQ bands) fail as a
  // group and would otherwise stack ten identical toasts. Refresh the existing
  // one's lifetime instead.
  const existing = items.find((t) => t.kind === kind && t.message === message)
  if (existing) {
    const prev = timers.get(existing.id)
    if (prev) clearTimeout(prev)
    timers.set(
      existing.id,
      setTimeout(() => dismiss(existing.id), ttlMs),
    )
    return existing.id
  }

  const id = nextId++
  items = [...items, { id, kind, message }]
  timers.set(
    id,
    setTimeout(() => dismiss(id), ttlMs),
  )
  return id
}

function dismiss(id: number) {
  const t = timers.get(id)
  if (t) {
    clearTimeout(t)
    timers.delete(id)
  }
  items = items.filter((t) => t.id !== id)
}

export const toasts = {
  get items() {
    return items
  },
  info: (message: string) => push('info', message, 4000),
  success: (message: string) => push('success', message, 4000),
  /** Errors linger longer — they usually need reading. */
  error: (message: string) => push('error', message, 8000),
  dismiss,
}
