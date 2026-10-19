/**
 * Tests for the toast system, in particular the deduplication that keeps a
 * batch failure (e.g. all 10 EQ bands) from stacking ten identical toasts.
 */
import { describe, it, expect, beforeEach, vi } from 'vitest'
import { toasts } from '../lib/toastState.svelte'

describe('toasts', () => {
  beforeEach(() => {
    for (const t of [...toasts.items]) toasts.dismiss(t.id)
  })

  it('starts empty', () => {
    expect(toasts.items).toHaveLength(0)
  })

  it('adds one toast per distinct message', () => {
    toasts.error('a')
    toasts.error('b')
    expect(toasts.items).toHaveLength(2)
  })

  it('collapses repeats of the same message', () => {
    // A 10-band EQ push that fails would otherwise produce 10 toasts.
    for (let i = 0; i < 10; i++) toasts.error('Không thực hiện được: áp dụng EQ')
    expect(toasts.items).toHaveLength(1)
  })

  it('returns the same id when deduplicating', () => {
    const first = toasts.error('same')
    const second = toasts.error('same')
    expect(second).toBe(first)
  })

  it('treats different kinds with equal text as distinct', () => {
    toasts.info('hello')
    toasts.error('hello')
    expect(toasts.items).toHaveLength(2)
  })

  it('dismiss removes only the target', () => {
    const a = toasts.error('a')
    toasts.error('b')
    toasts.dismiss(a)
    expect(toasts.items.map((t) => t.message)).toEqual(['b'])
  })

  it('auto-dismisses after the ttl', () => {
    vi.useFakeTimers()
    try {
      toasts.success('bye')
      expect(toasts.items).toHaveLength(1)
      vi.advanceTimersByTime(4001)
      expect(toasts.items).toHaveLength(0)
    } finally {
      vi.useRealTimers()
    }
  })

  it('errors linger longer than info', () => {
    vi.useFakeTimers()
    try {
      toasts.info('i')
      toasts.error('e')
      vi.advanceTimersByTime(4001)
      expect(toasts.items.map((t) => t.kind)).toEqual(['error'])
      vi.advanceTimersByTime(4001)
      expect(toasts.items).toHaveLength(0)
    } finally {
      vi.useRealTimers()
    }
  })

  it('a repeat refreshes the lifetime instead of expiring early', () => {
    vi.useFakeTimers()
    try {
      toasts.error('keep me')
      vi.advanceTimersByTime(6000)
      toasts.error('keep me') // repeat at t=6s
      vi.advanceTimersByTime(6000) // t=12s, but only 6s since the refresh
      expect(toasts.items).toHaveLength(1)
      vi.advanceTimersByTime(3000)
      expect(toasts.items).toHaveLength(0)
    } finally {
      vi.useRealTimers()
    }
  })
})
