import { describe, it, expect, beforeEach, afterEach, vi } from 'vitest'
import {
  BackendError,
  call,
  setAuthToken,
  consumePendingAuthFailure,
  __resetTransport,
} from '../lib/backend'

describe('backend transport resilience', () => {
  const originalWindow = globalThis.window
  const originalFetch = globalThis.fetch
  const originalEventSource = globalThis.EventSource

  beforeEach(() => {
    __resetTransport()
    localStorage.clear()

    // Ensure browser-mode HTTP transport (`!isTauri()`).
    const winTarget = new EventTarget()
    const winStub = Object.assign(winTarget, {
      location: {
        href: 'http://192.168.1.188:37711/',
        origin: 'http://192.168.1.188:37711',
        hostname: '192.168.1.188',
        search: '',
      },
      history: {
        replaceState: vi.fn(),
      },
    })
    vi.stubGlobal('window', winStub)

    // Mock EventSource so ensureSse() after HTTP success is inert in Node.
    class FakeEventSource {
      onmessage: ((e: MessageEvent) => void) | null = null
      onerror: ((e: Event) => void) | null = null
      onopen: ((e: Event) => void) | null = null
      close = vi.fn()
    }
    vi.stubGlobal('EventSource', FakeEventSource)
  })

  afterEach(() => {
    vi.useRealTimers()
    vi.unstubAllGlobals()
    if (originalWindow !== undefined) globalThis.window = originalWindow
    if (originalFetch !== undefined) globalThis.fetch = originalFetch
    if (originalEventSource !== undefined) globalThis.EventSource = originalEventSource
  })

  it('captures early 401 auth failure before listener mount and clears it on consume or setAuthToken', async () => {
    setAuthToken('expired-token')

    vi.stubGlobal(
      'fetch',
      vi.fn(async () => new Response(JSON.stringify({ error: 'Unauthorized' }), { status: 401 })),
    )

    await expect(call('get_tracks')).rejects.toThrow(BackendError)
    // Even if App.svelte had not attached window.addEventListener yet, consume returns true once.
    expect(consumePendingAuthFailure()).toBe(true)
    expect(consumePendingAuthFailure()).toBe(false)

    // Subsequent 401 followed by setAuthToken also clears pending state.
    await expect(call('get_tracks')).rejects.toThrow(BackendError)
    setAuthToken('fresh-token')
    expect(consumePendingAuthFailure()).toBe(false)
  })

  it('aborts stalled fast HTTP commands after 12s and throws BackendError status 408', async () => {
    vi.useFakeTimers()
    setAuthToken('valid-token')

    vi.stubGlobal(
      'fetch',
      vi.fn((_url: string, init?: RequestInit) => {
        return new Promise<Response>((_resolve, reject) => {
          init?.signal?.addEventListener('abort', () => {
            const abortErr = new Error('The operation was aborted')
            abortErr.name = 'AbortError'
            reject(abortErr)
          })
        })
      }),
    )

    const promise = call('get_tracks')
    // Attach rejection assertion handler before advancing timers to avoid unhandled rejection noise.
    const assertion = expect(promise).rejects.toMatchObject({
      name: 'BackendError',
      status: 408,
    })

    await vi.advanceTimersByTimeAsync(12_000)
    await assertion
  })

  it('does not attach the 12s timeout abort signal to LONG_RUNNING_HTTP_COMMANDS', async () => {
    vi.useFakeTimers()
    setAuthToken('valid-token')

    let seenSignal: AbortSignal | undefined
    let resolveFetch!: (res: Response) => void
    vi.stubGlobal(
      'fetch',
      vi.fn((_url: string, init?: RequestInit) => {
        seenSignal = init?.signal ?? undefined
        return new Promise<Response>((resolve) => {
          resolveFetch = resolve
        })
      }),
    )

    const longPromise = call('agent_chat', { message: 'hello' })
    await vi.advanceTimersByTimeAsync(20_000)

    expect(seenSignal).toBeUndefined()
    resolveFetch(
      new Response(JSON.stringify({ data: { res: { reply: 'hello back' } } }), { status: 200 }),
    )
    await expect(longPromise).resolves.toBe('hello back')
  })
})
