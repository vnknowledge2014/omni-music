import { describe, it, expect, vi, beforeEach } from 'vitest'
import fs from 'node:fs'
import path from 'node:path'

const mockCall = vi.fn()
let mockIsTauri = true
const eventListeners: Record<string, ((e: { payload: any }) => void)[]> = {}

function emitBackendEvent(event: string, payload: any) {
  const list = eventListeners[event] || []
  for (const fn of [...list]) {
    fn({ payload })
  }
}

vi.mock('../lib/backend', () => ({
  call: (...args: any[]) => mockCall(...args),
  subscribe: (event: string, handler: (e: { payload: any }) => void) => {
    if (!eventListeners[event]) eventListeners[event] = []
    eventListeners[event].push(handler)
    return Promise.resolve(() => {
      const idx = eventListeners[event]?.indexOf(handler) ?? -1
      if (idx >= 0) eventListeners[event].splice(idx, 1)
    })
  },
  isTauri: () => mockIsTauri,
  fileUrl: (p: string) => `http://127.0.0.1:37711/api/file?path=${encodeURIComponent(p)}`,
  apiBaseUrl: () => 'http://127.0.0.1:37711',
  authToken: () => 'test-token',
  parseRoomIdFromInput: (raw: string) => {
    const trimmed = raw.trim()
    if (!trimmed) return null
    try {
      const u = new URL(trimmed)
      return u.searchParams.get('room') || null
    } catch {
      return trimmed
    }
  },
}))

