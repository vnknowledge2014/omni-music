import { describe, it, expect, vi, beforeEach, afterEach } from 'vitest'
import { invoke } from '@tauri-apps/api/core'
import { listen } from '@tauri-apps/api/event'
import { WebAudioPlayer } from '../lib/webAudio'
import { subscribe, setAuthToken, clearAuthToken, __resetTransport } from '../lib/backend'

const g = globalThis as any

describe('Batch D Regression: WebAudio Wake, Slow audio_play Barrier, playGen Filtering & SSE Recovery', () => {
  const origAudio = g.Audio
  const origAudioContext = g.AudioContext
  const origNavigator = g.navigator
  const origFetch = g.fetch
  const hadWindow = 'window' in g
  const origWindow = g.window
  const hadDocument = 'document' in g
  const origDocument = g.document
  const hadTauri = '__TAURI_INTERNALS__' in g
  const origTauri = g.__TAURI_INTERNALS__

  beforeEach(() => {
    __resetTransport()
    vi.clearAllMocks()
    localStorage.clear()
  })

  afterEach(async () => {
    __resetTransport()
    g.Audio = origAudio
    g.AudioContext = origAudioContext
    Object.defineProperty(g, 'navigator', { value: origNavigator, writable: true, configurable: true })
    g.fetch = origFetch
    if (hadWindow) g.window = origWindow
    else delete g.window
    if (hadDocument) g.document = origDocument
    else delete g.document
    if (hadTauri) g.__TAURI_INTERNALS__ = origTauri
    else delete g.__TAURI_INTERNALS__
    clearAuthToken()
    vi.useRealTimers()
  })

  it('WebAudioPlayer waits up to 1500ms for gesture-activated AudioContext.resume() and rewinds opening-frame drift', async () => {
    let lastAudioEl: any = null
    class MockAudioElement extends EventTarget {
      src = ''
      preload = 'metadata'
      currentTime = 0
      duration = 180
      readyState = 4
      paused = true
      ended = false
      volume = 1
      error: { code: number } | null = null
      style: Record<string, string> = {}
      setAttribute = vi.fn()
      removeAttribute = vi.fn()
      play = vi.fn(async () => {
        this.paused = false
        // Simulate browser clock drifting 0.42s ahead while AudioContext stayed suspended
        this.currentTime = 0.42
      })
      pause = vi.fn(() => {
        this.paused = true
      })
      load = vi.fn()
      constructor() {
        super()
        lastAudioEl = this
      }
    }

    let lastCtx: any = null
    class MockAudioContext {
      state: 'suspended' | 'running' | 'closed' = 'suspended'
      destination = {}
      resume = vi.fn(
        () =>
          new Promise<void>((resolve) => {
            setTimeout(() => {
              this.state = 'running'
              resolve()
            }, 260)
          }),
      )
      close = vi.fn(async () => {
        this.state = 'closed'
      })
      createMediaElementSource = vi.fn(() => ({ connect: vi.fn(), disconnect: vi.fn() }))
      createGain = vi.fn(() => ({ gain: { value: 1 }, connect: vi.fn(), disconnect: vi.fn() }))
      createBiquadFilter = vi.fn(() => ({
        type: 'peaking',
        frequency: { value: 0 },
        Q: { value: 1 },
        gain: { value: 0 },
        connect: vi.fn(),
        disconnect: vi.fn(),
      }))
      constructor() {
        lastCtx = this
      }
    }

    g.Audio = MockAudioElement
    g.AudioContext = MockAudioContext
    Object.defineProperty(g, 'navigator', {
      value: {
        ...origNavigator,
        userActivation: { isActive: false, hasBeenActive: true },
        mediaSession: origNavigator?.mediaSession ?? { metadata: null, playbackState: 'none', setActionHandler: vi.fn() },
      },
      writable: true,
      configurable: true,
    })

    const onAutoplayBlocked = vi.fn()
    const player = new WebAudioPlayer({ onAutoplayBlocked })

    const ok = await player.play('/music/intro-protect.mp3', 0)
    expect(ok).toBe(true)
    expect(lastCtx.state).toBe('running')
    expect(onAutoplayBlocked).not.toHaveBeenCalled()
    // Opening-frame drift (0.42s > 0.08s) must be rewound to 0 once context starts running
    expect(lastAudioEl.currentTime).toBe(0)

    player.destroy()
  })

  it('WebAudioPlayer pauses element and fires onAutoplayBlocked when AudioContext remains suspended past timeout', async () => {
    let lastAudioEl: any = null
    class MockAudioElement extends EventTarget {
      src = ''
      preload = 'metadata'
      currentTime = 0
      duration = 180
      readyState = 4
      paused = true
      ended = false
      volume = 1
      error: null = null
      style: Record<string, string> = {}
      setAttribute = vi.fn()
      removeAttribute = vi.fn()
      play = vi.fn(async () => {
        this.paused = false
      })
      pause = vi.fn(() => {
        this.paused = true
      })
      load = vi.fn()
      constructor() {
        super()
        lastAudioEl = this
      }
    }

    class HungAudioContext {
      state: 'suspended' = 'suspended'
      destination = {}
      resume = vi.fn(() => new Promise<void>(() => {}))
      close = vi.fn(async () => {})
      createMediaElementSource = vi.fn(() => ({ connect: vi.fn(), disconnect: vi.fn() }))
      createGain = vi.fn(() => ({ gain: { value: 1 }, connect: vi.fn(), disconnect: vi.fn() }))
      createBiquadFilter = vi.fn(() => ({
        type: 'peaking',
        frequency: { value: 0 },
        Q: { value: 1 },
        gain: { value: 0 },
        connect: vi.fn(),
        disconnect: vi.fn(),
      }))
    }

    g.Audio = MockAudioElement
    g.AudioContext = HungAudioContext
    Object.defineProperty(g, 'navigator', {
      value: {
        ...origNavigator,
        userActivation: { isActive: false, hasBeenActive: false },
      },
      writable: true,
      configurable: true,
    })

    const onAutoplayBlocked = vi.fn()
    const player = new WebAudioPlayer({ onAutoplayBlocked })

    await expect(player.play('/music/blocked.mp3', 0)).rejects.toMatchObject({
      name: 'NotAllowedError',
    })
    expect(onAutoplayBlocked).toHaveBeenCalledTimes(1)
    expect(lastAudioEl.pause).toHaveBeenCalled()

    player.destroy()
  })

  it('WebAudioPlayer retains pendingSeekSeconds during premature loadedmetadata until canplay', async () => {
    let lastAudioEl: any = null
    class MockAudioElement extends EventTarget {
      src = ''
      preload = 'metadata'
      currentTime = 0
      duration = 240
      readyState = 1 // HAVE_METADATA only
      paused = true
      ended = false
      volume = 1
      error: null = null
      style: Record<string, string> = {}
      setAttribute = vi.fn()
      removeAttribute = vi.fn()
      play = vi.fn(async () => {
        this.paused = false
      })
      pause = vi.fn(() => {
        this.paused = true
      })
      load = vi.fn()
      constructor() {
        super()
        lastAudioEl = this
      }
    }

    class RunningAudioContext {
      state: 'running' = 'running'
      destination = {}
      resume = vi.fn(async () => {})
      close = vi.fn(async () => {})
      createMediaElementSource = vi.fn(() => ({ connect: vi.fn(), disconnect: vi.fn() }))
      createGain = vi.fn(() => ({ gain: { value: 1 }, connect: vi.fn(), disconnect: vi.fn() }))
      createBiquadFilter = vi.fn(() => ({
        type: 'peaking',
        frequency: { value: 0 },
        Q: { value: 1 },
        gain: { value: 0 },
        connect: vi.fn(),
        disconnect: vi.fn(),
      }))
    }

    g.Audio = MockAudioElement
    g.AudioContext = RunningAudioContext

    const player = new WebAudioPlayer()
    await player.play('/music/resume.mp3', 45)

    // Simulate element snapping currentTime back to 0 before canplay, firing loadedmetadata at readyState=1
    lastAudioEl.readyState = 1
    lastAudioEl.dispatchEvent(new Event('loadedmetadata'))
    expect(lastAudioEl.currentTime).toBe(45)

    // Browser resets currentTime during decode before canplay; because readyState < 2, seek MUST NOT be dropped yet
    lastAudioEl.currentTime = 0
    lastAudioEl.readyState = 4 // HAVE_ENOUGH_DATA
    lastAudioEl.dispatchEvent(new Event('canplay'))
    expect(lastAudioEl.currentTime).toBe(45)

    player.destroy()
  })

  it('RoomAudioEngine awaits slow audio_play before ready callback, cancels paused loads, and filters stale playGen ticks', async () => {
    g.__TAURI_INTERNALS__ = {}
    const eventMap: Record<string, ((ev: { payload: unknown }) => void)[]> = {}
    vi.mocked(listen).mockImplementation(async (eventName, cb) => {
      eventMap[eventName] = eventMap[eventName] || []
      eventMap[eventName].push(cb as (ev: { payload: unknown }) => void)
      return () => {
        const list = eventMap[eventName]
        if (!list) return
        const idx = list.indexOf(cb as any)
        if (idx >= 0) list.splice(idx, 1)
      }
    })

    const play1Gate: { resolve?: () => void } = {}
    let playCallCount = 0
    vi.mocked(invoke).mockImplementation(async (cmd, args: any) => {
      const op = cmd === 'gap_execute' ? args?.operationName : cmd
      if (op === 'audio_play') {
        playCallCount++
        if (playCallCount === 1) {
          return await new Promise<any>((resolve) => {
            play1Gate.resolve = () => resolve({ data: { res: null }, errors: [] })
          })
        }
        return { data: { res: null }, errors: [] }
      }
      return { data: { res: null }, errors: [] } as any
    })

    const onPlaybackReady = vi.fn()
    const { RoomAudioEngine } = await import('../lib/roomSync.svelte')
    const engine = new RoomAudioEngine({ onPlaybackReady })
    const resolveNull = async () => '/music/slow-yt.mp3'

    const track1 = { id: 'track-1', title: 'Slow YT', artist: 'A', duration: 200, cover_url: '' }
    const track2 = { id: 'track-2', title: 'Fast 2', artist: 'B', duration: 200, cover_url: '' }
    const playPromise = engine.syncPlayback(track1, 0, true, 80, resolveNull)
    await new Promise((r) => setTimeout(r, 15))

    // Slow startup STILL in progress -> must not notify server ready yet
    expect(onPlaybackReady).not.toHaveBeenCalled()

    // Start a newer track while first audio_play is still pending
    await engine.syncPlayback(track2, 20, true, 80, async () => '/music/fast-2.mp3')
    expect(engine.getPosition()).toBe(20)
    expect(onPlaybackReady).toHaveBeenCalledWith('track-2')

    // Now the stale slow track-1 audio_play resolves: must NOT overwrite track-2 state!
    play1Gate.resolve?.()
    await playPromise
    expect(engine.getPosition()).toBe(20)
    expect(onPlaybackReady).toHaveBeenCalledTimes(1)

    // Stale room-audio-position event carrying older playGen (gen = 1 < 2) MUST be ignored!
    for (const h of eventMap['room-audio-position'] ?? []) {
      h({ payload: [3.5, true, 1] })
    }
    expect(engine.getPosition()).toBe(20)

    // Current playGen (gen = 2) MUST be accepted!
    for (const h of eventMap['room-audio-position'] ?? []) {
      h({ payload: [24.2, true, 2] })
    }
    expect(engine.getPosition()).toBe(24.2)

    // If pause() runs while another slow audio_play is pending, resolution immediately invokes audio_pause
    playCallCount = 0
    const play3Gate: { resolve?: () => void } = {}
    vi.mocked(invoke).mockImplementation(async (cmd, args: any) => {
      const op = cmd === 'gap_execute' ? args?.operationName : cmd
      if (op === 'audio_play') {
        return await new Promise<any>((resolve) => {
          play3Gate.resolve = () => resolve({ data: { res: null }, errors: [] })
        })
      }
      return { data: { res: null }, errors: [] } as any
    })
    const track3 = { id: 'track-3', title: 'Slow 3', artist: 'C', duration: 200, cover_url: '' }
    const p3 = engine.syncPlayback(track3, 0, true, 80, async () => '/music/slow-3.mp3')
    await new Promise((r) => setTimeout(r, 10))
    engine.pause()
    play3Gate.resolve?.()
    await p3
    expect(onPlaybackReady).toHaveBeenCalledTimes(1)
    expect(vi.mocked(invoke)).toHaveBeenCalledWith(
      'gap_execute',
      expect.objectContaining({
        operationName: 'audio_pause',
        variables: { channel: 'room' },
      }),
    )

    engine.destroy()
  })

  it('audioState rejects stale audio-position playGen ticks from outgoing personal sink', async () => {
    g.__TAURI_INTERNALS__ = {}
    const eventMap: Record<string, ((ev: { payload: unknown }) => void)[]> = {}
    vi.mocked(listen).mockImplementation(async (eventName, cb) => {
      eventMap[eventName] = eventMap[eventName] || []
      eventMap[eventName].push(cb as (ev: { payload: unknown }) => void)
      return () => {}
    })
    vi.mocked(invoke).mockResolvedValue({ data: { res: null }, errors: [] } as any)

    vi.resetModules()
    const { audioState } = await import('../lib/audio.svelte')
    await new Promise((r) => setTimeout(r, 15))

    await audioState.playTrack({
      id: 't1',
      title: 'First',
      artist: 'A',
      album: 'Album A',
      file_path: '/music/first.mp3',
      duration: '3:00',
    })
    const firstPlayCall = vi.mocked(invoke).mock.calls.findLast((c) => {
      const op = c[0] === 'gap_execute' ? (c[1] as any)?.operationName : c[0]
      return op === 'audio_play'
    })
    const firstPlayArgs = (
      firstPlayCall?.[0] === 'gap_execute' ? (firstPlayCall[1] as any)?.variables : firstPlayCall?.[1]
    ) as any
    const gen1 = firstPlayArgs.playGen as number
    expect(gen1).toBeGreaterThan(0)

    await audioState.playTrack({
      id: 't2',
      title: 'Second',
      artist: 'B',
      album: 'Album B',
      file_path: '/music/second.mp3',
      duration: '3:30',
    })
    const secondPlayCall = vi.mocked(invoke).mock.calls.findLast((c) => {
      const op = c[0] === 'gap_execute' ? (c[1] as any)?.operationName : c[0]
      return op === 'audio_play'
    })
    const secondPlayArgs = (
      secondPlayCall?.[0] === 'gap_execute'
        ? (secondPlayCall[1] as any)?.variables
        : secondPlayCall?.[1]
    ) as any
    const gen2 = secondPlayArgs.playGen as number
    expect(gen2).toBeGreaterThan(gen1)

    // Outgoing gen1 position tick must be dropped so UI does not revert to First track's 4.0s
    for (const h of eventMap['audio-position'] ?? []) {
      h({ payload: [4.0, true, gen1] })
    }
    expect(audioState.currentTime).toBe(0)

    // Valid gen2 position tick updates currentTime
    for (const h of eventMap['audio-position'] ?? []) {
      h({ payload: [58.5, true, gen2] })
    }
    expect(audioState.currentTime).toBeCloseTo(58.5, 2)

    audioState.stop()
  })

  it('backend visibilitychange immediately re-opens dropped /graphql/stream via reconnectSseNow', async () => {
    delete g.__TAURI_INTERNALS__
    const encoder = new TextEncoder()
    const streamConns: Array<{
      url: string
      emit: (res: Record<string, unknown>) => void
      drop: (err?: unknown) => void
    }> = []

    const docTarget = new EventTarget() as any
    docTarget.visibilityState = 'visible'
    const winTarget = new EventTarget() as any
    g.document = docTarget
    g.window = winTarget
    g.fetch = vi.fn(async (url: string, init?: RequestInit) => {
      if (String(url).includes('/graphql/stream')) {
        let ctrlRef: ReadableStreamDefaultController<Uint8Array> | null = null
        const body = new ReadableStream<Uint8Array>({
          start(controller) {
            ctrlRef = controller
          },
        })
        const conn = {
          url: String(url),
          emit(res: Record<string, unknown>) {
            ctrlRef?.enqueue(encoder.encode(`event: next\ndata: ${JSON.stringify({ data: { res } })}\n\n`))
          },
          drop(err?: unknown) {
            try {
              if (err) ctrlRef?.error(err)
              else ctrlRef?.close()
            } catch {}
          },
        }
        init?.signal?.addEventListener('abort', () => conn.drop())
        streamConns.push(conn)
        return new Response(body, {
          status: 200,
          headers: { 'Content-Type': 'text/event-stream' },
        })
      }
      return { ok: true, status: 200, json: async () => ({ data: { res: {} } }) }
    })

    setAuthToken('sse-recover-token')
    const unlisten = await subscribe('room-state', () => {})
    expect(streamConns).toHaveLength(1)
    await new Promise((r) => setTimeout(r, 10))

    // Simulate OS sleep / network drop closing the /graphql/stream connection
    streamConns[0].drop(new Error('network drop'))
    await new Promise((r) => setTimeout(r, 15))
    docTarget.dispatchEvent(new Event('visibilitychange'))

    expect(streamConns).toHaveLength(2)

    unlisten()
  })

  it('drops stale delayed get_playback_state HTTP snapshot and older updated_at_ms GAP subscription events', async () => {
    delete g.__TAURI_INTERNALS__
    const nowSecs = Math.floor(Date.now() / 1000)
    const nowMs = Date.now()
    let resolveDelayedSnapshot: ((val: unknown) => void) | null = null
    const encoder = new TextEncoder()

    const streamConns: Array<{
      url: string
      emitSse: (type: string, data: unknown) => void
    }> = []

    const winTarget = new EventTarget() as any
    const docTarget = new EventTarget() as any
    docTarget.visibilityState = 'visible'
    g.window = winTarget
    g.document = docTarget
    g.fetch = vi.fn(async (url: string, init?: RequestInit) => {
      if (String(url).includes('/graphql/stream')) {
        let ctrlRef: ReadableStreamDefaultController<Uint8Array> | null = null
        const body = new ReadableStream<Uint8Array>({
          start(controller) {
            ctrlRef = controller
          },
        })
        const conn = {
          url: String(url),
          emitSse(type: string, data: unknown) {
            ctrlRef?.enqueue(
              encoder.encode(
                `event: next\ndata: ${JSON.stringify({
                  data: {
                    res: {
                      event: type,
                      payload_json: JSON.stringify(data),
                      timestamp_ms: Date.now(),
                    },
                  },
                })}\n\n`,
              ),
            )
          },
        }
        init?.signal?.addEventListener('abort', () => {
          try {
            ctrlRef?.close()
          } catch {}
        })
        streamConns.push(conn)
        return new Response(body, {
          status: 200,
          headers: { 'Content-Type': 'text/event-stream' },
        })
      }
      if (String(url).includes('op=get_auth_info')) {
        return {
          ok: true,
          status: 200,
          json: async () => ({
            data: { res: { permission: 'admin', is_guest: false, can_playback: true } },
          }),
        }
      }
      if (String(url).includes('op=get_playback_state')) {
        const payload = await new Promise((resolve) => {
          resolveDelayedSnapshot = resolve
        })
        return { ok: true, status: 200, json: async () => ({ data: { res: payload } }) }
      }
      return { ok: true, status: 200, json: async () => ({ data: { res: null } }) }
    })

    vi.resetModules()
    const backendMod = await import('../lib/backend')
    backendMod.setAuthToken('race-guard-token')
    const { audioState } = await import('../lib/audio.svelte')

    await vi.waitFor(() => {
      expect(typeof resolveDelayedSnapshot).toBe('function')
      expect(streamConns.length).toBeGreaterThanOrEqual(1)
    })

    const syncStream =
      streamConns.find((c) => c.url.includes('SyncEvents')) ?? streamConns[0]

    // Newer subscription pause event arrives BEFORE the earlier get_playback_state HTTP response resolves
    syncStream.emitSse('playback-state', {
      device_id: 'desktop-e2e',
      device_name: 'Desktop',
      track: { id: 'e2e-2', title: 'Paused Track', artist: 'Artist' },
      position_seconds: 12,
      duration_seconds: 210,
      is_playing: false,
      volume: 80,
      shuffle: false,
      repeat_mode: 'none',
      updated_at: nowSecs,
      updated_at_ms: nowMs,
    })
    await new Promise((r) => setTimeout(r, 15))
    expect(audioState.isMirroring).toBe(false)

    // Delayed HTTP get_playback_state from earlier test (is_playing: true) resolves late -> MUST be dropped
    resolveDelayedSnapshot!({
      device_id: 'desktop-e2e',
      device_name: 'Desktop',
      track: { id: 'e2e-1', title: 'Stale Playing Track', artist: 'Artist' },
      position_seconds: 12,
      duration_seconds: 210,
      is_playing: true,
      volume: 80,
      shuffle: false,
      repeat_mode: 'none',
      updated_at: nowSecs,
      updated_at_ms: nowMs - 500,
    })
    await new Promise((r) => setTimeout(r, 20))
    expect(audioState.isMirroring).toBe(false)

    // Even a direct late subscription packet with an older updated_at_ms must be ignored
    syncStream.emitSse('playback-state', {
      device_id: 'desktop-e2e',
      device_name: 'Desktop',
      track: { id: 'e2e-old', title: 'Outdated SSE', artist: 'Artist' },
      position_seconds: 10,
      duration_seconds: 200,
      is_playing: true,
      volume: 80,
      shuffle: false,
      repeat_mode: 'none',
      updated_at: nowSecs,
      updated_at_ms: nowMs - 250,
    })
    await new Promise((r) => setTimeout(r, 15))
    expect(audioState.isMirroring).toBe(false)

    audioState.destroy()
  })
})
