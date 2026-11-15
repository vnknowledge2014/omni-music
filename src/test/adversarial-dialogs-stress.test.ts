import { describe, it, expect, vi, beforeEach, afterEach } from 'vitest'
import {
  askHuman,
  confirmState,
  registerConfirmHost,
  answerConfirm,
  DEFAULT_CONFIRM_TIMEOUT_MS,
} from '../lib/dialogs.svelte.ts'
import { DESKTOP_ONLY_COMMANDS, getDesktopOnlyMessage, isDesktopOnly } from '../lib/hostCapabilities'
import { isTauri, call, BackendError } from '../lib/backend'

describe('Adversarial Stress Test: askHuman Fail-Closed Timeout & Concurrency (G4)', () => {
  let unregister: (() => void) | null = null

  beforeEach(() => {
    vi.useFakeTimers()
    confirmState.hosts = 0
    confirmState.queue = []
    unregister = registerConfirmHost()
  })

  afterEach(() => {
    if (unregister) {
      unregister()
      unregister = null
    }
    confirmState.hosts = 0
    confirmState.queue = []
    vi.useRealTimers()
  })

  it('handles 100 concurrent unhandled destructive confirmation requests with strict 60s fail-closed timeout', async () => {
    const COUNT = 100
    const promises: Promise<boolean>[] = []

    for (let i = 0; i < COUNT; i++) {
      promises.push(askHuman(`Destructive deletion batch #${i}`, { danger: true }))
    }

    expect(confirmState.queue.length).toBe(COUNT)

    // At 59,999ms (1ms before timeout), all 100 requests must remain pending in queue
    vi.advanceTimersByTime(DEFAULT_CONFIRM_TIMEOUT_MS - 1)
    expect(confirmState.queue.length).toBe(COUNT)

    // Advance 2ms (crossing the 60,000ms boundary)
    vi.advanceTimersByTime(2)

    const results = await Promise.all(promises)

    // Every single unhandled request MUST resolve to false (fail-closed)
    expect(results.length).toBe(COUNT)
    expect(results.every((r) => r === false)).toBe(true)

    // The entire queue must be cleanly emptied
    expect(confirmState.queue.length).toBe(0)
  })

  it('correctly handles interleaved answers, custom timeouts, and unhandled requests under concurrency', async () => {
    const promises: Promise<{ id: number; result: boolean }>[] = []

    // 10 requests with default danger=true (60s)
    for (let i = 0; i < 10; i++) {
      const p = askHuman(`Danger action ${i}`, { danger: true }).then((result) => ({ id: i, result }))
      promises.push(p)
    }

    // 5 requests with custom short timeout (15s)
    for (let i = 10; i < 15; i++) {
      const p = askHuman(`Short timeout action ${i}`, { timeoutMs: 15_000 }).then((result) => ({ id: i, result }))
      promises.push(p)
    }

    expect(confirmState.queue.length).toBe(15)

    // At t = 5s: manually confirm requests 0, 1, 2 with true
    vi.advanceTimersByTime(5_000)
    for (let i = 0; i < 3; i++) {
      answerConfirm(confirmState.queue[0].id, true)
    }
    expect(confirmState.queue.length).toBe(12)

    // At t = 10s: manually reject requests 3, 4 with false
    vi.advanceTimersByTime(5_000)
    for (let i = 0; i < 2; i++) {
      answerConfirm(confirmState.queue[0].id, false)
    }
    expect(confirmState.queue.length).toBe(10)

    // At t = 15.001s: short timeout requests (10..14) must auto-timeout to false
    vi.advanceTimersByTime(5_001)
    expect(confirmState.queue.length).toBe(5) // Remaining 5 danger requests

    // At t = 60.001s: remaining 5 danger requests must auto-timeout to false
    vi.advanceTimersByTime(45_000)
    expect(confirmState.queue.length).toBe(0)

    const results = await Promise.all(promises)
    expect(results.length).toBe(15)

    // Verify individual outcomes
    const resultMap = new Map(results.map((r) => [r.id, r.result]))
    expect(resultMap.get(0)).toBe(true)
    expect(resultMap.get(1)).toBe(true)
    expect(resultMap.get(2)).toBe(true)
    expect(resultMap.get(3)).toBe(false)
    expect(resultMap.get(4)).toBe(false)
    for (let i = 5; i < 15; i++) {
      expect(resultMap.get(i)).toBe(false)
    }
  })

  it('immediately fails-closed all 50 queued requests when confirmation host unregisters', async () => {
    const COUNT = 50
    const promises: Promise<boolean>[] = []

    for (let i = 0; i < COUNT; i++) {
      promises.push(askHuman(`Host unregister stress #${i}`, { danger: true }))
    }

    expect(confirmState.queue.length).toBe(COUNT)

    // Host unmounts / unregisters before timer expires
    if (unregister) {
      unregister()
      unregister = null
    }

    const results = await Promise.all(promises)
    expect(results.every((r) => r === false)).toBe(true)
    expect(confirmState.queue.length).toBe(0)

    // Advance timers way into the future; no timers should fire or crash
    vi.advanceTimersByTime(120_000)
  })

  it('immediately returns false if askHuman is invoked with zero mounted hosts', async () => {
    // Unregister the test host
    if (unregister) {
      unregister()
      unregister = null
    }
    expect(confirmState.hosts).toBe(0)

    const result = await askHuman('No host available', { danger: true })
    expect(result).toBe(false)
    expect(confirmState.queue.length).toBe(0)
  })

  it('is idempotent against duplicate answers or invalid ids', async () => {
    const promise = askHuman('Idempotency test', { danger: true })
    const item = confirmState.queue[0]
    expect(item).toBeDefined()

    // First answer resolves correctly
    answerConfirm(item.id, true)
    const res1 = await promise
    expect(res1).toBe(true)
    expect(confirmState.queue.length).toBe(0)

    // Repeated answers to the same id must be safe no-ops
    expect(() => answerConfirm(item.id, false)).not.toThrow()
    expect(() => answerConfirm(999999, true)).not.toThrow()
    expect(confirmState.queue.length).toBe(0)
  })
})

