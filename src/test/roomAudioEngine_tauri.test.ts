import { describe, it, expect, vi, beforeEach, afterEach } from 'vitest'

let mockIsTauri = true
const mockCall = vi.fn()
const listeners: Record<string, ((e: { payload: any }) => void)[]> = {}
const mockUnlisten = vi.fn()

vi.mock('../lib/backend', () => ({
  call: (...args: any[]) => mockCall(...args),
  subscribe: (event: string, handler: (e: { payload: any }) => void) => {
    if (!listeners[event]) listeners[event] = []
    listeners[event].push(handler)
    return Promise.resolve(() => {
      mockUnlisten(event)
      const idx = listeners[event]?.indexOf(handler) ?? -1
      if (idx >= 0) listeners[event].splice(idx, 1)
    })
  },
  isTauri: () => mockIsTauri,
  fileUrl: (path: string) => `http://localhost:37711/api/file?path=${encodeURIComponent(path)}`,
}))

vi.mock('../lib/deviceSync', () => ({
  deviceId: () => 'dev-tauri-desktop',
  deviceName: () => 'Ứng dụng máy tính',
  setRoomSyncActive: vi.fn(),
  isRoomSyncActive: () => true,
  publishSnapshot: vi.fn(),
  setRoomPlaybackCoordinator: vi.fn(),
  getRoomPlaybackCoordinator: vi.fn(),
  notifyPersonalPlaybackStarted: vi.fn(),
}))

vi.mock('../lib/audio.svelte', () => ({
  audioState: {
    stop: vi.fn(),
    isPlaying: false,
    currentTime: 0,
  },
}))

