import { describe, it, expect, beforeEach, afterEach, vi } from 'vitest'

type ChannelListener = (ev: MessageEvent) => void

function installBroadcastChannelMock() {
  const buses = new Map<
    string,
    Set<{ postMessage: (d: unknown) => void; close: () => void; onmessage: ChannelListener | null; closed: boolean }>
  >()

  class MockBroadcastChannel {
    name: string
    onmessage: ChannelListener | null = null
    closed = false

    constructor(name: string) {
      this.name = name
      let set = buses.get(name)
      if (!set) {
        set = new Set()
        buses.set(name, set)
      }
      set.add(this)
    }

    postMessage(data: unknown) {
      if (this.closed) return
      const set = buses.get(this.name)
      if (!set) return
      for (const peer of set) {
        if (peer === this || peer.closed) continue
        peer.onmessage?.({ data } as MessageEvent)
      }
    }

    close() {
      this.closed = true
      buses.get(this.name)?.delete(this)
    }
  }

  vi.stubGlobal('BroadcastChannel', MockBroadcastChannel)
}

function createWindowAndDocStub(initialVisibility: 'visible' | 'hidden' = 'visible') {
  const winTarget = new EventTarget()
  const docTarget = new EventTarget()
  let visibilityState = initialVisibility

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

  const docStub = Object.assign(docTarget, {})
  Object.defineProperty(docStub, 'visibilityState', {
    configurable: true,
    get: () => visibilityState,
  })

  return {
    winStub,
    docStub,
    setVisibility(next: 'visible' | 'hidden') {
      visibilityState = next
      docTarget.dispatchEvent(new Event('visibilitychange'))
    },
  }
}

