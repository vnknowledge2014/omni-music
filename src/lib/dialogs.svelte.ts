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

export interface AskOptions {
  title?: string
  okLabel?: string
  cancelLabel?: string
  /** Red confirm button, for anything that destroys data. */
  danger?: boolean
}

export interface PendingConfirm extends Required<Omit<AskOptions, 'danger'>> {
  id: number
  message: string
  danger: boolean
  resolve: (answer: boolean) => void
}

/** Questions waiting for an answer; the host renders the first. */
export const confirmState = $state<{ queue: PendingConfirm[]; hosts: number }>({
  queue: [],
  hosts: 0,
})

let nextId = 1

/** The dialog component calls this while it is mounted. */
export function registerConfirmHost(): () => void {
  confirmState.hosts += 1
  return () => {
    confirmState.hosts -= 1
    if (confirmState.hosts === 0) {
      // Nothing left to answer with: decline everything still waiting rather
      // than leaving callers hanging on a promise that can never settle.
      const orphaned = confirmState.queue.splice(0, confirmState.queue.length)
      for (const item of orphaned) item.resolve(false)
    }
  }
}

export function askHuman(message: string, opts: AskOptions = {}): Promise<boolean> {
  if (confirmState.hosts === 0) {
    console.error('[omni] không có hộp thoại xác nhận nào được gắn — coi như TỪ CHỐI:', message)
    return Promise.resolve(false)
  }
  return new Promise<boolean>((resolve) => {
    confirmState.queue.push({
      id: nextId++,
      message,
      title: opts.title ?? 'Xác nhận',
      okLabel: opts.okLabel ?? 'Đồng ý',
      cancelLabel: opts.cancelLabel ?? 'Huỷ',
      danger: opts.danger ?? false,
      resolve,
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
