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

interface MockStreamConn {
  url: string
  closed: boolean
  emitNext(resPayload: Record<string, unknown>): void
  closeStream(): void
}

async function flushAsyncFrames() {
  for (let i = 0; i < 6; i++) {
    await Promise.resolve()
  }
}

describe('shared GAP subscription stream leader coordination and background suspension', () => {
  const originalWindow = globalThis.window
  const originalDocument = globalThis.document
  const originalFetch = globalThis.fetch
  const originalBroadcastChannel = globalThis.BroadcastChannel

  let createdStreams: MockStreamConn[] = []

  beforeEach(() => {
    vi.useFakeTimers()
    localStorage.clear()
    createdStreams = []

    installBroadcastChannelMock()

    vi.stubGlobal(
      'fetch',
      vi.fn((url: string, init?: RequestInit) => {
        const u = String(url)
        if (!u.includes('/graphql/stream')) {
          return Promise.resolve(
            new Response(JSON.stringify({ data: { res: { permission: 'write', is_guest: false } } }), {
              status: 200,
              headers: { 'Content-Type': 'application/json' },
            }),
          )
        }
        const encoder = new TextEncoder()
        let ctrlRef: ReadableStreamDefaultController<Uint8Array> | null = null
        let closed = false
        const body = new ReadableStream<Uint8Array>({
          start(controller) {
            ctrlRef = controller
          },
          cancel() {
            closed = true
          },
        })
        const conn: MockStreamConn = {
          url: u,
          get closed() {
            return closed || Boolean(init?.signal?.aborted)
          },
          emitNext(resPayload: Record<string, unknown>) {
            if (!ctrlRef || closed) return
            const frame = `event: next\ndata: ${JSON.stringify({ data: { res: resPayload } })}\n\n`
            ctrlRef.enqueue(encoder.encode(frame))
          },
          closeStream() {
            if (closed) return
            closed = true
            try {
              ctrlRef?.close()
            } catch {
              /* ignore */
            }
          },
        }
        init?.signal?.addEventListener('abort', () => {
          conn.closeStream()
        })
        createdStreams.push(conn)
        return Promise.resolve(
          new Response(body, {
            status: 200,
            headers: { 'Content-Type': 'text/event-stream' },
          }),
        )
      }),
    )
  })

  afterEach(() => {
    vi.useRealTimers()
    vi.unstubAllGlobals()
    if (originalWindow !== undefined) globalThis.window = originalWindow
    if (originalDocument !== undefined) globalThis.document = originalDocument
    if (originalFetch !== undefined) globalThis.fetch = originalFetch
    if (originalBroadcastChannel !== undefined) globalThis.BroadcastChannel = originalBroadcastChannel
    localStorage.clear()
  })

  it('elects one GAP subscription leader across tabs, relays events over BroadcastChannel, and fails over cleanly', async () => {
    const envA = createWindowAndDocStub('visible')
    vi.stubGlobal('window', envA.winStub)
    vi.stubGlobal('document', envA.docStub)
    vi.resetModules()
    const tabA = await import('../lib/backend')
    tabA.setAuthToken('shared-token')

    const tabAEvents: unknown[] = []
    const unlistenA = await tabA.subscribe('room-state', (e) => tabAEvents.push(e.payload))
    expect(createdStreams).toHaveLength(1)
    expect(createdStreams[0].url).toContain('/graphql/stream')
    expect(tabA.hasActiveSseConnection()).toBe(true)
    await flushAsyncFrames()

    // Switch global context to Tab B (separate module instance = separate tab state)
    const envB = createWindowAndDocStub('visible')
    vi.stubGlobal('window', envB.winStub)
    vi.stubGlobal('document', envB.docStub)
    vi.resetModules()
    const tabB = await import('../lib/backend')

    const tabBEvents: unknown[] = []
    const unlistenB = await tabB.subscribe('room-state', (e) => tabBEvents.push(e.payload))

    // Tab B MUST NOT open a second HTTP/1.1 /graphql/stream request while Tab A leads.
    expect(createdStreams).toHaveLength(1)
    expect(tabB.hasActiveSseConnection()).toBe(false)

    // Server event arrives on Tab A's GAP subscription stream -> both Tab A and follower Tab B receive it.
    createdStreams[0].emitNext({
      event: 'room-state',
      payload_json: JSON.stringify({ roomId: 'room-1', seq: 7 }),
    })
    await flushAsyncFrames()

    expect(tabAEvents).toEqual([{ roomId: 'room-1', seq: 7 }])
    expect(tabBEvents).toEqual([{ roomId: 'room-1', seq: 7 }])

    // Tab A closes (`pagehide`) -> resigns lease and posts leader-bye -> Tab B promotes!
    envA.winStub.dispatchEvent(new Event('pagehide'))
    expect(tabA.hasActiveSseConnection()).toBe(false)
    expect(createdStreams[0].closed).toBe(true)

    await vi.advanceTimersByTimeAsync(100)
    expect(createdStreams).toHaveLength(2)
    expect(tabB.hasActiveSseConnection()).toBe(true)

    unlistenA()
    unlistenB()
    tabA.__resetTransport()
    tabB.__resetTransport()
  })

  it('never opens subscription streams while hidden at boot, suspends idle hidden tabs, and emits sse-resync on wake', async () => {
    const env = createWindowAndDocStub('hidden')
    vi.stubGlobal('window', env.winStub)
    vi.stubGlobal('document', env.docStub)
    vi.resetModules()

    const backend = await import('../lib/backend')
    backend.setAuthToken('bg-token')

    const resyncs: unknown[] = []
    const unlistenState = await backend.subscribe('room-state', () => {})
    const unlistenResync = await backend.subscribe('sse-resync', (e) => resyncs.push(e.payload))

    // Hidden tab (e.g. opened in background Space) must consume 0 subscription streams.
    expect(createdStreams).toHaveLength(0)
    expect(backend.hasActiveSseConnection()).toBe(false)

    // Switching to the tab opens /graphql/stream and requests immediate resync.
    env.setVisibility('visible')
    expect(createdStreams).toHaveLength(1)
    expect(backend.hasActiveSseConnection()).toBe(true)
    expect(resyncs.length).toBeGreaterThanOrEqual(1)
    await flushAsyncFrames()

    // Hiding again without playback keepalive closes stream after 1s grace period.
    env.setVisibility('hidden')
    expect(backend.hasActiveSseConnection()).toBe(true)
    await vi.advanceTimersByTimeAsync(1100)
    expect(backend.hasActiveSseConnection()).toBe(false)
    expect(createdStreams[0].closed).toBe(true)

    // Waking back up re-establishes /graphql/stream and fires sse-resync again.
    resyncs.length = 0
    env.setVisibility('visible')
    expect(createdStreams).toHaveLength(2)
    expect(backend.hasActiveSseConnection()).toBe(true)
    expect(resyncs).toContainEqual({ reason: 'visible' })

    unlistenState()
    unlistenResync()
    backend.__resetTransport()
  })

  it('retains subscription streams for background audio playback unless frozen or superseded by a visible tab', async () => {
    const envBg = createWindowAndDocStub('visible')
    vi.stubGlobal('window', envBg.winStub)
    vi.stubGlobal('document', envBg.docStub)
    vi.resetModules()

    const tabBg = await import('../lib/backend')
    tabBg.setAuthToken('audio-token')
    const unlistenBg = await tabBg.subscribe('room-state', () => {})
    expect(createdStreams).toHaveLength(1)
    await flushAsyncFrames()

    // Playing audio keeps subscription stream alive even when the tab goes hidden.
    tabBg.setSseBackgroundKeepAlive('web-audio-1', true)
    envBg.setVisibility('hidden')
    await vi.advanceTimersByTimeAsync(2000)
    expect(tabBg.hasActiveSseConnection()).toBe(true)

    // A visible foreground tab opens -> supersedes the hidden-playing leader so only 1 stream stays open.
    const envFg = createWindowAndDocStub('visible')
    vi.stubGlobal('window', envFg.winStub)
    vi.stubGlobal('document', envFg.docStub)
    vi.resetModules()
    const tabFg = await import('../lib/backend')
    const unlistenFg = await tabFg.subscribe('room-state', () => {})

    expect(createdStreams).toHaveLength(2)
    expect(tabFg.hasActiveSseConnection()).toBe(true)
    expect(tabBg.hasActiveSseConnection()).toBe(false)

    // Freeze event on foreground tab immediately drops its /graphql/stream with 0ms delay.
    envFg.docStub.dispatchEvent(new Event('freeze'))
    expect(tabFg.hasActiveSseConnection()).toBe(false)

    unlistenBg()
    unlistenFg()
    tabBg.__resetTransport()
    tabFg.__resetTransport()
  })

  it('routes custom_presets_changed and library-folders-changed to library branch, and agent/system events to sync branch', async () => {
    const env = createWindowAndDocStub('visible')
    vi.stubGlobal('window', env.winStub)
    vi.stubGlobal('document', env.docStub)
    vi.resetModules()

    const backend = await import('../lib/backend')
    backend.setAuthToken('rt-token')

    const seen: Record<string, unknown[]> = {}
    const record = (ev: string) => (e: { payload: unknown }) => {
      seen[ev] ??= []
      seen[ev].push(e.payload)
    }

    const unlisteners = await Promise.all([
      backend.subscribe('custom_presets_changed', record('custom_presets_changed')),
      backend.subscribe('library-folders-changed', record('library-folders-changed')),
      backend.subscribe('agent-memories-changed', record('agent-memories-changed')),
      backend.subscribe('agent-chat-sessions-changed', record('agent-chat-sessions-changed')),
      backend.subscribe('system-settings-changed', record('system-settings-changed')),
    ])

    await flushAsyncFrames()
    // Exactly two GAP subscription streams should open: LibraryEvents and SyncEvents.
    expect(createdStreams).toHaveLength(2)

    const fetchMock = globalThis.fetch as ReturnType<typeof vi.fn>
    const bodies = fetchMock.mock.calls
      .filter(([u]) => String(u).includes('/graphql/stream'))
      .map(([, init]) => JSON.parse(String(init?.body ?? '{}')).operationName)
    expect([...bodies].sort()).toEqual(['LibraryEvents', 'SyncEvents'])

    const libIdx = bodies.indexOf('LibraryEvents')
    const syncIdx = bodies.indexOf('SyncEvents')
    const streamCalls = fetchMock.mock.calls.filter(([u]) => String(u).includes('/graphql/stream'))
    const libOp = JSON.parse(String(streamCalls[libIdx][1]?.body ?? '{}')).operationName
    expect(libOp).toBe('LibraryEvents')
    const libStream = createdStreams[libIdx]
    const syncStream = createdStreams[syncIdx]

    libStream.emitNext({
      event: 'custom_presets_changed',
      detail: JSON.stringify({ action: 'save', id: 'p1', name: 'Warm' }),
    })
    await flushAsyncFrames()
    libStream.emitNext({
      event: 'library-folders-changed',
      detail: JSON.stringify({ action: 'add' }),
    })
    await flushAsyncFrames()
    syncStream.emitNext({
      event: 'agent-memories-changed',
      payload_json: JSON.stringify({ action: 'add' }),
    })
    await flushAsyncFrames()
    syncStream.emitNext({
      event: 'agent-chat-sessions-changed',
      payload_json: JSON.stringify({ action: 'delete' }),
    })
    await flushAsyncFrames()
    syncStream.emitNext({
      event: 'system-settings-changed',
      payload_json: JSON.stringify({ section: 'agent_settings' }),
    })
    await flushAsyncFrames()

    expect(seen.custom_presets_changed).toEqual([{ action: 'save', id: 'p1', name: 'Warm' }])
    expect(seen['library-folders-changed']).toEqual([{ action: 'add' }])
    expect(seen['agent-memories-changed']).toEqual([{ action: 'add' }])
    expect(seen['agent-chat-sessions-changed']).toEqual([{ action: 'delete' }])
    expect(seen['system-settings-changed']).toEqual([{ section: 'agent_settings' }])

    for (const u of unlisteners) u()
    backend.__resetTransport()
  })
})
