import { describe, it, expect, vi, beforeEach, afterEach } from 'vitest'
import { RoomSyncService } from '../lib/roomSync.svelte'

// ── Hoisted Mock State ──────────────────────────────────────────────────────
const {
  mockCall,
  mockSubscribe,
  mockDeviceId,
  mockDeviceName,
  mockAudioStop,
  mockWebAudioSeek,
  mockWebAudioPlay,
  mockWebAudioPause,
  mockWebAudioResume,
  mockWebAudioStop,
  mockWebAudioDestroy,
  mockWebAudioSetVolume,
  mockWebAudioSetPlaybackRate,
  audioTimeBox,
  syncActiveBox,
  isTauriBox,
} = vi.hoisted(() => ({
  mockCall: vi.fn(),
  mockSubscribe: vi.fn().mockImplementation(() => Promise.resolve(() => {})),
  mockDeviceId: 'dev-stress-challenger',
  mockDeviceName: 'Challenger Node',
  mockAudioStop: vi.fn(),
  mockWebAudioSeek: vi.fn(),
  mockWebAudioPlay: vi.fn().mockResolvedValue(undefined),
  mockWebAudioPause: vi.fn(),
  mockWebAudioResume: vi.fn().mockResolvedValue(undefined),
  mockWebAudioStop: vi.fn(),
  mockWebAudioDestroy: vi.fn(),
  mockWebAudioSetVolume: vi.fn(),
  mockWebAudioSetPlaybackRate: vi.fn(),
  audioTimeBox: { current: 10.0 },
  syncActiveBox: { current: false },
  isTauriBox: { current: false },
}))

// Provide dummy document in Node test environment so WebAudioPlayer instantiates
if (typeof globalThis.document === 'undefined') {
  globalThis.document = {} as any
}

vi.mock('../lib/backend', () => ({
  call: (...args: any[]) => mockCall(...args),
  subscribe: (...args: any[]) => mockSubscribe(...args),
  isTauri: () => isTauriBox.current,
  fileUrl: (path: string) => `http://localhost:37711/api/file?path=${encodeURIComponent(path)}`,
}))

vi.mock('../lib/deviceSync', () => ({
  deviceId: () => mockDeviceId,
  deviceName: () => mockDeviceName,
  setRoomSyncActive: (active: boolean) => {
    syncActiveBox.current = active
  },
  isRoomSyncActive: () => syncActiveBox.current,
  publishSnapshot: vi.fn(async () => {}),
  setRoomPlaybackCoordinator: vi.fn(),
  getRoomPlaybackCoordinator: vi.fn(),
  notifyPersonalPlaybackStarted: vi.fn(),
}))

vi.mock('../lib/audio.svelte', () => ({
  audioState: {
    stop: () => mockAudioStop(),
    isPlaying: false,
    currentTime: 0,
  },
  formatDuration: (s: number) => `${Math.floor(s / 60)}:${String(Math.floor(s % 60)).padStart(2, '0')}`,
  resolveCoverUrl: (c: string) => c,
  mapRustTrack: (t: any) => t,
}))

vi.mock('../lib/webAudio', () => ({
  WebAudioPlayer: class MockWebAudioPlayer {
    seek(s: number) {
      audioTimeBox.current = s
      mockWebAudioSeek(s)
    }
    play = (...args: any[]) => mockWebAudioPlay(...args)
    pause = () => mockWebAudioPause()
    resume = () => mockWebAudioResume()
    stop = () => mockWebAudioStop()
    destroy = () => mockWebAudioDestroy()
    setVolume = (v: number) => mockWebAudioSetVolume(v)
    setPlaybackRate = (r: number) => mockWebAudioSetPlaybackRate(r)
    isBufferingOrSeeking = () => false
    get currentTime() {
      return audioTimeBox.current
    }
  },
}))

