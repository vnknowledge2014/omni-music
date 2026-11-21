/**
 * Regression suite for Client Shared Room Invite URL Auto-Join & Autoplay Unlock
 * (`http://<lan-ip>:37711/?token=<guestToken>&room=<roomId>`).
 *
 * Covers every root cause that previously forced a client browser to leave the
 * room and re-join manually before hearing sound:
 *   1. `AudioContext.resume()` returning a never-resolving Promise without user gesture
 *      must NEVER hang `WebAudioPlayer.play()`, `syncPlayback()`, or `joinRoom()`.
 *   2. `HTMLMediaElement.play()` rejecting with `NotAllowedError` (or succeeding
 *      while `AudioContext.state === 'suspended'`) must NEVER leave
 *      `isLocallyPlaying = true`, and MUST arm `autoplayBlocked = true` + capture-phase
 *      gesture unlock so the very first click/tap/keypress starts synced room audio.
 *   3. Stale `localStorage.omni_server_token` when opening `?token=<guestToken>&room=<roomId>`
 *      promotes the invite fallback token on 401 and retries `call()` transparently.
 *   4. Deferred `pendingSeekSeconds` applies exact room timestamp once `loadedmetadata`
 *      fires on Safari/WebKit where `readyState === 0` before user activation.
 */
import { describe, it, expect, beforeEach, afterEach, vi } from 'vitest'
import { WebAudioPlayer, isAutoplayBlockedError } from '../lib/webAudio'
import { RoomSyncService } from '../lib/roomSync.svelte'
import { call, peekPendingRoomId, consumePendingRoomId, __resetTransport } from '../lib/backend'

const g = globalThis as any