describe('RoomAudioEngine Tauri Desktop audio-position tracking', () => {
  beforeEach(() => {
    vi.clearAllMocks()
    mockIsTauri = true
    for (const key of Object.keys(listeners)) {
      delete listeners[key]
    }
  })

  afterEach(async () => {
    const { roomSync } = await import('../lib/roomSync.svelte')
    roomSync.destroy()
  })

  it('subscribes to room-audio-position on Tauri desktop, uses isolated room channel, and suspends/resumes without false seeks', async () => {
    const { RoomAudioEngine } = await import('../lib/roomSync.svelte')
    const engine = new RoomAudioEngine()

    // Wait for async subscription in constructor
    await new Promise((r) => setTimeout(r, 10))

    const posListeners = listeners['room-audio-position']
    expect(posListeners).toBeDefined()
    expect(posListeners?.length).toBeGreaterThan(0)

    // Simulate play on isolated 'room' channel
    mockCall.mockResolvedValue({ ok: true })
    await engine.play('/music/song.flac', 10.0)
    expect(mockCall).toHaveBeenCalledWith(
      'audio_play',
      expect.objectContaining({ filePath: '/music/song.flac', startOffset: 10.0, channel: 'room' }),
    )

    expect(engine.getPosition()).toBe(10.0)

    // Emit native room-audio-position event from Tauri engine: [pos: 12.5, is_playing: true]
    for (const h of listeners['room-audio-position'] ?? []) {
      h({ payload: [12.5, true] })
    }

    // Position must be updated!
    expect(engine.getPosition()).toBe(12.5)

    // Suspend room channel in-place (keeps currentTrackId warm for instant switch back!)
    mockCall.mockClear()
    engine.suspend()
    expect(mockCall).toHaveBeenCalledWith('audio_pause', { channel: 'room' })

    // Resume at 13.0s (drift = 0.5s < 2.0s) -> must call audio_resume WITHOUT forcing a decoder seek!
    mockCall.mockClear()
    await engine.syncPlayback(
      { id: 'track-1', title: 'Tauri Song', artist: 'Artist', duration: 200, cover_url: '', file_path: '/music/song.flac' },
      13.0,
      true,
      80,
      async () => '/music/song.flac',
    )

    expect(mockCall).toHaveBeenCalledWith('audio_resume', { channel: 'room' })
    expect(mockCall).not.toHaveBeenCalledWith('audio_seek', expect.anything())

    // Cleanup: stop() should invoke audio_stop on 'room' channel and unlisten
    engine.stop()
    expect(mockCall).toHaveBeenCalledWith('audio_stop', { channel: 'room' })
    expect(mockUnlisten).toHaveBeenCalledWith('room-audio-position')
    expect(engine.getPosition()).toBe(0)
  })

  it('unsubscribes and cleans up room-audio-position listener on destroy()', async () => {
    const { RoomAudioEngine } = await import('../lib/roomSync.svelte')
    const engine = new RoomAudioEngine()
    await new Promise((r) => setTimeout(r, 10))

    engine.destroy()
    expect(mockUnlisten).toHaveBeenCalledWith('room-audio-position')
  })

  it('resets currentTrackId to null if resolveFilePath fails in syncPlayback', async () => {
    const { RoomAudioEngine } = await import('../lib/roomSync.svelte')
    const engine = new RoomAudioEngine()

    // Track with no file_path and resolver returning null
    const missingTrack = { id: 'missing-track-1', title: 'Missing', artist: 'None', duration: 100, cover_url: '' }
    await engine.syncPlayback(missingTrack, 0, true, 80, async () => null)

    // Next time when resolve succeeds, it should attempt play rather than thinking it is already loaded
    let loaded = false
    mockCall.mockImplementation((cmd) => {
      if (cmd === 'audio_play') loaded = true
      return Promise.resolve({ ok: true })
    })

    await engine.syncPlayback(missingTrack, 0, true, 80, async () => '/resolved/path.mp3')
    expect(loaded).toBe(true)

    engine.destroy()
  })

  it('invokes onError on desktop audio_play failure, skips cancel/abort errors, and clears via onPlaybackReady', async () => {
    const { RoomAudioEngine } = await import('../lib/roomSync.svelte')
    const onError = vi.fn()
    const onPlaybackReady = vi.fn()
    const engine = new RoomAudioEngine({ onError, onPlaybackReady })
    await new Promise((r) => setTimeout(r, 10))

    // 1. Real desktop audio_play failure surfaces to onError with current trackId
    mockCall.mockImplementation((cmd) => {
      if (cmd === 'audio_play') {
        return Promise.reject(new Error('yt-dlp failed to download stream audio: HTTP 429'))
      }
      return Promise.resolve({ ok: true })
    })
    await engine.syncPlayback(
      { id: 'yt-track-1', title: 'Shape', artist: 'BSB', duration: 229, cover_url: '', video_id: 'OT5msu-dap8' },
      0,
      true,
      80,
      async () => 'yt:OT5msu-dap8',
    )
    expect(onError).toHaveBeenCalledTimes(1)
    expect(onError).toHaveBeenCalledWith(
      'yt-dlp failed to download stream audio: HTTP 429',
      'yt-track-1',
    )

    // 2. Abort/cancel errors must NOT surface as user-visible playback errors
    onError.mockClear()
    mockCall.mockImplementation((cmd) => {
      if (cmd === 'audio_play') {
        return Promise.reject(new Error('Stream cancelled'))
      }
      return Promise.resolve({ ok: true })
    })
    await engine.play('yt:iFa6I9KN63Q', 0)
    expect(onError).not.toHaveBeenCalled()

    // 3. Async room-audio-error event also surfaces unless abort/cancel
    for (const h of listeners['room-audio-error'] ?? []) {
      h({ payload: 'Audio output init failed: device lost' })
      h({ payload: 'yt-dlp download aborted' })
    }
    expect(onError).toHaveBeenCalledTimes(1)
    expect(onError).toHaveBeenCalledWith('Audio output init failed: device lost', 'yt-track-1')

    // 4. Subsequent successful play notifies onPlaybackReady so UI clears error state
    mockCall.mockImplementation(() => Promise.resolve({ ok: true }))
    await engine.play('yt:OT5msu-dap8', 12)
    expect(onPlaybackReady).toHaveBeenCalledWith('yt-track-1')

    engine.destroy()
  })
})