describe('Adversarial Stress Test: roomSync Reactive Store & Audio Engine', () => {
  let listeners: Record<string, (e: { payload: any }) => Promise<void> | void> = {}
  let roomSync: RoomSyncService

  beforeEach(() => {
    vi.clearAllMocks()
    listeners = {}
    syncActiveBox.current = false
    audioTimeBox.current = 10.0
    isTauriBox.current = false

    mockSubscribe.mockImplementation((event: string, handler: (e: { payload: any }) => Promise<void> | void) => {
      listeners[event] = handler
      return Promise.resolve(() => {
        delete listeners[event]
      })
    })

    roomSync = new RoomSyncService()
  })

  afterEach(() => {
    roomSync?.destroy()
  })

  // ═══════════════════════════════════════════════════════════════════════════
  // 1. Clock Drift Tolerance Boundary
  // ═══════════════════════════════════════════════════════════════════════════
  describe('1. Clock Drift Tolerance Boundary (Tolerance = 2.0s)', () => {
    async function setupPlayingTrack() {
      roomSync.currentRoom = {
        meta: {
          id: 'room-drift-test',
          name: 'Drift Test Room',
          description: '',
          visibility: 'public',
          has_password: false,
          owner_device_id: 'dev-owner',
          owner_name: 'Owner',
          cover_url: '',
          max_members: 10,
          playback_mode: 'sync',
          created_at: 1000,
        },
        members: {
          [mockDeviceId]: {
            device_id: mockDeviceId,
            device_name: mockDeviceName,
            role: 'listener',
            joined_at: 1,
            last_seen_at: 1,
          },
        },
        playback: {
          track: null,
          position_seconds: 0,
          is_playing: false,
          volume: 80,
          queue: [],
        },
      }

      // Initial track playback sync
      audioTimeBox.current = 10.0
      await listeners['room-state']?.({
        payload: {
          room_id: 'room-drift-test',
          track: {
            id: 'track-drift-1',
            title: 'Drift Track',
            artist: 'Drift Artist',
            duration: 300,
            cover_url: '',
            file_path: '/audio/drift.mp3',
          },
          position_seconds: 10.0,
          is_playing: true,
          volume: 80,
          queue: [],
        },
      })

      mockWebAudioSeek.mockClear()
      mockWebAudioSetPlaybackRate.mockClear()
    }

    it('<= 0.2s deadband -> resets playbackRate to 1.0 with NO seek triggered', async () => {
      await setupPlayingTrack()

      audioTimeBox.current = 10.0
      await listeners['room-state']?.({
        payload: {
          room_id: 'room-drift-test',
          track: {
            id: 'track-drift-1',
            title: 'Drift Track',
            artist: 'Drift Artist',
            duration: 300,
            cover_url: '',
            file_path: '/audio/drift.mp3',
          },
          position_seconds: 10.2, // drift = +0.2s
          is_playing: true,
          volume: 80,
          queue: [],
        },
      })

      expect(mockWebAudioSeek).not.toHaveBeenCalled()
      expect(mockWebAudioSetPlaybackRate).toHaveBeenCalledWith(1.0)
      expect(roomSync.localCurrentTime).toBe(10.2)
    })

    it('moderate 2.01s positive drift (|10.0 - 12.01| = 2.01s) -> smooth PLL speedup, NO hard seek', async () => {
      await setupPlayingTrack()

      audioTimeBox.current = 10.0
      await listeners['room-state']?.({
        payload: {
          room_id: 'room-drift-test',
          track: {
            id: 'track-drift-1',
            title: 'Drift Track',
            artist: 'Drift Artist',
            duration: 300,
            cover_url: '',
            file_path: '/audio/drift.mp3',
          },
          position_seconds: 12.01, // drift = +2.01s (inside 0.2s..3.0s PLL zone)
          is_playing: true,
          volume: 80,
          queue: [],
        },
      })

      expect(mockWebAudioSeek).not.toHaveBeenCalled()
      expect(mockWebAudioSetPlaybackRate).toHaveBeenCalledTimes(1)
      const rate = mockWebAudioSetPlaybackRate.mock.calls[0][0]
      expect(rate).toBeGreaterThan(1.0)
      expect(rate).toBeLessThanOrEqual(1.05)
      expect(roomSync.localCurrentTime).toBe(12.01)
    })

    it('moderate negative drift -2.01s (|10.0 - 7.99| = 2.01s) -> smooth PLL slowdown, NO hard seek', async () => {
      await setupPlayingTrack()

      audioTimeBox.current = 10.0
      await listeners['room-state']?.({
        payload: {
          room_id: 'room-drift-test',
          track: {
            id: 'track-drift-1',
            title: 'Drift Track',
            artist: 'Drift Artist',
            duration: 300,
            cover_url: '',
            file_path: '/audio/drift.mp3',
          },
          position_seconds: 7.99, // drift = -2.01s (inside 0.2s..3.0s PLL zone)
          is_playing: true,
          volume: 80,
          queue: [],
        },
      })

      expect(mockWebAudioSeek).not.toHaveBeenCalled()
      expect(mockWebAudioSetPlaybackRate).toHaveBeenCalledTimes(1)
      const rate = mockWebAudioSetPlaybackRate.mock.calls[0][0]
      expect(rate).toBeLessThan(1.0)
      expect(rate).toBeGreaterThanOrEqual(0.95)
      expect(roomSync.localCurrentTime).toBe(7.99)
    })

    it('large > 3.0s drift after startup/seek cooldown (+3.01s and -3.01s) -> hard seek MUST trigger', async () => {
      vi.useFakeTimers()
      try {
        vi.setSystemTime(new Date('2026-01-01T00:00:00Z'))
        await setupPlayingTrack()

        // Advance past 5000ms startup cooldown
        vi.advanceTimersByTime(5100)
        audioTimeBox.current = 10.0
        await listeners['room-state']?.({
          payload: {
            room_id: 'room-drift-test',
            track: {
              id: 'track-drift-1',
              title: 'Drift Track',
              artist: 'Drift Artist',
              duration: 300,
              cover_url: '',
              file_path: '/audio/drift.mp3',
            },
            position_seconds: 13.01, // drift = +3.01s
            is_playing: true,
            volume: 80,
            queue: [],
          },
        })

        expect(mockWebAudioSeek).toHaveBeenCalledTimes(1)
        expect(mockWebAudioSeek).toHaveBeenCalledWith(13.01)
        expect(roomSync.localCurrentTime).toBe(13.01)

        // Advance past 5000ms cooldown for negative jump > 3.0s
        mockWebAudioSeek.mockClear()
        vi.advanceTimersByTime(5100)
        audioTimeBox.current = 13.01
        await listeners['room-state']?.({
          payload: {
            room_id: 'room-drift-test',
            track: {
              id: 'track-drift-1',
              title: 'Drift Track',
              artist: 'Drift Artist',
              duration: 300,
              cover_url: '',
              file_path: '/audio/drift.mp3',
            },
            position_seconds: 9.99, // drift = -3.02s
            is_playing: true,
            volume: 80,
            queue: [],
          },
        })

        expect(mockWebAudioSeek).toHaveBeenCalledTimes(1)
        expect(mockWebAudioSeek).toHaveBeenCalledWith(9.99)
        expect(roomSync.localCurrentTime).toBe(9.99)
      } finally {
        vi.useRealTimers()
      }
    })

    it('large drift (> 5.0s) while paused -> NO seek triggered', async () => {
      await setupPlayingTrack()

      audioTimeBox.current = 10.0
      await listeners['room-state']?.({
        payload: {
          room_id: 'room-drift-test',
          track: {
            id: 'track-drift-1',
            title: 'Drift Track',
            artist: 'Drift Artist',
            duration: 300,
            cover_url: '',
            file_path: '/audio/drift.mp3',
          },
          position_seconds: 25.0, // drift = 15.0s, but is_playing = false
          is_playing: false,
          volume: 80,
          queue: [],
        },
      })

      expect(mockWebAudioSeek).not.toHaveBeenCalled()
      expect(mockWebAudioPause).toHaveBeenCalled()
      expect(roomSync.isPlaying).toBe(false)
    })

    it('desktop Tauri mode: exactly 2.0s drift does NOT seek, 2.01s drift triggers audio_seek', async () => {
      isTauriBox.current = true
      const desktopSync = new RoomSyncService()
      desktopSync.currentRoom = {
        meta: {
          id: 'room-tauri-drift',
          name: 'Tauri Drift Room',
          description: '',
          visibility: 'public',
          has_password: false,
          owner_device_id: 'dev-owner',
          owner_name: 'Owner',
          cover_url: '',
          max_members: 10,
          playback_mode: 'sync',
          created_at: 1000,
        },
        members: {},
        playback: {
          track: null,
          position_seconds: 0,
          is_playing: false,
          volume: 80,
          queue: [],
        },
      }

      mockCall.mockClear()
      mockCall.mockResolvedValue({ ok: true })

      // Initial playback sync
      await listeners['room-state']?.({
        payload: {
          room_id: 'room-tauri-drift',
          track: {
            id: 'track-tauri-1',
            title: 'Tauri Song',
            artist: 'Artist',
            duration: 300,
            cover_url: '',
            file_path: '/desktop/audio.mp3',
          },
          position_seconds: 10.0,
          is_playing: true,
          volume: 80,
          queue: [],
        },
      })

      expect(mockCall).toHaveBeenCalledWith('audio_play', expect.objectContaining({
        filePath: '/desktop/audio.mp3',
        startOffset: 10.0,
      }))
      mockCall.mockClear()

      // Exact 2.0s drift -> NO seek
      await listeners['room-state']?.({
        payload: {
          room_id: 'room-tauri-drift',
          track: {
            id: 'track-tauri-1',
            title: 'Tauri Song',
            artist: 'Artist',
            duration: 300,
            cover_url: '',
            file_path: '/desktop/audio.mp3',
          },
          position_seconds: 12.0,
          is_playing: true,
          volume: 80,
          queue: [],
        },
      })
      expect(mockCall).not.toHaveBeenCalledWith('audio_seek', expect.anything())

      // 2.01s drift -> triggers audio_seek
      await listeners['room-state']?.({
        payload: {
          room_id: 'room-tauri-drift',
          track: {
            id: 'track-tauri-1',
            title: 'Tauri Song',
            artist: 'Artist',
            duration: 300,
            cover_url: '',
            file_path: '/desktop/audio.mp3',
          },
          position_seconds: 12.01,
          is_playing: true,
          volume: 80,
          queue: [],
        },
      })
      expect(mockCall).toHaveBeenCalledWith('audio_seek', { seconds: 12.01, channel: 'room' })

      // Negative -2.01s drift -> triggers audio_seek
      mockCall.mockClear()
      await listeners['room-state']?.({
        payload: {
          room_id: 'room-tauri-drift',
          track: {
            id: 'track-tauri-1',
            title: 'Tauri Song',
            artist: 'Artist',
            duration: 300,
            cover_url: '',
            file_path: '/desktop/audio.mp3',
          },
          position_seconds: 9.99, // |12.01 - 9.99| = 2.02s > 2.0s
          is_playing: true,
          volume: 80,
          queue: [],
        },
      })
      expect(mockCall).toHaveBeenCalledWith('audio_seek', { seconds: 9.99, channel: 'room' })

      desktopSync.destroy()
    })
  })

  // ═══════════════════════════════════════════════════════════════════════════
  // 2. Malformed / Unexpected SSE Event Payloads
  // ═══════════════════════════════════════════════════════════════════════════
  describe('2. Malformed & Unexpected SSE Event Payloads', () => {
    beforeEach(() => {
      roomSync.currentRoom = {
        meta: {
          id: 'room-malformed-test',
          name: 'Malformed Test Room',
          description: '',
          visibility: 'public',
          has_password: false,
          owner_device_id: 'dev-owner',
          owner_name: 'Owner',
          cover_url: '',
          max_members: 10,
          playback_mode: 'sync',
          created_at: 1000,
        },
        members: {
          [mockDeviceId]: {
            device_id: mockDeviceId,
            device_name: mockDeviceName,
            role: 'listener',
            joined_at: 1,
            last_seen_at: 1,
          },
        },
        playback: {
          track: { id: 'track-valid', title: 'Valid Song', artist: 'Artist', duration: 180, cover_url: '', file_path: '/valid.mp3' },
          position_seconds: 40,
          is_playing: true,
          volume: 80,
          queue: [
            { id: 'q1', track_id: 'track-valid', position: 0, added_by: 'dev-owner', added_at: 1, title: 'Valid Song', artist: 'Artist', duration: 180, cover_url: '' },
          ],
        },
      }
    })

    it('room-state with null track halts audio and sets currentTrack to null without throwing', async () => {
      await expect(
        listeners['room-state']?.({
          payload: {
            room_id: 'room-malformed-test',
            track: null,
            position_seconds: 0,
            is_playing: false,
            volume: 80,
            queue: [],
          },
        })
      ).resolves.not.toThrow()

      expect(roomSync.currentTrack).toBeNull()
      expect(roomSync.isPlaying).toBe(false)
      expect(mockWebAudioStop).toHaveBeenCalled()
    })

    it('room-state with negative position does not crash store', async () => {
      await expect(
        listeners['room-state']?.({
          payload: {
            room_id: 'room-malformed-test',
            track: { id: 'track-valid', title: 'Valid Song', artist: 'Artist', duration: 180, cover_url: '', file_path: '/valid.mp3' },
            position_seconds: -15.5,
            is_playing: true,
            volume: 80,
            queue: [],
          },
        })
      ).resolves.not.toThrow()

      expect(roomSync.localCurrentTime).toBe(-15.5)
      expect(roomSync.isPlaying).toBe(true)
    })

    it('room-state with NaN position does NOT trigger seek or throw', async () => {
      mockWebAudioSeek.mockClear()

      await expect(
        listeners['room-state']?.({
          payload: {
            room_id: 'room-malformed-test',
            track: { id: 'track-valid', title: 'Valid Song', artist: 'Artist', duration: 180, cover_url: '', file_path: '/valid.mp3' },
            position_seconds: NaN,
            is_playing: true,
            volume: 80,
            queue: [],
          },
        })
      ).resolves.not.toThrow()

      expect(Number.isNaN(roomSync.localCurrentTime)).toBe(true)
      // NaN > 2.0 evaluates to false in JavaScript, so seek must not trigger
      expect(mockWebAudioSeek).not.toHaveBeenCalled()
    })

    it('room-state with missing/undefined queue gracefully preserves existing queue', async () => {
      expect(roomSync.queue).toHaveLength(1)

      await listeners['room-state']?.({
        payload: {
          room_id: 'room-malformed-test',
          track: { id: 'track-valid', title: 'Valid Song', artist: 'Artist', duration: 180, cover_url: '', file_path: '/valid.mp3' },
          position_seconds: 50,
          is_playing: true,
          volume: 80,
          queue: undefined as any,
        },
      })

      expect(roomSync.queue).toHaveLength(1)
      expect(roomSync.queue[0].title).toBe('Valid Song')
    })

    it('room-state with foreign room ID is completely ignored', async () => {
      const beforeTime = roomSync.localCurrentTime

      await listeners['room-state']?.({
        payload: {
          room_id: 'different-room-999',
          track: { id: 'track-foreign', title: 'Foreign Song', artist: 'Unknown', duration: 200, cover_url: '' },
          position_seconds: 120,
          is_playing: false,
          volume: 20,
          queue: [],
        },
      })

      expect(roomSync.localCurrentTime).toBe(beforeTime)
      expect(roomSync.currentTrack?.title).toBe('Valid Song')
    })

    it('room-member-joined with missing fields does not crash the store', () => {
      expect(() => {
        listeners['room-member-joined']?.({
          payload: {
            room_id: 'room-malformed-test',
            device_id: 'dev-ghost-1',
            device_name: undefined as any,
            role: undefined as any,
          },
        })
      }).not.toThrow()

      expect(roomSync.members.find((m) => m.device_id === 'dev-ghost-1')).toBeDefined()
    })

    it('room-deleted for a DIFFERENT room ID does NOT delete the current room', () => {
      expect(roomSync.isInRoom).toBe(true)

      listeners['room-deleted']?.({
        payload: {
          room_id: 'other-deleted-room-id',
        },
      })

      expect(roomSync.isInRoom).toBe(true)
      expect(roomSync.currentRoom?.meta.id).toBe('room-malformed-test')
    })

    it('room-deleted matching current room ID cleans up state, halts audio, and restores device sync', () => {
      const { isRoomSyncActive } = vi.importActual('../lib/deviceSync') as any || {}
      syncActiveBox.current = true
      expect(roomSync.isInRoom).toBe(true)

      listeners['room-deleted']?.({
        payload: {
          room_id: 'room-malformed-test',
        },
      })

      expect(roomSync.isInRoom).toBe(false)
      expect(roomSync.currentRoom).toBeNull()
      expect(roomSync.myRole).toBe('listener')
      expect(roomSync.localCurrentTime).toBe(0)
      expect(mockWebAudioStop).toHaveBeenCalled()
      expect(syncActiveBox.current).toBe(false)
    })
  })

  // ═══════════════════════════════════════════════════════════════════════════
  // 3. RBAC Role Transition Edge Cases
  // ═══════════════════════════════════════════════════════════════════════════
  describe('3. Dynamic RBAC Role Transitions & Jukebox Mode Switching', () => {
    beforeEach(() => {
      roomSync.currentRoom = {
        meta: {
          id: 'room-rbac-test',
          name: 'RBAC Test Room',
          description: '',
          visibility: 'public',
          has_password: false,
          owner_device_id: 'dev-owner',
          owner_name: 'Owner',
          cover_url: '',
          max_members: 10,
          playback_mode: 'sync',
          created_at: 1000,
        },
        members: {
          [mockDeviceId]: {
            device_id: mockDeviceId,
            device_name: mockDeviceName,
            role: 'owner',
            joined_at: 1,
            last_seen_at: 1,
          },
        },
        playback: {
          track: { id: 't-1', title: 'Playing Song', artist: 'Artist', duration: 180, cover_url: '' },
          position_seconds: 30,
          is_playing: true,
          volume: 80,
          queue: [],
        },
      }
      roomSync.myRole = 'owner'
    })

    it('dynamically demoting host or DJ to listener while playing immediately revokes control permissions', () => {
      // Initially Host / Owner
      expect(roomSync.canControlPlayback).toBe(true)
      expect(roomSync.canManageQueue).toBe(true)
      expect(roomSync.canManageMembers).toBe(true)
      expect(roomSync.isOwner).toBe(true)

      // Demote to DJ
      listeners['room-member-joined']?.({
        payload: {
          room_id: 'room-rbac-test',
          device_id: mockDeviceId,
          device_name: mockDeviceName,
          role: 'dj',
        },
      })
      expect(roomSync.myRole).toBe('dj')
      expect(roomSync.isDj).toBe(true)
      expect(roomSync.canControlPlayback).toBe(true)
      expect(roomSync.canManageQueue).toBe(true)
      expect(roomSync.canManageMembers).toBe(false) // DJs cannot manage members

      // Demote to Listener while audio is playing
      listeners['room-member-joined']?.({
        payload: {
          room_id: 'room-rbac-test',
          device_id: mockDeviceId,
          device_name: mockDeviceName,
          role: 'listener',
        },
      })
      expect(roomSync.myRole).toBe('listener')
      expect(roomSync.isListener).toBe(true)
      expect(roomSync.canControlPlayback).toBe(false)
      expect(roomSync.canManageQueue).toBe(false)
      expect(roomSync.canAddToQueue).toBe(false)
      expect(roomSync.canManageMembers).toBe(false)
    })

    it('dynamically promoting listener to DJ immediately grants playback and queue control', () => {
      roomSync.myRole = 'listener'
      expect(roomSync.canControlPlayback).toBe(false)

      listeners['room-member-joined']?.({
        payload: {
          room_id: 'room-rbac-test',
          device_id: mockDeviceId,
          device_name: mockDeviceName,
          role: 'dj',
        },
      })

      expect(roomSync.myRole).toBe('dj')
      expect(roomSync.canControlPlayback).toBe(true)
      expect(roomSync.canManageQueue).toBe(true)
      expect(roomSync.canAddToQueue).toBe(true)
    })

    it('changing playback mode from jukebox to sync revokes queue add permission for listeners', () => {
      roomSync.myRole = 'listener'
      roomSync.currentRoom!.meta.playback_mode = 'jukebox'

      // In jukebox mode, listeners can add to queue
      expect(roomSync.canAddToQueue).toBe(true)

      // Switch to sync mode
      roomSync.currentRoom!.meta.playback_mode = 'sync'
      expect(roomSync.canAddToQueue).toBe(false)
    })

    it('changing playback mode from sync to jukebox grants queue add permission for listeners', () => {
      roomSync.myRole = 'listener'
      roomSync.currentRoom!.meta.playback_mode = 'sync'

      expect(roomSync.canAddToQueue).toBe(false)

      // Switch to jukebox mode
      roomSync.currentRoom!.meta.playback_mode = 'jukebox'
      expect(roomSync.canAddToQueue).toBe(true)
    })
  })

  // ═══════════════════════════════════════════════════════════════════════════
  // 4. Rapid Consecutive Command Execution (Play/Pause/Skip Storms)
  // ═══════════════════════════════════════════════════════════════════════════
  describe('4. Rapid Command Execution & Storm Concurrency', () => {
    beforeEach(() => {
      roomSync.currentRoom = {
        meta: {
          id: 'room-storm-test',
          name: 'Storm Room',
          description: '',
          visibility: 'public',
          has_password: false,
          owner_device_id: 'dev-owner',
          owner_name: 'Owner',
          cover_url: '',
          max_members: 10,
          playback_mode: 'sync',
          created_at: 1000,
        },
        members: {},
        playback: {
          track: null,
          position_seconds: 0,
          is_playing: false,
          volume: 80,
          queue: [],
        },
      }
    })

    it('50 rapid alternating play/pause storm resolves without unhandled rejection or lockup', async () => {
      mockCall.mockResolvedValue({ ok: true })

      const stormPromises = Array.from({ length: 50 }, (_, i) => {
        return i % 2 === 0 ? roomSync.play() : roomSync.pause()
      })

      const results = await Promise.all(stormPromises)
      expect(results).toHaveLength(50)
      expect(mockCall).toHaveBeenCalledTimes(50)
    })

    it('100 rapid concurrent seek calls resolve cleanly and accurately dispatch payloads', async () => {
      mockCall.mockResolvedValue({ ok: true })

      const seekPromises = Array.from({ length: 100 }, (_, i) => {
        return roomSync.seek(i * 0.25)
      })

      const results = await Promise.all(seekPromises)
      expect(results).toHaveLength(100)
      expect(mockCall).toHaveBeenCalledTimes(100)
      expect(mockCall).toHaveBeenLastCalledWith('room_seek', expect.objectContaining({
        roomId: 'room-storm-test',
        seconds: 24.75,
      }))
    })

    it('interleaved multi-command storm (play, pause, skip, previous, volume, queue) executes concurrently', async () => {
      mockCall.mockResolvedValue({ ok: true })

      const operations = [
        roomSync.play(),
        roomSync.pause(),
        roomSync.skip(),
        roomSync.previous(),
        roomSync.seek(42),
        roomSync.setVolume(75),
        roomSync.addToQueue('storm-track-1'),
        roomSync.removeFromQueue(0),
        roomSync.reorderQueue(0, 2),
        roomSync.clearQueue(),
      ]

      const results = await Promise.all(operations)
      expect(results).toHaveLength(10)
      expect(mockCall).toHaveBeenCalledTimes(10)
    })

    it('handles simulated backend 429/500 errors during storms without corrupting store state', async () => {
      // First call fails with 429 Too Many Requests
      mockCall.mockRejectedValueOnce(new Error('Rate limit exceeded: 429'))
      // Second call succeeds
      mockCall.mockResolvedValueOnce({ ok: true })

      await expect(roomSync.play()).rejects.toThrow('Rate limit exceeded: 429')
      await expect(roomSync.pause()).resolves.toEqual({ ok: true })

      expect(roomSync.isInRoom).toBe(true)
    })

    it('handles rapid join/leave room cycles cleanly updating mutual exclusion state', async () => {
      for (let i = 0; i < 5; i++) {
        mockCall.mockResolvedValueOnce({
          role: 'listener',
          room: {
            meta: { id: `churn-room-${i}`, name: `Churn Room ${i}`, playback_mode: 'sync' },
            members: {},
            playback: { track: null, position_seconds: 0, is_playing: false, volume: 80, queue: [] },
          },
        })

        await roomSync.joinRoom(`churn-room-${i}`)
        expect(roomSync.isInRoom).toBe(true)
        expect(syncActiveBox.current).toBe(true)

        mockCall.mockResolvedValueOnce({ ok: true })
        await roomSync.leaveRoom()
        expect(roomSync.isInRoom).toBe(false)
        expect(syncActiveBox.current).toBe(false)
      }
    })
  })
})