describe('Adversarial Stress Test: Remote LAN Web Client Capability Restrictions (G4)', () => {
  it('strictly designates sensitive destructive and OS-level operations as desktop-only', () => {
    const sensitiveCommands = [
      'scan_folder',
      'remove_library_folder',
      'install_siri_shortcut',
      'import_files',
      'delete_track',
      'fix_metadata',
      'set_lan_access',
      'set_api_key',
      'has_api_key',
      'audio_play',
      'audio_pause',
      'shazam_recognize',
      'shazam_stop',
      'start_pairing_cmd',
    ]

    for (const cmd of sensitiveCommands) {
      expect(isDesktopOnly(cmd)).toBe(true)
      expect(DESKTOP_ONLY_COMMANDS).toContain(cmd)
    }
  })

  it('rejects web client execution of desktop-only commands via backend call() simulation', async () => {
    expect(isTauri()).toBe(false)

    const originalFetch = globalThis.fetch
    const fetchSpy = vi.fn(async () => ({ ok: true, status: 200, json: async () => ({}) }))
    globalThis.fetch = fetchSpy as any

    try {
      await expect(call('scan_folder')).rejects.toThrowError(BackendError)
      await expect(call('scan_folder')).rejects.toMatchObject({
        name: 'BackendError',
        status: 403,
        message: getDesktopOnlyMessage(),
      })

      await expect(call('remove_library_folder', { folderId: '123' })).rejects.toMatchObject({
        name: 'BackendError',
        status: 403,
        message: getDesktopOnlyMessage(),
      })

      await expect(call('install_siri_shortcut')).rejects.toMatchObject({
        name: 'BackendError',
        status: 403,
        message: getDesktopOnlyMessage(),
      })

      expect(fetchSpy).not.toHaveBeenCalled()
    } finally {
      globalThis.fetch = originalFetch
    }
  })
})