describe('Shared Room Invite URL Autoplay & AudioContext Unlock', () => {
  let origAudio: any
  let origAudioContext: any
  let origDocument: any
  let origWindow: any
  let origFetch: any
  let origLocation: any

  beforeEach(() => {
    vi.restoreAllMocks()
    origAudio = g.Audio
    origAudioContext = g.AudioContext
    origDocument = g.document
    origWindow = g.window
    origFetch = g.fetch
    origLocation = g.location
    localStorage.clear()
    if (typeof sessionStorage !== 'undefined') sessionStorage.clear()
  })

  afterEach(() => {
    g.Audio = origAudio
    g.AudioContext = origAudioContext
    g.document = origDocument
    g.window = origWindow
    g.fetch = origFetch
    if (origLocation !== undefined) g.location = origLocation
    __resetTransport()
  })

  it('recognizes browser autoplay NotAllowedError variants accurately', () => {
    const domNotAllowed = Object.assign(
      new Error("play() failed because the user didn't interact with the document first."),
      { name: 'NotAllowedError' },
    )
    expect(isAutoplayBlockedError(domNotAllowed)).toBe(true)
    expect(
      isAutoplayBlockedError(
        new Error('The request is not allowed by the user agent or the platform in the current context'),
      ),
    ).toBe(true)
    expect(
      isAutoplayBlockedError(
        new Error('Trình duyệt đang chặn tự phát âm thanh (AudioContext suspended: suspended)'),
      ),
    ).toBe(true)
    expect(isAutoplayBlockedError(new Error('HTTP 500 Internal Server Error'))).toBe(false)
    expect(isAutoplayBlockedError(null)).toBe(false)
  })

  it('never hangs WebAudioPlayer.play() when AudioContext.resume() returns an indefinitely pending Promise without user gesture', async () => {
    let userGestureActivated = false
    let pendingResumeResolvers: Array<() => void> = []

    const fakeNodes = () => ({
      connect: vi.fn(),
      disconnect: vi.fn(),
      gain: { value: 1 },
      frequency: { value: 1000 },
      Q: { value: 1 },
    })

    let createdCtx: any = null
    class SuspendedBrowserAudioContext {
      state: 'suspended' | 'running' = 'suspended'
      destination = {}
      constructor() {
        createdCtx = this
      }
      createMediaElementSource() {
        return fakeNodes()
      }
      createGain() {
        return fakeNodes()
      }
      createBiquadFilter() {
        return fakeNodes()
      }
      resume() {
        if (userGestureActivated) {
          this.state = 'running'
          const resolvers = pendingResumeResolvers.splice(0)
          resolvers.forEach((r) => r())
          return Promise.resolve()
        }
        // Per Web Audio spec: stays pending forever when called without user activation!
        return new Promise<void>((resolve) => {
          pendingResumeResolvers.push(() => {
            this.state = 'running'
            resolve()
          })
        })
      }
      close() {
        return Promise.resolve()
      }
    }

    let createdEl: any = null
    class FakeAudioElement {
      preload = 'metadata'
      src = ''
      volume = 1
      paused = true
      ended = false
      duration = 215
      readyState = 0
      private _currentTime = 0
      style: Record<string, string> = {}
      private listeners: Record<string, Array<() => void>> = {}
      constructor() {
        createdEl = this
      }
      get currentTime() {
        return this._currentTime
      }
      set currentTime(v: number) {
        if (this.readyState < 1) {
          // Simulate Safari ignoring currentTime assignment before metadata loads
          return
        }
        this._currentTime = v
      }
      setAttribute = vi.fn()
      removeAttribute = vi.fn(() => {
        this.src = ''
      })
      load = vi.fn()
      remove = vi.fn()
      addEventListener(ev: string, fn: () => void) {
        ;(this.listeners[ev] ??= []).push(fn)
      }
      emit(ev: string) {
        for (const fn of this.listeners[ev] || []) fn()
      }
      async play() {
        if (!userGestureActivated) {
          // Even if `<audio>.play()` resolves while AudioContext is suspended,
          // output is 100% silent because samples route through MediaElementSourceNode!
          this.paused = false
          return
        }
        this.paused = false
      }
      pause() {
        this.paused = true
      }
    }

    g.Audio = FakeAudioElement
    g.AudioContext = SuspendedBrowserAudioContext
    g.document = { body: { appendChild: vi.fn() } }

    let blockedEvents = 0
    const player = new WebAudioPlayer({
      onAutoplayBlocked: () => {
        blockedEvents++
      },
    })

    // 1. Initial non-gesture play() MUST settle promptly (never hang!) and pause silent element
    await expect(player.play('/music/jazz.mp3', 42.5)).rejects.toMatchObject({
      name: 'NotAllowedError',
    })
    expect(blockedEvents).toBe(1)
    expect(createdEl.src).toContain('#t=42.500')
    expect(createdEl.paused).toBe(true)
    expect(player.hasLoadedSource()).toBe(true)

    // 2. Simulate user clicking 8 seconds later (room is now at 50.5s) while Safari metadata loads on play
    userGestureActivated = true
    const resumePromise = player.resume(50.5)
    createdEl.readyState = 1
    createdEl.emit('loadedmetadata')
    await resumePromise

    expect(createdCtx.state).toBe('running')
    expect(createdEl.paused).toBe(false)
    expect(createdEl.currentTime).toBeCloseTo(50.5, 2)

    player.destroy()
  })

  it('auto-unlocks RoomSyncService audio on the very first window click without leaving or re-joining the room', async () => {
    let gestureUnlocked = false
    let playAttempts = 0

    class StrictAutoplayAudio {
      preload = 'metadata'
      src = ''
      volume = 1
      paused = true
      ended = false
      duration = 180
      readyState = 4
      currentTime = 0
      style: Record<string, string> = {}
      setAttribute = vi.fn()
      removeAttribute = vi.fn()
      load = vi.fn()
      remove = vi.fn()
      addEventListener = vi.fn()
      async play() {
        playAttempts++
        if (!gestureUnlocked) {
          throw Object.assign(
            new Error("NotAllowedError: play() failed because the user didn't interact with the document first."),
            { name: 'NotAllowedError' },
          )
        }
        this.paused = false
      }
      pause() {
        this.paused = true
      }
    }

    const winTarget = new EventTarget()
    ;(winTarget as any).location = {
      origin: 'http://192.168.1.188:37711',
      hostname: '192.168.1.188',
      href: 'http://192.168.1.188:37711/',
      search: '',
    }

    g.window = winTarget
    g.document = {
      visibilityState: 'visible',
      body: { appendChild: vi.fn() },
      addEventListener: vi.fn(),
      removeEventListener: vi.fn(),
    }
    g.Audio = StrictAutoplayAudio
    delete g.AudioContext

    localStorage.setItem('omni_server_token', 'a2d7f548-c9e4-4f41-bd7b-849eb1577f2d')

    const roomPayload = {
      meta: {
        id: 'b40043d7-00ae-402b-8ba3-d73686a1ed88',
        name: 'Café Chill Room',
        description: 'Live Sync',
        visibility: 'public',
        has_password: false,
        owner_device_id: 'host-mac',
        owner_name: 'Host Mac',
        cover_url: '',
        max_members: 20,
        playback_mode: 'sync',
        sync_volume: false,
        created_at: 1700000000,
      },
      members: {
        'host-mac': {
          device_id: 'host-mac',
          device_name: 'Host Mac',
          role: 'owner',
          joined_at: 1700000000,
          last_seen_at: 1700000000,
        },
      },
      playback: {
        track: {
          id: 'trk-shared-1',
          title: 'Fly Me To The Moon',
          artist: 'Frank Sinatra',
          duration: 180,
          cover_url: '',
          file_path: '/music/fly_me.mp3',
        },
        position_seconds: 33.2,
        is_playing: true,
        volume: 80,
        queue: [],
      },
    }

    let joinCalls = 0
    g.fetch = vi.fn().mockImplementation(async (url: string) => {
      if (url.includes('op=room_join')) {
        joinCalls++
        return {
          ok: true,
          status: 200,
          json: async () => ({
            data: {
              res: {
                role: 'listener',
                member_token: 'mem-tok-guest',
                room: roomPayload,
              },
            },
          }),
        }
      }
      return { ok: true, status: 200, json: async () => ({ data: { res: { ok: true } } }) }
    })

    const service = new RoomSyncService()
    try {
      // 1. Auto-join on shared URL open (no user gesture yet)
      await service.joinRoom('b40043d7-00ae-402b-8ba3-d73686a1ed88')
      expect(joinCalls).toBe(1)
      expect(service.isConnecting).toBe(false)
      expect(service.isInRoom).toBe(true)
      expect(service.autoplayBlocked).toBe(true)
      expect((service as any).audioEngine.isPlayingLocally()).toBe(false)
      expect(playAttempts).toBe(1)

      // 2. Clicking a [data-no-room-unlock] button (e.g. Personal toggle) must NOT trigger room unlock
      const skipEvent = new Event('click')
      Object.defineProperty(skipEvent, 'target', {
        value: { closest: (sel: string) => (sel === '[data-no-room-unlock]' ? {} : null) },
      })
      winTarget.dispatchEvent(skipEvent)
      expect(playAttempts).toBe(1)
      expect(service.autoplayBlocked).toBe(true)

      // 3. First normal click anywhere on the page unlocks and starts synced room audio immediately!
      gestureUnlocked = true
      const clickEvent = new Event('click')
      Object.defineProperty(clickEvent, 'target', {
        value: { closest: () => null },
      })
      winTarget.dispatchEvent(clickEvent)

      await new Promise((r) => setTimeout(r, 20))

      expect(service.autoplayBlocked).toBe(false)
      expect((service as any).audioEngine.isPlayingLocally()).toBe(true)
      expect(joinCalls).toBe(1) // Zero leave/re-join needed!
    } finally {
      service.destroy()
    }
  })

  it('promotes fallback ?token= and transparently retries ALL concurrent boot call()s when client had a stale localStorage token', async () => {
    localStorage.setItem('omni_server_token', 'stale-expired-token')
    g.location = {
      origin: 'http://192.168.1.188:37711',
      href: 'http://192.168.1.188:37711/?token=a2d7f548-c9e4-4f41-bd7b-849eb1577f2d&room=b40043d7-00ae-402b-8ba3-d73686a1ed88',
      search:
        '?token=a2d7f548-c9e4-4f41-bd7b-849eb1577f2d&room=b40043d7-00ae-402b-8ba3-d73686a1ed88',
    }

    // Capture invite params (preserves existing token first, stores invite token as fallback)
    expect(peekPendingRoomId()).toBe('b40043d7-00ae-402b-8ba3-d73686a1ed88')
    expect(localStorage.getItem('omni_server_token')).toBe('stale-expired-token')

    const seenAuthHeaders: string[] = []
    g.fetch = vi.fn().mockImplementation(async (url: string, init: any) => {
      const auth = init?.headers?.Authorization || ''
      seenAuthHeaders.push(auth)
      await new Promise((r) => setTimeout(r, 5))
      if (auth === 'Bearer stale-expired-token') {
        return {
          ok: false,
          status: 401,
          json: async () => ({ error: 'invalid token' }),
        }
      }
      if (url.includes('op=get_tracks')) {
        return { ok: true, status: 200, json: async () => ({ data: { res: [{ id: 'trk-1' }] } }) }
      }
      if (url.includes('op=get_playback_state')) {
        return { ok: true, status: 200, json: async () => ({ data: { res: null } }) }
      }
      return {
        ok: true,
        status: 200,
        json: async () => ({ data: { res: { permission: 'playback', is_guest: true } } }),
      }
    })

    // Simulate App.svelte onMount firing get_auth_info, get_tracks, and get_playback_state concurrently
    const [info, tracks, snap] = await Promise.all([
      call<{ permission: string; is_guest: boolean }>('get_auth_info'),
      call<Array<{ id: string }>>('get_tracks'),
      call<null>('get_playback_state'),
    ])
    expect(info).toEqual({ permission: 'playback', is_guest: true })
    expect(tracks).toEqual([{ id: 'trk-1' }])
    expect(snap).toBeNull()
    expect(seenAuthHeaders.filter((h) => h === 'Bearer stale-expired-token')).toHaveLength(3)
    expect(
      seenAuthHeaders.filter((h) => h === 'Bearer a2d7f548-c9e4-4f41-bd7b-849eb1577f2d'),
    ).toHaveLength(3)
    expect(localStorage.getItem('omni_server_token')).toBe(
      'a2d7f548-c9e4-4f41-bd7b-849eb1577f2d',
    )
    expect(consumePendingRoomId()).toBe('b40043d7-00ae-402b-8ba3-d73686a1ed88')
  })

  it('never clears autoplayBlocked when concurrent syncPlayback/resume calls overlap while AudioContext is suspended', async () => {
    class SuspendedCtx {
      state: 'suspended' | 'running' = 'suspended'
      destination = {}
      createMediaElementSource() {
        return { connect: vi.fn(), disconnect: vi.fn() }
      }
      createGain() {
        return { gain: { value: 1 }, connect: vi.fn(), disconnect: vi.fn() }
      }
      createBiquadFilter() {
        return {
          type: 'peaking',
          frequency: { value: 1000 },
          Q: { value: 1.41 },
          gain: { value: 0 },
          connect: vi.fn(),
          disconnect: vi.fn(),
        }
      }
      resume() {
        // Stays pending forever without user gesture
        return new Promise<void>(() => {})
      }
      close() {
        return Promise.resolve()
      }
    }

    class SilentResolvingAudio {
      preload = 'metadata'
      src = ''
      volume = 1
      paused = true
      ended = false
      duration = 180
      readyState = 4
      currentTime = 0
      style: Record<string, string> = {}
      setAttribute = vi.fn()
      removeAttribute = vi.fn()
      load = vi.fn()
      remove = vi.fn()
      addEventListener = vi.fn()
      async play() {
        this.paused = false
      }
      pause() {
        this.paused = true
      }
    }

    g.Audio = SilentResolvingAudio
    g.AudioContext = SuspendedCtx
    g.document = { body: { appendChild: vi.fn() } }

    const { RoomAudioEngine } = await import('../lib/roomSync.svelte')
    let blockedState = false
    const engine = new RoomAudioEngine({
      onAutoplayBlockedChange: (blocked) => {
        blockedState = blocked
      },
    })

    const track = {
      id: 'trk-overlap-1',
      title: 'Jazz Loop',
      artist: 'Trio',
      duration: 24,
      cover_url: '',
      file_path: '/music/jazz.wav',
    }

    // Initial load sets autoplayBlocked = true after 150ms suspended AudioContext check
    await engine.syncPlayback(track, 4.0, true, 100, async () => '/music/jazz.wav')
    expect(engine.isAutoplayBlocked()).toBe(true)
    expect(engine.isPlayingLocally()).toBe(false)
    expect(blockedState).toBe(true)

    // Overlapping resume() calls (e.g. sse-resync + room-state tick) MUST return false when superseded
    // and NEVER clobber autoplayBlocked back to false or set isLocallyPlaying = true!
    await Promise.all([engine.resume(5.0), engine.resume(5.1)])
    expect(engine.isAutoplayBlocked()).toBe(true)
    expect(engine.isPlayingLocally()).toBe(false)
    expect(blockedState).toBe(true)

    engine.destroy()
  })
})