describe('shared SSE leader coordination and background suspension', () => {
  const originalWindow = globalThis.window
  const originalDocument = globalThis.document
  const originalFetch = globalThis.fetch
  const originalEventSource = globalThis.EventSource
  const originalBroadcastChannel = globalThis.BroadcastChannel

  let createdSources: Array<{
    url: string
    readyState: number
    onopen: ((e?: Event) => void) | null
    onmessage: ((e: MessageEvent) => void) | null
    onerror: ((e?: Event) => void) | null
    close: ReturnType<typeof vi.fn>
  }> = []

  beforeEach(() => {
    vi.useFakeTimers()
    localStorage.clear()
    createdSources = []

    installBroadcastChannelMock()

    class MockEventSource {
      static readonly CONNECTING = 0
      static readonly OPEN = 1
      static readonly CLOSED = 2

      url: string
      readyState = 1
      onopen: ((e?: Event) => void) | null = null
      onmessage: ((e: MessageEvent) => void) | null = null
      onerror: ((e?: Event) => void) | null = null
      close = vi.fn(() => {
        this.readyState = 2
      })

      constructor(url: string) {
        this.url = url
        createdSources.push(this)
      }
    }

    vi.stubGlobal('EventSource', MockEventSource)
    vi.stubGlobal(
      'fetch',
      vi.fn(async () => new Response(JSON.stringify({ permission: 'write', is_guest: false }), { status: 200 })),
    )
  })

  afterEach(() => {
    vi.useRealTimers()
    vi.unstubAllGlobals()
    if (originalWindow !== undefined) globalThis.window = originalWindow
    if (originalDocument !== undefined) globalThis.document = originalDocument
    if (originalFetch !== undefined) globalThis.fetch = originalFetch
    if (originalEventSource !== undefined) globalThis.EventSource = originalEventSource
    if (originalBroadcastChannel !== undefined) globalThis.BroadcastChannel = originalBroadcastChannel
    localStorage.clear()
  })

  it('elects one SSE leader across tabs, relays events over BroadcastChannel, and fails over cleanly', async () => {
    const envA = createWindowAndDocStub('visible')
    vi.stubGlobal('window', envA.winStub)
    vi.stubGlobal('document', envA.docStub)
    vi.resetModules()
    const tabA = await import('../lib/backend')
    tabA.setAuthToken('shared-token')

    const tabAEvents: unknown[] = []
    const unlistenA = await tabA.subscribe('room-state', (e) => tabAEvents.push(e.payload))
    expect(createdSources).toHaveLength(1)
    expect(tabA.hasActiveSseConnection()).toBe(true)

    // Switch global context to Tab B (separate module instance = separate tab state)
    const envB = createWindowAndDocStub('visible')
    vi.stubGlobal('window', envB.winStub)
    vi.stubGlobal('document', envB.docStub)
    vi.resetModules()
    const tabB = await import('../lib/backend')

    const tabBEvents: unknown[] = []
    const unlistenB = await tabB.subscribe('room-state', (e) => tabBEvents.push(e.payload))

    // Tab B MUST NOT open a second HTTP/1.1 EventSource while Tab A leads.
    expect(createdSources).toHaveLength(1)
    expect(tabB.hasActiveSseConnection()).toBe(false)

    // Server event arrives on Tab A's EventSource -> both Tab A and follower Tab B receive it.
    createdSources[0].onopen?.()
    createdSources[0].onmessage?.({
      data: JSON.stringify({ event: 'room-state', payload: { roomId: 'room-1', seq: 7 } }),
    } as MessageEvent)

    expect(tabAEvents).toEqual([{ roomId: 'room-1', seq: 7 }])
    expect(tabBEvents).toEqual([{ roomId: 'room-1', seq: 7 }])

    // Tab A closes (`pagehide`) -> resigns lease and posts leader-bye -> Tab B promotes!
    envA.winStub.dispatchEvent(new Event('pagehide'))
    expect(tabA.hasActiveSseConnection()).toBe(false)

    await vi.advanceTimersByTimeAsync(100)
    expect(createdSources).toHaveLength(2)
    expect(tabB.hasActiveSseConnection()).toBe(true)

    unlistenA()
    unlistenB()
    tabA.__resetTransport()
    tabB.__resetTransport()
  })

  it('never opens SSE while hidden at boot, suspends idle hidden tabs, and emits sse-resync on wake', async () => {
    const env = createWindowAndDocStub('hidden')
    vi.stubGlobal('window', env.winStub)
    vi.stubGlobal('document', env.docStub)
    vi.resetModules()

    const backend = await import('../lib/backend')
    backend.setAuthToken('bg-token')

    const resyncs: unknown[] = []
    const unlistenState = await backend.subscribe('room-state', () => {})
    const unlistenResync = await backend.subscribe('sse-resync', (e) => resyncs.push(e.payload))

    // Hidden tab (e.g. opened in background Space) must consume 0 SSE sockets.
    expect(createdSources).toHaveLength(0)
    expect(backend.hasActiveSseConnection()).toBe(false)

    // Switching to the tab opens SSE and requests immediate resync.
    env.setVisibility('visible')
    expect(createdSources).toHaveLength(1)
    expect(backend.hasActiveSseConnection()).toBe(true)
    expect(resyncs.length).toBeGreaterThanOrEqual(1)

    // Hiding again without playback keepalive closes SSE after 1s grace period.
    env.setVisibility('hidden')
    expect(backend.hasActiveSseConnection()).toBe(true)
    await vi.advanceTimersByTimeAsync(1100)
    expect(backend.hasActiveSseConnection()).toBe(false)

    // Waking back up re-establishes SSE and fires sse-resync again.
    resyncs.length = 0
    env.setVisibility('visible')
    expect(createdSources).toHaveLength(2)
    expect(backend.hasActiveSseConnection()).toBe(true)
    expect(resyncs).toContainEqual({ reason: 'visible' })

    unlistenState()
    unlistenResync()
    backend.__resetTransport()
  })

  it('retains SSE for background audio playback unless frozen or superseded by a visible tab', async () => {
    const envBg = createWindowAndDocStub('visible')
    vi.stubGlobal('window', envBg.winStub)
    vi.stubGlobal('document', envBg.docStub)
    vi.resetModules()

    const tabBg = await import('../lib/backend')
    tabBg.setAuthToken('audio-token')
    const unlistenBg = await tabBg.subscribe('room-state', () => {})
    expect(createdSources).toHaveLength(1)

    // Playing audio keeps SSE alive even when the tab goes hidden.
    tabBg.setSseBackgroundKeepAlive('web-audio-1', true)
    envBg.setVisibility('hidden')
    await vi.advanceTimersByTimeAsync(2000)
    expect(tabBg.hasActiveSseConnection()).toBe(true)

    // A visible foreground tab opens -> supersedes the hidden-playing leader so only 1 socket stays open.
    const envFg = createWindowAndDocStub('visible')
    vi.stubGlobal('window', envFg.winStub)
    vi.stubGlobal('document', envFg.docStub)
    vi.resetModules()
    const tabFg = await import('../lib/backend')
    const unlistenFg = await tabFg.subscribe('room-state', () => {})

    expect(createdSources).toHaveLength(2)
    expect(tabFg.hasActiveSseConnection()).toBe(true)
    expect(tabBg.hasActiveSseConnection()).toBe(false)

    // Freeze event on foreground tab immediately drops its EventSource with 0ms delay.
    envFg.docStub.dispatchEvent(new Event('freeze'))
    expect(tabFg.hasActiveSseConnection()).toBe(false)

    unlistenBg()
    unlistenFg()
    tabBg.__resetTransport()
    tabFg.__resetTransport()
  })
})
