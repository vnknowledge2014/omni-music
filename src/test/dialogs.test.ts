import { describe, it, expect, vi, beforeEach, afterEach } from 'vitest'
import { askHuman, confirmState, registerConfirmHost, answerConfirm } from '../lib/dialogs.svelte.ts'

describe('askHuman 60s fail-closed timeout', () => {
  let unregister: () => void

  beforeEach(() => {
    vi.useFakeTimers()
    confirmState.queue = []
    confirmState.hosts = 0
    unregister = registerConfirmHost()
  })

  afterEach(() => {
    unregister()
    confirmState.queue = []
    confirmState.hosts = 0
    vi.useRealTimers()
  })

  it('automatically resolves false and removes item after 60 seconds for danger=true', async () => {
    const promise = askHuman('Test destructive message', { danger: true })
    expect(confirmState.queue.length).toBe(1)

    // Advance 59 seconds: should still be pending
    vi.advanceTimersByTime(59_000)
    expect(confirmState.queue.length).toBe(1)

    // Advance past 60 seconds: should fail-closed
    vi.advanceTimersByTime(1_500)
    const result = await promise
    expect(result).toBe(false)
    expect(confirmState.queue.length).toBe(0)
  })

  it('clears timer and resolves true if user clicks confirm before 60 seconds', async () => {
    const promise = askHuman('Test confirm', { danger: true })
    expect(confirmState.queue.length).toBe(1)

    answerConfirm(confirmState.queue[0].id, true)
    const result = await promise
    expect(result).toBe(true)
    expect(confirmState.queue.length).toBe(0)
  })

  it('resolves false if host unregisters while request is pending', async () => {
    const promise = askHuman('Test unregister', { danger: true })
    expect(confirmState.queue.length).toBe(1)

    unregister()
    const result = await promise
    expect(result).toBe(false)
    expect(confirmState.queue.length).toBe(0)
  })

  it('queues multiple back-to-back danger prompts in FIFO order and resolves each independently', async () => {
    const p1 = askHuman('Delete playlist A?', { danger: true })
    const p2 = askHuman('Delete playlist B?', { danger: true })
    expect(confirmState.queue.length).toBe(2)
    expect(confirmState.queue[0].message).toBe('Delete playlist A?')
    expect(confirmState.queue[1].message).toBe('Delete playlist B?')

    answerConfirm(confirmState.queue[0].id, false)
    expect(await p1).toBe(false)
    expect(confirmState.queue.length).toBe(1)
    expect(confirmState.queue[0].message).toBe('Delete playlist B?')

    answerConfirm(confirmState.queue[0].id, true)
    expect(await p2).toBe(true)
    expect(confirmState.queue.length).toBe(0)
  })
})
