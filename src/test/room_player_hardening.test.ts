// @vitest-environment jsdom
import { describe, it, expect, vi, beforeEach, afterEach } from 'vitest'
import fs from 'node:fs'
import path from 'node:path'

let mockIsTauri = true
let mockAudioIsPlaying = false
const mockCall = vi.fn()
const mockSuspendForRoom = vi.fn()
const mockAudioStop = vi.fn()
const listeners: Record<string, Array<(e: { payload: any }) => void>> = {}
const mediaHandlers: Record<string, () => void> = {}

vi.mock('../lib/backend', () => ({
  call: (...args: any[]) => mockCall(...args),
  subscribe: (event: string, handler: (e: { payload: any }) => void) => {
    if (!listeners[event]) listeners[event] = []
    listeners[event].push(handler)
    return Promise.resolve(() => {
      const idx = listeners[event]?.indexOf(handler) ?? -1
      if (idx >= 0) listeners[event].splice(idx, 1)
    })
  },
  isTauri: () => mockIsTauri,
  fileUrl: (p: string) => `http://127.0.0.1:37711/api/file?path=${encodeURIComponent(p)}`,
  apiBaseUrl: () => 'http://127.0.0.1:37711',
  authToken: () => 'valid-guest-token',
}))

vi.mock('../lib/deviceSync', () => ({
  deviceId: () => 'dev-mobile-1',
  deviceName: () => 'Phone',
  isGuestMode: () => !mockIsTauri,
  setRoomSyncActive: vi.fn(),
  setRoomMembershipActive: vi.fn(),
  isRoomSyncActive: () => true,
  publishSnapshot: vi.fn(),
  setRoomPlaybackCoordinator: vi.fn(),
  getRoomPlaybackCoordinator: vi.fn(),
  notifyPersonalPlaybackStarted: vi.fn(),
}))

vi.mock('../lib/audio.svelte', () => ({
  audioState: {
    stop: () => mockAudioStop(),
    suspendForRoom: () => mockSuspendForRoom(),
    restorePersonalContext: vi.fn(),
    get isPlaying() {
      return mockAudioIsPlaying
    },
    isMirroring: false,
    currentTime: 25,
    tracks: [],
  },
  resolveCoverUrl: (u?: string | null) => u || undefined,
}))

vi.mock('../lib/authState.svelte', () => ({
  authState: {
    canWrite: false,
    canPlayback: false,
    isGuest: true,
    loaded: true,
  },
}))

vi.mock('../lib/toastState.svelte', () => ({
  toasts: {
    error: vi.fn(),
    success: vi.fn(),
    info: vi.fn(),
  },
}))