describe('PlayerBar Room <-> Personal Source Switcher & Playback Hardening', () => {
  beforeEach(() => {
    mockCall.mockReset()
    mockIsTauri = true
    mockCall.mockImplementation(async (cmd: string) => {
      if (cmd === 'get_playback_state') return null
      if (cmd === 'get_auth_info') return { permission: 'write', is_guest: false }
      if (cmd === 'get_tracks') return []
      return { ok: true }
    })
    if (typeof localStorage !== 'undefined' && typeof localStorage.clear === 'function') {
      localStorage.clear()
    }
  })

  it('switches seamlessly between Room and Personal sources while preserving personal track, resume timestamp, and queue', async () => {
    const { audioState } = await import('../lib/audio.svelte')
    const { roomSync } = await import('../lib/roomSync.svelte')
    const { isRoomSyncActive, isRoomMembershipActive, publishSnapshot } = await import(
      '../lib/deviceSync'
    )

    roomSync.cleanupRoomLocal()
    audioState.stop()

    const roomData = {
      meta: {
        id: 'room-cafe-main',
        name: 'Omni Café Main Floor',
        description: 'Acoustic & Jazz',
        visibility: 'public' as const,
        has_password: false,
        owner_device_id: 'dev-owner',
        owner_name: 'Barista Host',
        cover_url: '',
        max_members: 20,
        playback_mode: 'sync' as const,
        repeat_mode: 'all' as const,
        sync_volume: false,
        created_at: 1700000000,
      },
      members: {
        'dev-owner': {
          device_id: 'dev-owner',
          device_name: 'Barista Host',
          role: 'owner' as const,
          joined_at: 1700000000,
          last_seen_at: 1700000010,
        },
        'dev-guest': {
          device_id: 'dev-guest',
          device_name: 'Customer Laptop',
          role: 'listener' as const,
          joined_at: 1700000005,
          last_seen_at: 1700000010,
        },
      },
      playback: {
        track: {
          id: 'room-trk-1',
          title: 'Autumn Leaves',
          artist: 'Bill Evans',
          duration: 240,
          cover_url: '',
          file_path: '/music/autumn_leaves.flac',
        },
        position_seconds: 64,
        is_playing: true,
        volume: 75,
        queue: [],
      },
    }

    mockCall.mockImplementation(async (cmd: string) => {
      if (cmd === 'room_join') {
        return { role: 'owner', member_token: 'tok-owner', room: roomData }
      }
      if (cmd === 'get_tracks') return []
      return { ok: true }
    })

    await roomSync.joinRoom('room-cafe-main')
    expect(roomSync.isInRoom).toBe(true)
    expect(roomSync.activePlaybackSource).toBe('room')
    expect(isRoomSyncActive()).toBe(true)
    expect(isRoomMembershipActive()).toBe(true)
    expect(roomSync.duration).toBe(240)
    expect(roomSync.repeatMode).toBe('all')

    // 1. Switch to Personal source while staying in the multi-member Café Room
    roomSync.selectPlaybackSource('personal')
    expect(roomSync.activePlaybackSource).toBe('personal')
    expect(roomSync.localRoomAudioMuted).toBe(true)
    expect(isRoomSyncActive()).toBe(false)
    // Membership remains active so LAN cross-device snapshot sync stays isolated!
    expect(isRoomMembershipActive()).toBe(true)

    mockCall.mockClear()
    await publishSnapshot({
      device_id: 'dev-owner',
      device_name: 'Barista Host',
      track: null,
      position_seconds: 0,
      duration_seconds: 0,
      is_playing: true,
      volume: 80,
      shuffle: false,
      repeat_mode: 'none',
    })
    expect(mockCall).not.toHaveBeenCalledWith('publish_playback_state', expect.anything())

    // 2. Start personal queue (2 tracks) — must NOT call room_pause because members >= 2!
    const personalTracks = [
      {
        id: 'p-1',
        title: 'Personal Focus 1',
        artist: 'Nujabes',
        album: 'Modal Soul',
        duration: '3:40',
        file_path: '/music/focus1.mp3',
        source_type: 'file' as const,
      },
      {
        id: 'p-2',
        title: 'Personal Focus 2',
        artist: 'Nujabes',
        album: 'Modal Soul',
        duration: '4:10',
        file_path: '/music/focus2.mp3',
        source_type: 'file' as const,
      },
    ]

    mockCall.mockClear()
    audioState.setQueue(personalTracks as any, 0)
    expect(audioState.currentTrack?.id).toBe('p-1')
    expect(audioState.isPlaying).toBe(true)
    expect(audioState.unplayed.map((t) => t.id)).toEqual(['p-2'])
    expect(mockCall).not.toHaveBeenCalledWith('room_pause', expect.anything())

    // Simulate Desktop personal engine ticking to 48.25s while in the room
    emitBackendEvent('audio-duration', 220)
    emitBackendEvent('audio-position', [48.25, true])
    expect(audioState.currentTime).toBe(48.25)
    expect(audioState.duration).toBe(220)

    // 3. Switch back to Room source -> suspends personal audio in-place (audio_pause) WITHOUT losing warm engine, track, position, or queue!
    mockCall.mockClear()
    roomSync.selectPlaybackSource('room')
    await new Promise((r) => setTimeout(r, 0))
    expect(roomSync.activePlaybackSource).toBe('room')
    expect(roomSync.localRoomAudioMuted).toBe(false)
    expect(isRoomSyncActive()).toBe(true)
    expect(audioState.isPlaying).toBe(false)
    expect(audioState.wasPlayingBeforeRoom).toBe(true)
    expect(audioState.currentTrack?.id).toBe('p-1')
    expect(audioState.currentTime).toBe(48.25)
    expect(audioState.unplayed.map((t) => t.id)).toEqual(['p-2'])
    expect(mockCall).toHaveBeenCalledWith('audio_pause')
    // Because RoomAudioEngine was warm-suspended (not destroyed), switching back to Room resumes instantly via audio_resume on channel: 'room'!
    expect(mockCall).toHaveBeenCalledWith('audio_resume', { channel: 'room' })

    // 4. Switch back to Personal -> auto-resumes warm personal sink immediately (isPlaying = true, zero re-decode lag!)
    mockCall.mockClear()
    roomSync.selectPlaybackSource('personal')
    expect(roomSync.activePlaybackSource).toBe('personal')
    expect(audioState.isPlaying).toBe(true)
    expect(mockCall).toHaveBeenCalledWith('audio_pause', { channel: 'room' })
    expect(mockCall).toHaveBeenCalledWith('audio_resume')
    expect(mockCall).not.toHaveBeenCalledWith('audio_play', expect.anything())

    // 5. Now PAUSE Personal explicitly, switch to Room, then switch back to Personal -> Play button MUST stay Paused (isPlaying === false)!
    audioState.togglePlay()
    expect(audioState.isPlaying).toBe(false)

    roomSync.selectPlaybackSource('room')
    await new Promise((r) => setTimeout(r, 0))
    expect(audioState.wasPlayingBeforeRoom).toBe(false)
    // Even if a late room-audio-position event arrives, Personal state stays isolated
    emitBackendEvent('room-audio-position', [70.5, true])
    expect(audioState.isPlaying).toBe(false)

    mockCall.mockClear()
    roomSync.selectPlaybackSource('personal')
    expect(audioState.isPlaying).toBe(false)
    expect(mockCall).not.toHaveBeenCalledWith('audio_resume')

    roomSync.cleanupRoomLocal()
    audioState.stop()
  })

  it('restarts at 0:00 via warm seek+resume or clears pendingResumePos after suspendForRoom', async () => {
    const { audioState } = await import('../lib/audio.svelte')

    // Case A: Warm-suspended local track -> playPrevious seeks warm channel to 0, togglePlay calls audio_resume
    audioState.stop()
    audioState.playTrack({
      id: 'prev-bug-1',
      title: 'Restart Song',
      artist: 'Test Artist',
      album: 'Test Album',
      duration: '3:00',
      file_path: '/music/restart.mp3',
      source_type: 'file',
    } as any)
    emitBackendEvent('audio-position', [55.0, true])
    expect(audioState.currentTime).toBe(55.0)

    audioState.suspendForRoom()
    expect(audioState.isPlaying).toBe(false)
    expect(audioState.currentTime).toBe(55.0)

    mockCall.mockClear()
    audioState.playPrevious()
    expect(audioState.currentTime).toBe(0)
    expect(mockCall).toHaveBeenCalledWith('audio_seek', { seconds: 0 })

    mockCall.mockClear()
    audioState.togglePlay()
    expect(mockCall).toHaveBeenCalledWith('audio_resume')
    expect(mockCall).not.toHaveBeenCalledWith('audio_play', expect.anything())

    // Case B: Unloaded / interrupted stream suspended at 55s -> playPrevious clears pendingResumePos so togglePlay starts at 0
    audioState.stop()
    audioState.playTrack({
      id: 'prev-bug-stream',
      title: 'Stream Restart',
      artist: 'Test Artist',
      album: 'Test Album',
      duration: '3:00',
      file_path: 'yt:dQw4w9WgXcQ',
      source_type: 'stream',
    } as any)
    audioState.seek(55.0)
    // Suspend while stream play is still in-flight (isEngineLoaded becomes false, pendingResumePos = 55)
    audioState.suspendForRoom()
    expect(audioState.isPlaying).toBe(false)

    audioState.playPrevious()
    expect(audioState.currentTime).toBe(0)

    mockCall.mockClear()
    audioState.togglePlay()
    expect(mockCall).toHaveBeenCalledWith(
      'audio_play',
      expect.objectContaining({
        filePath: 'yt:dQw4w9WgXcQ',
        startOffset: 0,
      }),
    )
    audioState.stop()
  })

  it('reloads finished track on Repeat-One / Previous-after-EOF and guards slow stream load races in RoomAudioEngine', async () => {
    const { RoomAudioEngine } = await import('../lib/roomSync.svelte')
    mockIsTauri = true
    const engine = new RoomAudioEngine()

    const roomTrack = {
      id: 'rep-one-1',
      title: 'Repeat One Track',
      artist: 'Looper',
      duration: 180,
      cover_url: '',
      file_path: '/music/repeat_one.mp3',
    }

    mockCall.mockClear()
    await engine.syncPlayback(roomTrack, 178, true, 80, async () => '/music/repeat_one.mp3')
    expect(mockCall).toHaveBeenCalledWith(
      'audio_play',
      expect.objectContaining({ filePath: '/music/repeat_one.mp3', startOffset: 178 }),
    )

    // Native engine reaches EOF (`room-audio-ended`) right before server wraps Repeat-One to 0s
    emitBackendEvent('room-audio-ended', null)
    mockCall.mockClear()

    await engine.syncPlayback(roomTrack, 0.2, true, 80, async () => '/music/repeat_one.mp3')
    // Must reload via audio_play on 'room' channel instead of calling audio_seek on a dead/finished sink!
    expect(mockCall).toHaveBeenCalledWith(
      'audio_play',
      expect.objectContaining({ filePath: '/music/repeat_one.mp3', startOffset: 0.2, channel: 'room' }),
    )

    // Slow stream resolution race guard: two overlapping syncPlayback ticks while resolving
    let resolveSlowPath!: (v: string) => void
    const slowPromise = new Promise<string>((res) => {
      resolveSlowPath = res
    })
    const slowTrack = {
      id: 'yt-slow-1',
      title: 'Slow Stream',
      artist: 'Streamer',
      duration: 210,
      cover_url: '',
    }

    mockCall.mockClear()
    const tick1 = engine.syncPlayback(slowTrack, 5, true, 80, () => slowPromise)
    const tick2 = engine.syncPlayback(slowTrack, 6, true, 80, async () => 'yt:dQw4w9WgXcQ')
    await tick2
    resolveSlowPath('yt:dQw4w9WgXcQ')
    await tick1

    const playCalls = mockCall.mock.calls.filter(([cmd]) => cmd === 'audio_play')
    expect(playCalls).toHaveLength(1)

    engine.destroy()
  })

  it('clamps room volume [0, 100], avoids clobbering personal volume, and enforces RBAC on OS media actions', async () => {
    const { roomSync } = await import('../lib/roomSync.svelte')

    roomSync.cleanupRoomLocal()
    roomSync.currentRoom = {
      meta: {
        id: 'room-vol-rbac',
        name: 'RBAC Room',
        description: '',
        visibility: 'public',
        has_password: false,
        owner_device_id: 'dev-host',
        owner_name: 'Host',
        cover_url: '',
        max_members: 0,
        playback_mode: 'sync',
        sync_volume: false,
        created_at: 1700000000,
      },
      members: {},
      playback: {
        track: {
          id: 't-rbac',
          title: 'RBAC Song',
          artist: 'Artist',
          duration: 200,
          cover_url: '',
        },
        position_seconds: 12,
        is_playing: true,
        volume: 70,
        queue: [],
      },
    }

    // Clamping while in Personal mode must NOT invoke audio_set_volume on Desktop engine
    roomSync.selectPlaybackSource('personal')
    mockCall.mockClear()
    roomSync.setLocalVolume(180)
    expect(roomSync.localHeadphoneVolume).toBe(100)
    roomSync.setLocalVolume(-45)
    expect(roomSync.localHeadphoneVolume).toBe(0)
    expect(mockCall).not.toHaveBeenCalledWith('audio_set_volume', expect.anything())

    // Switch back to Room as Listener: OS media toggle mutes/unmutes locally; next/prev are absorbed without RPCs
    roomSync.selectPlaybackSource('room')
    roomSync.myRole = 'listener'
    mockCall.mockClear()
    expect(roomSync.handleMediaAction('pause')).toBe(true)
    expect(roomSync.localRoomAudioMuted).toBe(true)
    expect(roomSync.handleMediaAction('play')).toBe(true)
    expect(roomSync.localRoomAudioMuted).toBe(false)
    expect(roomSync.handleMediaAction('next')).toBe(true)
    expect(mockCall).not.toHaveBeenCalledWith('room_skip', expect.anything())
    expect(mockCall).not.toHaveBeenCalledWith('room_pause', expect.anything())

    // Promote to DJ: OS media next dispatches room_skip
    roomSync.myRole = 'dj'
    expect(roomSync.handleMediaAction('next')).toBe(true)
    expect(mockCall).toHaveBeenCalledWith('room_skip', expect.objectContaining({ roomId: 'room-vol-rbac' }))

    roomSync.cleanupRoomLocal()
  })

  it('enforces accessible native controls and zero emojis in PlayerBar.svelte', () => {
    const src = fs.readFileSync(
      path.resolve(__dirname, '../lib/components/PlayerBar.svelte'),
      'utf8',
    )
    expect(src).toContain('data-testid="player-source-switcher"')
    expect(src).toContain('data-testid="player-source-room"')
    expect(src).toContain('data-testid="player-source-personal"')
    expect(src).toContain('data-testid="player-room-badge"')
    expect(src).toContain('role="group"')
    expect(src).toContain('aria-pressed={isRoomMode}')
    expect(src).toContain('aria-pressed={!isRoomMode}')
    // Zero emoji characters in PlayerBar UI
    expect(src).not.toMatch(/\p{Extended_Pictographic}/u)
  })

  it('builds shareable room invite URLs (without leaking admin token) and purges synthetic ghost tracks from state & localStorage', async () => {
    const { audioState } = await import('../lib/audio.svelte')
    const { roomSync } = await import('../lib/roomSync.svelte')

    mockCall.mockImplementation(async (cmd: string) => {
      if (cmd === 'get_room_share_info') {
        return {
          baseUrl: 'http://192.168.1.50:37711',
          port: 37711,
          lan: true,
          lanIp: '192.168.1.50',
          guestEnabled: true,
          guestToken: 'guest-tok-cafe',
        }
      }
      return { ok: true }
    })

    const urlWithGuest = await roomSync.buildShareUrl('room-jazz-99')
    expect(urlWithGuest).toBe('http://192.168.1.50:37711/?token=guest-tok-cafe&room=room-jazz-99')
    expect(urlWithGuest).not.toContain('test-token')

    mockCall.mockImplementation(async (cmd: string) => {
      if (cmd === 'get_room_share_info') {
        return {
          baseUrl: 'http://127.0.0.1:37711',
          port: 37711,
          lan: false,
          lanIp: null,
          guestEnabled: false,
          guestToken: null,
        }
      }
      return { ok: true }
    })

    const urlPrivateLan = await roomSync.buildShareUrl('room-jazz-99')
    expect(urlPrivateLan).toBe('http://127.0.0.1:37711/?room=room-jazz-99')

    // Synthetic ghost track ("Bài có ảnh bìa") mirrored from E2E must be wiped from currentTrack AND localStorage
    emitBackendEvent('playback-state', {
      device_id: 'desktop-e2e',
      device_name: 'Ứng dụng máy tính',
      track: { id: 'e2e-cover', title: 'Bài có ảnh bìa', artist: 'Nghệ sĩ' },
      position_seconds: 5,
      duration_seconds: 200,
      is_playing: true,
      volume: 80,
      shuffle: false,
      repeat_mode: 'none',
      updated_at: Date.now() / 1000,
    })
    expect(audioState.currentTrack?.title).toBe('Bài có ảnh bìa')

    // When desktop-e2e relinquishes with track: null, releaseMirror immediately purges the synthetic stub
    emitBackendEvent('playback-state', {
      device_id: 'desktop-e2e',
      device_name: 'Ứng dụng máy tính',
      track: null,
      position_seconds: 0,
      duration_seconds: 0,
      is_playing: false,
      volume: 80,
      shuffle: false,
      repeat_mode: 'none',
      updated_at: Date.now() / 1000,
    })
    expect(audioState.currentTrack).toBeNull()
    const rawSaved = localStorage.getItem('omni_playback_state_v1') || ''
    expect(rawSaved).not.toContain('Bài có ảnh bìa')

    // Also verify purgeMissingTracks wipes any stale unpersisted currentTrack on boot
    audioState.playTrack({
      id: 'e2e-stale',
      title: 'Bài kiểm thử',
      artist: 'Nghệ sĩ',
      album: '',
      duration: '3:30',
      file_path: '/tmp/nonexistent.mp3',
      source_type: 'file',
    } as any)
    expect(audioState.currentTrack?.id).toBe('e2e-stale')
    audioState.purgeMissingTracks([
      {
        id: 'real-1',
        title: 'Bye Bye Bye',
        artist: '*NSYNC',
        album: 'No Strings Attached',
        duration: '3:58',
        file_path: '/music/bye.mp3',
        source_type: 'file',
      } as any,
    ])
    expect(audioState.currentTrack).toBeNull()
    expect(localStorage.getItem('omni_playback_state_v1') || '').not.toContain('Bài kiểm thử')
  })

  it('preserves active and queued YouTube stream tracks across purgeMissingTracks after toggling favorite on then off', async () => {
    const { audioState } = await import('../lib/audio.svelte')
    const { roomSync } = await import('../lib/roomSync.svelte')

    roomSync.cleanupRoomLocal()
    audioState.stop()

    const ytPlaying = {
      id: 'yt-uptown',
      title: 'Westlife - Uptown Girl (Official Video)',
      artist: 'Westlife',
      album: 'YouTube',
      duration: '3:07',
      file_path: 'yt:yt-uptown',
      source_type: 'stream',
      video_id: 'yt-uptown',
      is_favorite: false,
    } as any
    const ytQueued = {
      id: 'yt-queued-1',
      title: 'Westlife - If I Let You Go',
      artist: 'Westlife',
      album: 'YouTube',
      duration: '3:41',
      file_path: 'yt:yt-queued-1',
      source_type: 'stream',
      video_id: 'yt-queued-1',
      is_favorite: false,
    } as any
    const localReal = {
      id: 'real-1',
      title: 'Bye Bye Bye',
      artist: '*NSYNC',
      album: 'No Strings Attached',
      duration: '3:58',
      file_path: '/music/bye.mp3',
      source_type: 'file',
      is_favorite: false,
    } as any
    const localDeleted = {
      id: 'deleted-local-1',
      title: 'Deleted Local Track',
      artist: 'Old Artist',
      album: 'Old Album',
      duration: '3:00',
      file_path: '/music/deleted.mp3',
      source_type: 'file',
      is_favorite: false,
    } as any

    audioState.playTrack(ytPlaying, [ytPlaying, ytQueued, localDeleted, localReal])
    expect(audioState.currentTrack?.id).toBe('yt-uptown')

    // Simulate rapid Heart toggle ON -> OFF (emitting agent-favorite-toggled)
    emitBackendEvent('agent-favorite-toggled', { track_id: 'yt-uptown', is_favorite: true })
    expect(audioState.currentTrack?.is_favorite).toBe(true)
    expect(audioState.unplayed.find((t) => t.id === 'yt-queued-1')?.is_favorite).toBe(false)
    emitBackendEvent('agent-favorite-toggled', { track_id: 'yt-queued-1', is_favorite: true })
    expect(audioState.unplayed.find((t) => t.id === 'yt-queued-1')?.is_favorite).toBe(true)
    expect(audioState.queue.find((t) => t.id === 'yt-queued-1')?.is_favorite).toBe(true)
    emitBackendEvent('agent-favorite-toggled', { track_id: 'yt-queued-1', is_favorite: false })

    emitBackendEvent('agent-favorite-toggled', { track_id: 'yt-uptown', is_favorite: false })
    expect(audioState.currentTrack?.is_favorite).toBe(false)

    // Simulate `loadTracks()` after `db::get_all_tracks` omits unengaged stream tracks
    // and also omits deleted local files.
    audioState.purgeMissingTracks([localReal])

    expect(audioState.currentTrack?.id).toBe('yt-uptown')
    expect(audioState.currentTrack?.is_favorite).toBe(false)
    expect(audioState.upcomingQueue.map((t) => t.id)).toContain('yt-queued-1')
    expect(audioState.upcomingQueue.map((t) => t.id)).toContain('real-1')
    expect(audioState.upcomingQueue.map((t) => t.id)).not.toContain('deleted-local-1')

    // Deleted local file playing directly must still be cleared
    audioState.playTrack(localDeleted, [localDeleted, localReal])
    audioState.purgeMissingTracks([localReal])
    expect(audioState.currentTrack).toBeNull()
  })

  it('routes agent-playback-control to Room controls in Room mode while keeping play_track and Personal mode intact', async () => {
    const { audioState } = await import('../lib/audio.svelte')
    const { roomSync } = await import('../lib/roomSync.svelte')

    const personalTrack1 = {
      id: 'pers-1',
      title: 'Personal One',
      artist: 'Solo',
      album: 'Album',
      duration: '3:00',
      file_path: '/music/pers1.mp3',
      source_type: 'file',
    } as any
    const personalTrack2 = {
      id: 'pers-2',
      title: 'Personal Two',
      artist: 'Solo',
      album: 'Album',
      duration: '3:10',
      file_path: '/music/pers2.mp3',
      source_type: 'file',
    } as any

    audioState.playTrack(personalTrack1, [personalTrack1, personalTrack2])
    roomSync.cleanupRoomLocal()
    roomSync.currentRoom = {
      meta: {
        id: 'room-agent-ctl',
        name: 'Cosmos Station',
        description: '',
        visibility: 'public',
        has_password: false,
        owner_device_id: 'dev-tauri-desktop',
        owner_name: 'Desktop',
        cover_url: '',
        max_members: 0,
        playback_mode: 'sync',
        sync_volume: true,
        repeat_mode: 'off',
        created_at: 1700000000,
      },
      members: {},
      playback: {
        track: {
          id: 'room-t1',
          title: 'Soda Pop',
          artist: 'Sony Animation',
          duration: 171,
          cover_url: '',
        },
        position_seconds: 10,
        is_playing: true,
        volume: 80,
        queue: [],
      },
    }
    roomSync.myRole = 'owner'
    roomSync.selectPlaybackSource('room')
    mockCall.mockClear()

    emitBackendEvent('agent-playback-control', { action: 'next', target_device_id: 'desktop' })
    expect(mockCall).toHaveBeenCalledWith('room_skip', expect.objectContaining({ roomId: 'room-agent-ctl' }))
    expect(audioState.currentTrack?.id).toBe('pers-1')

    emitBackendEvent('agent-playback-control', { action: 'previous', target_device_id: 'desktop' })
    expect(mockCall).toHaveBeenCalledWith('room_previous', expect.objectContaining({ roomId: 'room-agent-ctl' }))

    emitBackendEvent('agent-playback-control', { action: 'pause', target_device_id: 'desktop' })
    expect(mockCall).toHaveBeenCalledWith('room_pause', expect.objectContaining({ roomId: 'room-agent-ctl' }))

    emitBackendEvent('agent-playback-control', { action: 'set_volume', value: 55, target_device_id: 'desktop' })
    expect(mockCall).toHaveBeenCalledWith('room_set_volume', expect.objectContaining({ roomId: 'room-agent-ctl', value: 55 }))

    emitBackendEvent('agent-playback-control', { action: 'mute', target_device_id: 'desktop' })
    expect(roomSync.localRoomAudioMuted).toBe(true)

    emitBackendEvent('agent-playback-control', { action: 'unmute', target_device_id: 'desktop' })
    expect(roomSync.localRoomAudioMuted).toBe(false)

    emitBackendEvent('agent-playback-control', { action: 'repeat_one', target_device_id: 'desktop' })
    expect(mockCall).toHaveBeenCalledWith('room_set_repeat', expect.objectContaining({ roomId: 'room-agent-ctl', repeatMode: 'one' }))

    roomSync.currentRoom.playback.is_playing = false
    emitBackendEvent('agent-playback-control', { action: 'play', target_device_id: 'desktop' })
    expect(mockCall).toHaveBeenCalledWith('room_play', expect.objectContaining({ roomId: 'room-agent-ctl' }))

    // play_track must NOT be intercepted by Room coordinator — it switches to Personal playback
    mockCall.mockClear()
    emitBackendEvent('agent-playback-control', {
      action: 'play_track',
      target_device_id: 'desktop',
      track: personalTrack2,
    })
    expect(audioState.currentTrack?.id).toBe('pers-2')
    expect(mockCall).not.toHaveBeenCalledWith('room_skip', expect.anything())

    // In Personal mode, 'next' advances the Personal player normally
    roomSync.selectPlaybackSource('personal')
    audioState.playTrack(personalTrack1, [personalTrack1, personalTrack2])
    mockCall.mockClear()
    emitBackendEvent('agent-playback-control', { action: 'next', target_device_id: 'desktop' })
    expect(audioState.currentTrack?.id).toBe('pers-2')
    expect(mockCall).not.toHaveBeenCalledWith('room_skip', expect.anything())

    roomSync.cleanupRoomLocal()
  })
})
