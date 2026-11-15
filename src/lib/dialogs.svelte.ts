/**
 * Confirmation dialogs, asked inside the app.
 *
 * Two problems, one answer. `window.confirm` cannot be trusted in the Tauri
 * WebView — it returned `true` with no dialog shown and no click, so every
 * "are you sure?" answered itself, including the ones guarding permanent
 * deletion. And the native OS panel that replaced it looked nothing like the
 * rest of the app. An in-app modal fixes both: a real click decides, and it is
 * styled like everything else.
 *
 * `askHuman` resolves `false` unless a human actually chooses "yes", including
 * when no dialog host is mounted — a missing UI must never read as consent.
 */

import { i18n } from './i18n/index.svelte'

export interface AskOptions {
  title?: string
  okLabel?: string
  cancelLabel?: string
  /** Red confirm button, for anything that destroys data. */
  danger?: boolean
  /**
   * Timeout in milliseconds after which the confirmation automatically
   * resolves to `false` (fail-closed) and dismisses the dialog.
   * Defaults to 60,000 ms (60s) if danger === true.
   */
  timeoutMs?: number
}

export interface PendingConfirm extends Required<Omit<AskOptions, 'danger' | 'timeoutMs'>> {
  id: number
  message: string
  danger: boolean
  timeoutMs?: number
  timerId?: ReturnType<typeof setTimeout> | null
  resolve: (answer: boolean) => void
}

/** Questions waiting for an answer; the host renders the first. */
export const confirmState = $state<{ queue: PendingConfirm[]; hosts: number }>({
  queue: [],
  hosts: 0,
})

let nextId = 1
export const DEFAULT_CONFIRM_TIMEOUT_MS = 60_000

/** The dialog component calls this while it is mounted. */
export function registerConfirmHost(): () => void {
  confirmState.hosts += 1
  return () => {
    confirmState.hosts -= 1
    if (confirmState.hosts === 0) {
      // Nothing left to answer with: decline everything still waiting rather
      // than leaving callers hanging on a promise that can never settle.
      const orphaned = confirmState.queue.splice(0, confirmState.queue.length)
      for (const item of orphaned) {
        if (item.timerId) clearTimeout(item.timerId)
        item.resolve(false)
      }
    }
  }
}

export function askHuman(message: string, opts: AskOptions = {}): Promise<boolean> {
  if (confirmState.hosts === 0) {
    console.error('[omni] không có hộp thoại xác nhận nào được gắn — coi như TỪ CHỐI:', message)
    return Promise.resolve(false)
  }

  const timeoutMs = opts.timeoutMs ?? (opts.danger ? DEFAULT_CONFIRM_TIMEOUT_MS : undefined)

  return new Promise<boolean>((resolve) => {
    const id = nextId++
    let timerId: ReturnType<typeof setTimeout> | null = null

    if (typeof timeoutMs === 'number' && timeoutMs > 0) {
      timerId = setTimeout(() => {
        console.warn(`[omni] Yêu cầu xác nhận đã quá hạn (${timeoutMs / 1000}s) — Tự động TỪ CHỐI:`, message)
        answerConfirm(id, false)
      }, timeoutMs)
    }

    const wrappedResolve = (answer: boolean) => {
      if (timerId !== null) {
        clearTimeout(timerId)
        timerId = null
      }
      resolve(answer)
    }

    confirmState.queue.push({
      id,
      message,
      title: opts.title ?? i18n.t('dialogs.confirm_title'),
      okLabel: opts.okLabel ?? i18n.t('dialogs.ok'),
      cancelLabel: opts.cancelLabel ?? i18n.t('dialogs.cancel'),
      danger: opts.danger ?? false,
      timeoutMs,
      timerId,
      resolve: wrappedResolve,
    })
  })
}

/** Answer the question on screen. Used by the dialog component only. */
export function answerConfirm(id: number, answer: boolean) {
  const index = confirmState.queue.findIndex((q) => q.id === id)
  if (index === -1) return
  const [item] = confirmState.queue.splice(index, 1)
  item.resolve(answer)
}