describe('Room Player Hardening Regression Tests', () => {
  beforeEach(() => {
    vi.clearAllMocks()
    mockIsTauri = true
    mockAudioIsPlaying = false
    for (const k of Object.keys(listeners)) delete listeners[k]
    for (const k of Object.keys(mediaHandlers)) delete mediaHandlers[k]
    Object.defineProperty(globalThis.navigator, 'mediaSession', {
      configurable: true,
      value: {
        metadata: null,
        playbackState: 'none',
        setActionHandler: (action: string, fn: () => void) => {
          mediaHandlers[action] = fn
        },
      },
    })
    globalThis.MediaMetadata = class {
      constructor(public init: any) {}
    } as any
  })

  afterEach(async () => {
    vi.useRealTimers()
    const { roomSync } = await import('../lib/roomSync.svelte')
    roomSync.destroy()
  })

  it('sends audio_pause when pause() or suspend() runs while desktop audio_play is still in flight', async () => {
    const { RoomAudioEngine } = await import('../lib/roomSync.svelte')
    const engine = new RoomAudioEngine()
    await new Promise((r) => setTimeout(r, 10))

    let resolvePlay!: (v: unknown) => void
    const pendingPlay = new Promise((res) => {
      resolvePlay = res
    })
    mockCall.mockImplementation((cmd: string) => {
      if (cmd === 'audio_play') return pendingPlay
      return Promise.resolve({ ok: true })
    })

    const playPromise = engine.play('yt:abc123def45', 0)
    await new Promise((r) => setTimeout(r, 10))
    engine.pause()
    expect(mockCall).toHaveBeenCalledWith('audio_pause', { channel: 'room' })

    resolvePlay({ ok: true })
    await playPromise

    mockCall.mockClear()
    let resolvePlay2!: (v: unknown) => void
    const pendingPlay2 = new Promise((res) => {
      resolvePlay2 = res
    })
    mockCall.mockImplementation((cmd: string) => {
      if (cmd === 'audio_play') return pendingPlay2
      return Promise.resolve({ ok: true })
    })
    const playPromise2 = engine.play('yt:xyz987uvw65', 0)
    await new Promise((r) => setTimeout(r, 10))
    engine.suspend()
    expect(mockCall).toHaveBeenCalledWith('audio_pause', { channel: 'room' })

    resolvePlay2({ ok: true })
    await playPromise2
    engine.destroy()
  })

  it('does not reload track after EOF when remotePosition >= 2.0 and caps retries with backoff', async () => {
    vi.useFakeTimers()
    const { RoomAudioEngine } = await import('../lib/roomSync.svelte')
    const engine = new RoomAudioEngine()
    await vi.advanceTimersByTimeAsync(10)

    const track = {
      id: 'trk-eof',
      title: 'EOF Track',
      artist: 'Artist',
      duration: 200,
      cover_url: '',
      file_path: '/music/eof.mp3',
    }
    mockCall.mockResolvedValue({ ok: true })
    await engine.syncPlayback(track, 195, true, 80, async () => '/music/eof.mp3')
    mockCall.mockClear()

    // Simulate EOF fired slightly before metadata duration (196s < 200s)
    for (const h of listeners['room-audio-ended'] ?? []) h({ payload: undefined })
    await engine.syncPlayback(track, 196, true, 80, async () => '/music/eof.mp3')
    expect(mockCall).not.toHaveBeenCalledWith('audio_play', expect.anything())

    // Simulate 3 consecutive failures -> stops auto-retrying after MAX_MEDIA_ERROR_RETRIES = 3
    const badTrack = {
      id: 'trk-bad',
      title: 'Bad Stream',
      artist: 'Artist',
      duration: 180,
      cover_url: '',
      video_id: 'bad12345678',
    }
    mockCall.mockImplementation((cmd: string) => {
      if (cmd === 'audio_play') return Promise.reject(new Error('HTTP 404'))
      return Promise.resolve({ ok: true })
    })
    await engine.syncPlayback(badTrack, 0, true, 80, async () => 'yt:bad12345678') // fail #1
    await vi.advanceTimersByTimeAsync(6000)
    await engine.syncPlayback(badTrack, 1, true, 80, async () => 'yt:bad12345678') // fail #2 (backoff 5s)
    await vi.advanceTimersByTimeAsync(6000)
    // Still inside 10s backoff after fail #2
    await engine.syncPlayback(badTrack, 2, true, 80, async () => 'yt:bad12345678')
    expect(mockCall.mock.calls.filter(([c]) => c === 'audio_play')).toHaveLength(2)

    await vi.advanceTimersByTimeAsync(5000)
    await engine.syncPlayback(badTrack, 3, true, 80, async () => 'yt:bad12345678') // fail #3 (cap reached)
    expect(mockCall.mock.calls.filter(([c]) => c === 'audio_play')).toHaveLength(3)

    await vi.advanceTimersByTimeAsync(60000)
    await engine.syncPlayback(badTrack, 4, true, 80, async () => 'yt:bad12345678')
    expect(mockCall.mock.calls.filter(([c]) => c === 'audio_play')).toHaveLength(3)

    engine.destroy()
  })

  it('throttles desktop drift audio_seek with cooldown and skips while seek is in flight', async () => {
    vi.useFakeTimers()
    const { RoomAudioEngine } = await import('../lib/roomSync.svelte')
    const engine = new RoomAudioEngine()
    await vi.advanceTimersByTimeAsync(10)

    const track = {
      id: 'trk-drift',
      title: 'Drift Track',
      artist: 'Artist',
      duration: 240,
      cover_url: '',
      file_path: 'yt:drift123456',
      video_id: 'drift123456',
    }
    mockCall.mockResolvedValue({ ok: true })
    await engine.syncPlayback(track, 10, true, 80, async () => 'yt:drift123456')
    mockCall.mockClear()

    // Drift of 3.0s within initial 5s play cooldown is skipped on YouTube stream
    await engine.syncPlayback(track, 13, true, 80, async () => 'yt:drift123456')
    expect(mockCall).not.toHaveBeenCalledWith('audio_seek', expect.anything())

    // After cooldown expires, seek starts and blocks overlapping seeks while in flight
    await vi.advanceTimersByTimeAsync(6000)
    let resolveSeek!: (v: unknown) => void
    const seekPromise = new Promise((res) => {
      resolveSeek = res
    })
    mockCall.mockImplementation((cmd: string) => {
      if (cmd === 'audio_seek') return seekPromise
      return Promise.resolve({ ok: true })
    })
    await engine.syncPlayback(track, 14, true, 80, async () => 'yt:drift123456')
    await engine.syncPlayback(track, 22, true, 80, async () => 'yt:drift123456')
    expect(mockCall.mock.calls.filter(([c]) => c === 'audio_seek')).toHaveLength(1)

    resolveSeek({ ok: true })
    await vi.advanceTimersByTimeAsync(10)
    engine.destroy()
  })

  it('keeps listener effectiveVolume synced, routes mediaSession through handleMediaAction, and uses suspendForRoom on play()', async () => {
    mockIsTauri = false
    const { roomSync } = await import('../lib/roomSync.svelte')
    roomSync.setupSseListeners()

    roomSync.currentRoom = {
      meta: {
        id: 'room-sync-vol',
        name: 'Cafe',
        description: '',
        visibility: 'public',
        has_password: false,
        owner_device_id: 'owner-1',
        owner_name: 'Host',
        cover_url: '',
        max_members: 0,
        playback_mode: 'sync',
        sync_volume: true,
        repeat_mode: 'off',
        created_at: 1000,
      },
      members: {
        'dev-mobile-1': {
          device_id: 'dev-mobile-1',
          device_name: 'Phone',
          role: 'listener',
          joined_at: 1000,
          last_seen_at: 1000,
        },
      },
      playback: {
        track: {
          id: 'trk-1',
          title: 'Song',
          artist: 'Artist',
          duration: 0,
          cover_url: '',
          file_path: '/music/song.mp3',
        },
        position_seconds: 10,
        is_playing: true,
        volume: 42,
        queue: [],
      },
    }
    roomSync.myRole = 'listener'
    roomSync.localHeadphoneVolume = 90
    expect(roomSync.effectiveVolume).toBe(42)

    // Register web mediaSession handlers via room-state SSE
    mockCall.mockResolvedValue({ ok: true })
    for (const h of listeners['room-state'] ?? []) {
      await h({ payload: { room_id: 'room-sync-vol', ...roomSync.currentRoom.playback } })
    }
    // Listener pressing OS Pause must mute locally instead of calling room_pause (403)
    mockCall.mockClear()
    mediaHandlers['pause']?.()
    expect(roomSync.localRoomAudioMuted).toBe(true)
    expect(mockCall).not.toHaveBeenCalledWith('room_pause', expect.anything())

    // roomSync.play() calls suspendForRoom() instead of wiping personal track via stop()
    mockAudioIsPlaying = true
    mockSuspendForRoom.mockClear()
    mockAudioStop.mockClear()
    await roomSync.play('room-sync-vol')
    expect(mockSuspendForRoom).toHaveBeenCalledTimes(1)
    expect(mockAudioStop).not.toHaveBeenCalled()
  })

  it('calls room_skip when room-audio-ended fires for a duration=0 track on owner/dj', async () => {
    mockIsTauri = true
    const { roomSync } = await import('../lib/roomSync.svelte')
    roomSync.currentRoom = {
      meta: {
        id: 'room-zero-dur',
        name: 'Zero Dur',
        description: '',
        visibility: 'public',
        has_password: false,
        owner_device_id: 'dev-mobile-1',
        owner_name: 'Host',
        cover_url: '',
        max_members: 0,
        playback_mode: 'sync',
        sync_volume: false,
        repeat_mode: 'off',
        created_at: 1000,
      },
      members: {},
      playback: {
        track: {
          id: 'trk-zd',
          title: 'Unknown Length Stream',
          artist: 'Artist',
          duration: 0,
          cover_url: '',
          file_path: 'yt:abc123def45',
        },
        position_seconds: 0,
        is_playing: true,
        volume: 80,
        queue: [],
      },
    }
    roomSync.myRole = 'owner'
    roomSync.playbackSource = 'room'
    roomSync.localRoomAudioMuted = false
    mockCall.mockResolvedValue({ ok: true })
    roomSync.setupSseListeners()
    for (const h of listeners['room-state'] ?? []) {
      await h({ payload: { room_id: 'room-zero-dur', ...roomSync.currentRoom.playback } })
    }
    mockCall.mockClear()
    for (const h of listeners['room-audio-ended'] ?? []) h({ payload: undefined })
    await new Promise((r) => setTimeout(r, 10))
    expect(mockCall).toHaveBeenCalledWith(
      'room_skip',
      expect.objectContaining({ roomId: 'room-zero-dur' }),
    )
  })

  it('silently rejoins after stale sleep eviction in reconcileActiveRoom and heartbeat without wiping room', async () => {
    vi.useFakeTimers()
    mockIsTauri = false
    const { roomSync } = await import('../lib/roomSync.svelte')

    const baseRoom = {
      meta: {
        id: 'room-sleep',
        name: 'Cosmos Station',
        description: '',
        visibility: 'public' as const,
        has_password: false,
        owner_device_id: 'owner-1',
        owner_name: 'Host',
        cover_url: '',
        max_members: 0,
        playback_mode: 'sync' as const,
        sync_volume: false,
        created_at: 1000,
      },
      members: {
        'owner-1': {
          device_id: 'owner-1',
          device_name: 'Host',
          role: 'owner' as const,
          joined_at: 1000,
          last_seen_at: 2000,
        },
      },
      playback: {
        track: {
          id: 'trk-s1',
          title: 'Starlight',
          artist: 'Artist',
          duration: 200,
          cover_url: '',
        },
        position_seconds: 30,
        is_playing: false,
        volume: 80,
        queue: [],
      },
    }

    roomSync.currentRoom = {
      ...baseRoom,
      members: {
        ...baseRoom.members,
        'dev-mobile-1': {
          device_id: 'dev-mobile-1',
          device_name: 'Phone',
          role: 'listener',
          joined_at: 1000,
          last_seen_at: 1000,
        },
      },
    }
    roomSync.myRole = 'listener'

    mockCall.mockImplementation(async (cmd: string) => {
      if (cmd === 'room_get') return baseRoom // phone missing after >90s sleep
      if (cmd === 'room_request_list') return []
      if (cmd === 'room_join') {
        return {
          role: 'listener',
          member_token: 'tok-rejoined',
          room: {
            ...baseRoom,
            members: {
              ...baseRoom.members,
              'dev-mobile-1': {
                device_id: 'dev-mobile-1',
                device_name: 'Phone',
                role: 'listener',
                joined_at: 2001,
                last_seen_at: 2001,
              },
            },
          },
        }
      }
      if (cmd === 'room_heartbeat') {
        throw new Error("Authentication required: device 'dev-mobile-1' is not a member of room")
      }
      return { ok: true }
    })

    await roomSync.reconcileActiveRoom()
    expect(mockCall).toHaveBeenCalledWith(
      'room_join',
      expect.objectContaining({ roomId: 'room-sleep', deviceId: 'dev-mobile-1' }),
    )
    expect(roomSync.currentRoom?.meta.id).toBe('room-sleep')
    expect(roomSync.getMemberToken('room-sleep')).toBe('tok-rejoined')

    // Heartbeat hitting membership error also triggers silent rejoin
    mockCall.mockClear()
    await vi.advanceTimersByTimeAsync(25000)
    await vi.advanceTimersByTimeAsync(20)
    expect(mockCall).toHaveBeenCalledWith(
      'room_join',
      expect.objectContaining({ roomId: 'room-sleep' }),
    )
    expect(roomSync.currentRoom?.meta.id).toBe('room-sleep')
  })

  it('guards TV Mode keys, scrubber disabled state, TV paused status, and listener mute controls in RoomView/PlayerBar', () => {
    const roomViewSrc = fs.readFileSync(
      path.resolve(process.cwd(), 'src/lib/components/RoomView.svelte'),
      'utf8',
    )
    expect(roomViewSrc).toContain('{#each tvUpNext as entry, idx (entry.id + \'-\' + idx)}')
    expect(roomViewSrc).toContain('disabled={!canControlPlayback || !track || duration <= 0}')
    expect(roomViewSrc).toContain("i18n.t('player.pause')")
    expect(roomViewSrc).toContain('disabled={!canControlPlayback}')
    expect(roomViewSrc).not.toMatch(/\{#if currentRoom\.meta\.sync_volume\}\s*\{#if canControlPlayback\}/)

    const playerBarSrc = fs.readFileSync(
      path.resolve(process.cwd(), 'src/lib/components/PlayerBar.svelte'),
      'utf8',
    )
    expect(playerBarSrc).toContain('isVolumeSliderLocked')
    expect(playerBarSrc).toContain('disabled={isVolumeSliderLocked}')
  })
})
