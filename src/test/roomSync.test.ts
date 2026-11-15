import { describe, it, expect, vi, beforeEach, afterEach } from 'vitest'

// Mock backend
const mockCall = vi.fn()
const mockSubscribe = vi.fn()

let mockIsTauri = false

vi.mock('../lib/backend', () => ({
  call: (...args: any[]) => mockCall(...args),
  subscribe: (...args: any[]) => mockSubscribe(...args),
  isTauri: () => mockIsTauri,
  fileUrl: (path: string) => `http://localhost:37711/api/file?path=${encodeURIComponent(path)}`,
}))

// Mock deviceSync
let mockDeviceId = 'dev-test-123'
let mockDeviceName = 'Test Device'

vi.mock('../lib/deviceSync', () => {
  let roomSyncActive = false
  let coordinator: any = null
  return {
    deviceId: () => mockDeviceId,
    deviceName: () => mockDeviceName,
    setRoomSyncActive: (active: boolean) => {
      roomSyncActive = active
    },
    isRoomSyncActive: () => roomSyncActive,
    publishSnapshot: vi.fn(async () => {}),
    setRoomPlaybackCoordinator: (c: any) => { coordinator = c },
    getRoomPlaybackCoordinator: () => coordinator,
    notifyPersonalPlaybackStarted: () => coordinator?.onPersonalPlay?.(),
  }
})

// Mock audioState
const mockAudioStop = vi.fn()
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

describe('Wave R2: Svelte 5 roomSync Reactive Store', () => {
  let listeners: Record<string, (e: { payload: any }) => void> = {}

  beforeEach(async () => {
    vi.clearAllMocks()
    listeners = {}
    mockSubscribe.mockImplementation((event: string, handler: (e: { payload: any }) => void) => {
      listeners[event] = handler
      return Promise.resolve(() => {
        delete listeners[event]
      })
    })
    const { roomSync } = await import('../lib/roomSync.svelte')
    roomSync.setupSseListeners()
  })

  afterEach(async () => {
    const { roomSync } = await import('../lib/roomSync.svelte')
    roomSync.destroy()
  })

  it('initializes with default non-room state and listener role', async () => {
    const { roomSync } = await import('../lib/roomSync.svelte')

    expect(roomSync.isInRoom).toBe(false)
    expect(roomSync.currentRoom).toBeNull()
    expect(roomSync.myRole).toBe('listener')
    expect(roomSync.members).toEqual([])
    expect(roomSync.queue).toEqual([])
    expect(roomSync.playbackState).toBeNull()
    expect(roomSync.isPlaying).toBe(false)
    expect(roomSync.currentTrack).toBeNull()
    expect(roomSync.driftTolerance).toBe(2.0)

    // RBAC
    expect(roomSync.isOwner).toBe(false)
    expect(roomSync.isDj).toBe(false)
    expect(roomSync.isListener).toBe(true)
    expect(roomSync.canControlPlayback).toBe(false)
    expect(roomSync.canManageQueue).toBe(false)
    expect(roomSync.canAddToQueue).toBe(false)
    expect(roomSync.canManageMembers).toBe(false)
  })

  it('correctly calculates derived RBAC permissions for owner, dj, and jukebox listeners', async () => {
    const { roomSync } = await import('../lib/roomSync.svelte')

    // Simulate Owner
    roomSync.myRole = 'owner'
    expect(roomSync.isOwner).toBe(true)
    expect(roomSync.isDj).toBe(false)
    expect(roomSync.canControlPlayback).toBe(true)
    expect(roomSync.canManageQueue).toBe(true)
    expect(roomSync.canAddToQueue).toBe(true)
    expect(roomSync.canManageMembers).toBe(true)

    // Simulate DJ
    roomSync.myRole = 'dj'
    expect(roomSync.isOwner).toBe(false)
    expect(roomSync.isDj).toBe(true)
    expect(roomSync.canControlPlayback).toBe(true)
    expect(roomSync.canManageQueue).toBe(true)
    expect(roomSync.canAddToQueue).toBe(true)
    expect(roomSync.canManageMembers).toBe(false)

    // Simulate Listener in Sync Mode
    roomSync.myRole = 'listener'
    roomSync.currentRoom = {
      meta: {
        id: 'r1',
        name: 'Sync Room',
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
      playback: { track: null, position_seconds: 0, is_playing: false, volume: 80, queue: [] },
    }
    expect(roomSync.canControlPlayback).toBe(false)
    expect(roomSync.canManageQueue).toBe(false)
    expect(roomSync.canAddToQueue).toBe(false)

    // Simulate Listener in Jukebox Mode
    roomSync.currentRoom.meta.playback_mode = 'jukebox'
    expect(roomSync.canControlPlayback).toBe(false)
    expect(roomSync.canAddToQueue).toBe(true) // Listeners can add to queue in jukebox mode!
  })

  it('wraps all 20 room commands with accurate arguments and mutual exclusion', async () => {
    const { roomSync } = await import('../lib/roomSync.svelte')
    const { isRoomSyncActive } = await import('../lib/deviceSync')

    // 1. room_create
    mockCall.mockResolvedValueOnce({ meta: { id: 'r1', name: 'Chill Room' }, members: {}, playback: {} })
    await roomSync.createRoom({ name: 'Chill Room', playbackMode: 'sync' })
    expect(mockCall).toHaveBeenCalledWith('room_create', expect.objectContaining({
      name: 'Chill Room',
      playbackMode: 'sync',
      ownerDeviceId: 'dev-test-123',
    }))

    // 2. room_update
    mockCall.mockResolvedValueOnce({ id: 'r1', name: 'Updated Name' })
    await roomSync.updateRoom('r1', { name: 'Updated Name' })
    expect(mockCall).toHaveBeenCalledWith('room_update', expect.objectContaining({
      roomId: 'r1',
      name: 'Updated Name',
      deviceId: 'dev-test-123',
    }))

    // 3. room_list
    mockCall.mockResolvedValueOnce([])
    await roomSync.listRooms()
    expect(mockCall).toHaveBeenCalledWith('room_list', expect.objectContaining({
      deviceId: 'dev-test-123',
    }))

    // 4. room_get
    mockCall.mockResolvedValueOnce({ meta: { id: 'r1' }, members: {}, playback: {} })
    await roomSync.getRoom('r1')
    expect(mockCall).toHaveBeenCalledWith('room_get', { roomId: 'r1', room_id: 'r1' })

    // 5. room_join (Mutual exclusion check: stops audioState, sets isRoomSyncActive)
    mockCall.mockResolvedValueOnce({
      role: 'owner',
      room: {
        meta: { id: 'r1', name: 'Chill Room', playback_mode: 'sync' },
        members: { 'dev-test-123': { device_id: 'dev-test-123', device_name: 'Test Device', role: 'owner', joined_at: 1, last_seen_at: 1 } },
        playback: { track: null, position_seconds: 0, is_playing: false, volume: 80, queue: [] },
      },
    })
    await roomSync.joinRoom('r1')
    expect(mockAudioStop).toHaveBeenCalled()
    expect(isRoomSyncActive()).toBe(true)
    expect(roomSync.isInRoom).toBe(true)
    expect(roomSync.myRole).toBe('owner')
    expect(mockCall).toHaveBeenCalledWith('room_join', expect.objectContaining({
      roomId: 'r1',
      deviceId: 'dev-test-123',
    }))

    // 6. room_play
    mockCall.mockResolvedValueOnce({ ok: true })
    await roomSync.play()
    expect(mockCall).toHaveBeenCalledWith('room_play', expect.objectContaining({ roomId: 'r1' }))

    // 7. room_pause
    mockCall.mockResolvedValueOnce({ ok: true })
    await roomSync.pause()
    expect(mockCall).toHaveBeenCalledWith('room_pause', expect.objectContaining({ roomId: 'r1' }))

    // 8. room_skip
    mockCall.mockResolvedValueOnce({ ok: true })
    await roomSync.skip()
    expect(mockCall).toHaveBeenCalledWith('room_skip', expect.objectContaining({ roomId: 'r1' }))

    // 9. room_previous
    mockCall.mockResolvedValueOnce({ ok: true })
    await roomSync.previous()
    expect(mockCall).toHaveBeenCalledWith('room_previous', expect.objectContaining({ roomId: 'r1' }))

    // 10. room_seek
    mockCall.mockResolvedValueOnce({ ok: true })
    await roomSync.seek(45.5)
    expect(mockCall).toHaveBeenCalledWith('room_seek', expect.objectContaining({ roomId: 'r1', seconds: 45.5 }))

    // 11. room_set_volume
    mockCall.mockResolvedValueOnce({ ok: true })
    await roomSync.setVolume(70)
    expect(mockCall).toHaveBeenCalledWith('room_set_volume', expect.objectContaining({ roomId: 'r1', value: 70 }))

    // 12. room_queue_add
    mockCall.mockResolvedValueOnce({ ok: true })
    await roomSync.addToQueue('track-abc')
    expect(mockCall).toHaveBeenCalledWith('room_queue_add', expect.objectContaining({ roomId: 'r1', trackId: 'track-abc' }))

    // 13. room_queue_remove
    mockCall.mockResolvedValueOnce({ ok: true })
    await roomSync.removeFromQueue(2)
    expect(mockCall).toHaveBeenCalledWith('room_queue_remove', expect.objectContaining({ roomId: 'r1', position: 2 }))

    // 14. room_queue_reorder
    mockCall.mockResolvedValueOnce({ ok: true })
    await roomSync.reorderQueue(1, 4)
    expect(mockCall).toHaveBeenCalledWith('room_queue_reorder', expect.objectContaining({ roomId: 'r1', from: 1, to: 4 }))

    // 15. room_queue_clear
    mockCall.mockResolvedValueOnce({ ok: true })
    await roomSync.clearQueue()
    expect(mockCall).toHaveBeenCalledWith('room_queue_clear', expect.objectContaining({ roomId: 'r1' }))

    // 16. room_queue_add_playlist
    mockCall.mockResolvedValueOnce({ ok: true })
    await roomSync.addPlaylistToQueue('pl-1')
    expect(mockCall).toHaveBeenCalledWith('room_queue_add_playlist', expect.objectContaining({ roomId: 'r1', playlistId: 'pl-1' }))

    // 17. room_kick
    mockCall.mockResolvedValueOnce({ ok: true })
    await roomSync.kickMember('dev-target-9')
    expect(mockCall).toHaveBeenCalledWith('room_kick', expect.objectContaining({ roomId: 'r1', targetDeviceId: 'dev-target-9' }))

    // 18. room_set_role
    mockCall.mockResolvedValueOnce({ ok: true })
    await roomSync.setRole('dev-target-9', 'dj')
    expect(mockCall).toHaveBeenCalledWith('room_set_role', expect.objectContaining({ roomId: 'r1', targetDeviceId: 'dev-target-9', role: 'dj' }))

    // 19. room_leave
    mockCall.mockResolvedValueOnce({ ok: true })
    await roomSync.leaveRoom()
    expect(mockCall).toHaveBeenCalledWith('room_leave', expect.objectContaining({ roomId: 'r1' }))
    expect(roomSync.isInRoom).toBe(false)
    expect(isRoomSyncActive()).toBe(false) // mutual exclusion restored

    // 20. room_delete
    mockCall.mockResolvedValueOnce({ ok: true })
    await roomSync.deleteRoom('r1')
    expect(mockCall).toHaveBeenCalledWith('room_delete', expect.objectContaining({ roomId: 'r1' }))
  })

  it('processes incoming SSE events: room-state, member-joined, member-left, queue-changed, deleted', async () => {
    const { roomSync } = await import('../lib/roomSync.svelte')

    // Initial state inside room
    roomSync.currentRoom = {
      meta: {
        id: 'room-sse-test',
        name: 'SSE Test Room',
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
        'dev-owner': { device_id: 'dev-owner', device_name: 'Owner', role: 'owner', joined_at: 1, last_seen_at: 1 },
      },
      playback: { track: null, position_seconds: 0, is_playing: false, volume: 80, queue: [] },
    }
    roomSync.myRole = 'listener'

    // 1. room-state event
    const roomStateHandler = listeners['room-state']
    expect(roomStateHandler).toBeDefined()
    roomStateHandler({
      payload: {
        room_id: 'room-sse-test',
        track: { id: 't-1', title: 'Song 1', artist: 'Artist 1', duration: 180, cover_url: '' },
        position_seconds: 42.5,
        is_playing: true,
        volume: 75,
        queue: [{ id: 't-1', track_id: 't-1', position: 0, added_by: 'owner', added_at: 1, title: 'Song 1', artist: 'Artist 1', duration: 180, cover_url: '' }],
      },
    })
    expect(roomSync.isPlaying).toBe(true)
    expect(roomSync.currentTrack?.title).toBe('Song 1')
    expect(roomSync.localCurrentTime).toBe(42.5)
    expect(roomSync.queue).toHaveLength(1)

    // 2. room-member-joined event
    const memberJoinedHandler = listeners['room-member-joined']
    expect(memberJoinedHandler).toBeDefined()
    memberJoinedHandler({
      payload: {
        room_id: 'room-sse-test',
        device_id: 'dev-new-member',
        device_name: 'New Friend',
        role: 'listener',
      },
    })
    expect(roomSync.members).toHaveLength(2)

    // 3. room-queue-changed event
    const queueChangedHandler = listeners['room-queue-changed']
    expect(queueChangedHandler).toBeDefined()
    queueChangedHandler({
      payload: {
        room_id: 'room-sse-test',
        queue: [
          { id: 't-1', track_id: 't-1', position: 0, added_by: 'owner', added_at: 1, title: 'Song 1', artist: 'Artist 1', duration: 180, cover_url: '' },
          { id: 't-2', track_id: 't-2', position: 1, added_by: 'owner', added_at: 2, title: 'Song 2', artist: 'Artist 2', duration: 200, cover_url: '' },
        ],
      },
    })
    expect(roomSync.queue).toHaveLength(2)

    // 4. room-member-left (other member)
    const memberLeftHandler = listeners['room-member-left']
    expect(memberLeftHandler).toBeDefined()
    memberLeftHandler({
      payload: {
        room_id: 'room-sse-test',
        device_id: 'dev-new-member',
      },
    })
    expect(roomSync.members).toHaveLength(1)

    // 5. room-deleted event
    const roomDeletedHandler = listeners['room-deleted']
    expect(roomDeletedHandler).toBeDefined()
    roomDeletedHandler({
      payload: {
        room_id: 'room-sse-test',
      },
    })
    expect(roomSync.isInRoom).toBe(false)
    expect(roomSync.currentRoom).toBeNull()
  })

  it('triggers auto cleanup when current client device is kicked / leaves via room-member-left', async () => {
    const { roomSync } = await import('../lib/roomSync.svelte')
    const { isRoomSyncActive } = await import('../lib/deviceSync')

    roomSync.currentRoom = {
      meta: {
        id: 'room-kick-test',
        name: 'Kick Test',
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
      playback: { track: null, position_seconds: 0, is_playing: false, volume: 80, queue: [] },
    }

    const memberLeftHandler = listeners['room-member-left']
    // Client itself is kicked
    memberLeftHandler({
      payload: {
        room_id: 'room-kick-test',
        device_id: 'dev-test-123', // Matches selfDeviceId
      },
    })

    expect(roomSync.isInRoom).toBe(false)
    expect(roomSync.currentRoom).toBeNull()
    expect(isRoomSyncActive()).toBe(false)
  })

  // ── Wave R3 Integration Tests ──────────────────────────────────────────────

  it('preserves existing joined_at timestamp when member role updates via room-member-joined', async () => {
    const { roomSync } = await import('../lib/roomSync.svelte')

    const initialJoinedAt = 1600000000
    roomSync.currentRoom = {
      meta: { id: 'room-role-test', name: 'Role Test', visibility: 'public', playback_mode: 'sync' } as any,
      members: {
        'dev-user-1': {
          device_id: 'dev-user-1',
          device_name: 'User 1',
          role: 'listener',
          joined_at: initialJoinedAt,
          last_seen_at: initialJoinedAt,
        },
      },
      playback: { track: null, position_seconds: 0, is_playing: false, volume: 80, queue: [] },
    }

    const memberJoinedHandler = listeners['room-member-joined']
    expect(memberJoinedHandler).toBeDefined()

    // Promote member to DJ
    memberJoinedHandler({
      payload: {
        room_id: 'room-role-test',
        device_id: 'dev-user-1',
        device_name: 'User 1 (Promoted)',
        role: 'dj',
      },
    })

    const member = roomSync.currentRoom.members['dev-user-1']
    expect(member.role).toBe('dj')
    // Must preserve initial joined_at timestamp!
    expect(member.joined_at).toBe(initialJoinedAt)
  })

  it('coordinates mutual exclusion: handlePersonalPlaybackStarted pauses room if host/dj and stops room audio', async () => {
    const { roomSync } = await import('../lib/roomSync.svelte')

    roomSync.currentRoom = {
      meta: { id: 'room-mut-test', name: 'MutEx Room', visibility: 'public', playback_mode: 'sync' } as any,
      members: {},
      playback: { track: null, position_seconds: 10, is_playing: true, volume: 80, queue: [] },
    }
    roomSync.myRole = 'owner'
    mockCall.mockResolvedValueOnce({ ok: true })

    const pauseSpy = vi.spyOn(roomSync, 'pause')
    await roomSync.handlePersonalPlaybackStarted()

    expect(pauseSpy).toHaveBeenCalled()
  })

  it('coordinates mutual exclusion: roomSync.play stops personal playback', async () => {
    const { roomSync } = await import('../lib/roomSync.svelte')
    mockAudioStop.mockClear()
    mockCall.mockResolvedValueOnce({ ok: true })

    roomSync.currentRoom = {
      meta: { id: 'room-play-test', name: 'Play Test', visibility: 'public', playback_mode: 'sync' } as any,
      members: {},
      playback: { track: null, position_seconds: 0, is_playing: false, volume: 80, queue: [] },
    }

    await roomSync.play()
    expect(mockAudioStop).toHaveBeenCalled()
    expect(mockCall).toHaveBeenCalledWith('room_play', expect.anything())
  })

  // ── Phase 4.2: AI Agent Room Integration (agent-room-action) ──────────────

  it('agent-room-action sync_joined hydrates room via room_get without double-calling room_join, enforces mutual exclusion, and dispatches omni-navigate-rooms', async () => {
    const { roomSync } = await import('../lib/roomSync.svelte')
    const { isRoomSyncActive } = await import('../lib/deviceSync')
    mockAudioStop.mockClear()
    mockCall.mockClear()

    const prevWindow = (globalThis as any).window
    const navEvents: any[] = []
    ;(globalThis as any).window = {
      dispatchEvent: (ev: any) => {
        if (ev?.type === 'omni-navigate-rooms') {
          navEvents.push(ev.detail)
        }
        return true
      },
    }

    try {
      // 1. Ignore event targeting a different device
      const agentRoomHandler = listeners['agent-room-action']
      expect(agentRoomHandler).toBeDefined()
      await roomSync.handleAgentRoomAction({
        action: 'sync_joined',
        room_id: 'room-other',
        target_device_id: 'dev-someone-else',
      })
      expect(mockCall).not.toHaveBeenCalled()
      expect(roomSync.isInRoom).toBe(false)

      // 2. Hydrate room when target_device_id matches local deviceId()
      mockCall.mockResolvedValueOnce({
        meta: {
          id: 'room-ai-1',
          name: 'Lo-Fi Study',
          description: '',
          visibility: 'public',
          has_password: false,
          owner_device_id: 'dev-test-123',
          owner_name: 'Test Device',
          cover_url: '',
          max_members: 0,
          playback_mode: 'jukebox',
          created_at: 1700000000,
        },
        members: {
          'dev-test-123': {
            device_id: 'dev-test-123',
            device_name: 'Test Device',
            role: 'owner',
            joined_at: 1700000000,
            last_seen_at: 1700000000,
          },
        },
        playback: {
          track: null,
          position_seconds: 12.5,
          is_playing: false,
          volume: 80,
          queue: [],
        },
      })

      await roomSync.handleAgentRoomAction({
        action: 'sync_joined',
        room_id: 'room-ai-1',
        target_device_id: 'dev-test-123',
      })

      expect(mockAudioStop).toHaveBeenCalledTimes(1)
      expect(isRoomSyncActive()).toBe(true)
      expect(mockCall).toHaveBeenCalledTimes(1)
      expect(mockCall).toHaveBeenCalledWith('room_get', { roomId: 'room-ai-1', room_id: 'room-ai-1' })
      expect(mockCall).not.toHaveBeenCalledWith('room_join', expect.anything())
      expect(roomSync.currentRoom?.meta.id).toBe('room-ai-1')
      expect(roomSync.myRole).toBe('owner')
      expect(roomSync.localCurrentTime).toBe(12.5)
      expect(navEvents).toEqual([{ room_id: 'room-ai-1' }])
    } finally {
      if (prevWindow === undefined) {
        delete (globalThis as any).window
      } else {
        ;(globalThis as any).window = prevWindow
      }
    }
  })

  it('agent-room-action supports desktop fallback when isTauri() is true and cleans up only matching room on sync_left', async () => {
    const { roomSync } = await import('../lib/roomSync.svelte')
    const { isRoomSyncActive } = await import('../lib/deviceSync')
    mockIsTauri = true

    try {
      mockCall.mockResolvedValueOnce({
        meta: {
          id: 'room-desktop-a2a',
          name: 'Desktop Room',
          description: '',
          visibility: 'private',
          has_password: true,
          owner_device_id: 'desktop',
          owner_name: 'Omni Desktop',
          cover_url: '',
          max_members: 0,
          playback_mode: 'sync',
          created_at: 1700000100,
        },
        members: {
          desktop: {
            device_id: 'desktop',
            device_name: 'Omni Desktop',
            role: 'owner',
            joined_at: 1700000100,
            last_seen_at: 1700000100,
          },
        },
        playback: {
          track: null,
          position_seconds: 0,
          is_playing: false,
          volume: 80,
          queue: [],
        },
      })

      await roomSync.handleAgentRoomAction({
        action: 'sync_joined',
        room_id: 'room-desktop-a2a',
        target_device_id: 'desktop',
      })
      expect(roomSync.isInRoom).toBe(true)
      expect(roomSync.myRole).toBe('owner')
      expect(roomSync.effectiveDeviceId()).toBe('desktop')
      expect(isRoomSyncActive()).toBe(true)

      // Subsequent UI controls on Desktop must authenticate with 'desktop' (not random localStorage UUID)
      mockCall.mockResolvedValueOnce({ ok: true })
      await roomSync.play()
      expect(mockCall).toHaveBeenCalledWith('room_play', expect.objectContaining({
        roomId: 'room-desktop-a2a',
        deviceId: 'desktop',
        device_id: 'desktop',
      }))

      mockCall.mockResolvedValueOnce({ ok: true })
      await roomSync.pause()
      expect(mockCall).toHaveBeenCalledWith('room_pause', expect.objectContaining({
        roomId: 'room-desktop-a2a',
        deviceId: 'desktop',
        device_id: 'desktop',
      }))

      mockCall.mockResolvedValueOnce({ ok: true })
      await roomSync.addToQueue('track-99')
      expect(mockCall).toHaveBeenCalledWith('room_queue_add', expect.objectContaining({
        roomId: 'room-desktop-a2a',
        trackId: 'track-99',
        deviceId: 'desktop',
        device_id: 'desktop',
      }))

      // Deleting an unrelated room must NOT eject from the active room
      await roomSync.handleAgentRoomAction({
        action: 'sync_left',
        room_id: 'some-other-room-id',
        target_device_id: 'desktop',
      })
      expect(roomSync.isInRoom).toBe(true)
      expect(isRoomSyncActive()).toBe(true)

      // Leaving via UI button must send device_id: 'desktop' and reset effectiveDeviceId back to local UUID
      mockCall.mockResolvedValueOnce({ ok: true }) // room_leave
      mockCall.mockResolvedValueOnce({ ok: true }) // audio_stop in Tauri mode
      await roomSync.leaveRoom()
      expect(mockCall).toHaveBeenCalledWith('room_leave', expect.objectContaining({
        roomId: 'room-desktop-a2a',
        deviceId: 'desktop',
        device_id: 'desktop',
      }))
      expect(roomSync.isInRoom).toBe(false)
      expect(roomSync.currentRoom).toBeNull()
      expect(roomSync.effectiveDeviceId()).toBe('dev-test-123')
      expect(isRoomSyncActive()).toBe(false)
    } finally {
      mockIsTauri = false
    }
  })

  it('aborts in-flight sync_joined hydration cleanly when sync_left arrives before room_get resolves (zero ghost audio or resurrected state)', async () => {
    const { roomSync } = await import('../lib/roomSync.svelte')
    const { isRoomSyncActive } = await import('../lib/deviceSync')
    mockIsTauri = true
    mockCall.mockClear()

    let resolveGetRoom!: (val: any) => void
    mockCall.mockImplementation((cmd: string) => {
      if (cmd === 'room_get') {
        return new Promise((resolve) => {
          resolveGetRoom = resolve
        })
      }
      return Promise.resolve({ ok: true })
    })

    const prevWindow = (globalThis as any).window
    const navEvents: any[] = []
    ;(globalThis as any).window = {
      dispatchEvent: (ev: any) => {
        if (ev?.type === 'omni-navigate-rooms') {
          navEvents.push(ev.detail)
        }
        return true
      },
    }

    try {
      // 1. Start sync_joined — blocks awaiting room_get
      const joinPromise = roomSync.handleAgentRoomAction({
        action: 'sync_joined',
        room_id: 'room-burst-race',
        target_device_id: 'dev-test-123',
      })
      expect(roomSync.isConnecting).toBe(true)

      // 2. Before room_get resolves, sync_left arrives for the same room
      await roomSync.handleAgentRoomAction({
        action: 'sync_left',
        room_id: 'room-burst-race',
        target_device_id: 'dev-test-123',
      })
      expect(roomSync.isConnecting).toBe(false)
      expect(isRoomSyncActive()).toBe(false)

      // 3. Now let the delayed room_get resolve with a playing track
      resolveGetRoom({
        meta: {
          id: 'room-burst-race',
          name: 'Ghost Race Room',
          description: '',
          visibility: 'public',
          has_password: false,
          owner_device_id: 'dev-test-123',
          owner_name: 'Test Device',
          cover_url: '',
          max_members: 0,
          playback_mode: 'sync',
          created_at: 1700000200,
        },
        members: {
          'dev-test-123': {
            device_id: 'dev-test-123',
            device_name: 'Test Device',
            role: 'owner',
            joined_at: 1700000200,
            last_seen_at: 1700000200,
          },
        },
        playback: {
          track: { id: 't-ghost', title: 'Ghost Song', artist: 'Artist', duration: 200, cover_url: '', file_path: '/tmp/ghost.mp3' },
          position_seconds: 15,
          is_playing: true,
          volume: 80,
          queue: [],
        },
      })
      await joinPromise

      // Must NOT resurrect room state, must NOT start audio_play, and must NOT dispatch navigation
      expect(roomSync.isInRoom).toBe(false)
      expect(roomSync.currentRoom).toBeNull()
      expect(isRoomSyncActive()).toBe(false)
      expect(mockCall).not.toHaveBeenCalledWith('audio_play', expect.anything())
      expect(navEvents).toEqual([])
    } finally {
      mockIsTauri = false
      if (prevWindow === undefined) {
        delete (globalThis as any).window
      } else {
        ;(globalThis as any).window = prevWindow
      }
    }
  })

  it('formatActiveToolStatus maps room_manage to localized playback tool label', async () => {
    const { formatActiveToolStatus } = await import('../lib/omniContextHelpers')
    const label = formatActiveToolStatus('room_manage', (k) => `i18n:${k}`)
    expect(label).toBe('i18n:omni_context.tool_playback')
  })

  it('updateRoom and room-meta-changed SSE keep both currentRoom.meta and rooms directory in sync', async () => {
    const { roomSync } = await import('../lib/roomSync.svelte')

    const baseMeta = {
      id: 'room-edit-1',
      name: 'Original Lounge',
      description: 'Initial vibe',
      visibility: 'public' as const,
      has_password: false,
      owner_device_id: 'dev-test-123',
      owner_name: 'Test Device',
      cover_url: '',
      max_members: 0,
      playback_mode: 'sync' as const,
      created_at: 1700000300,
      member_count: 2,
    }

    roomSync.rooms = [
      { ...baseMeta },
      { ...baseMeta, id: 'room-other', name: 'Other Room' },
    ]
    roomSync.currentRoom = {
      meta: { ...baseMeta },
      members: {},
      playback: {
        track: null,
        position_seconds: 0,
        is_playing: false,
        volume: 80,
        queue: [],
      },
    }
    roomSync.myRole = 'owner'
    roomSync.setMemberToken('room-edit-1', 'tok-owner-edit')

    mockCall.mockResolvedValueOnce({
      ...baseMeta,
      name: 'Acoustic Midnight',
      description: 'Updated late-night session',
    })

    const updated = await roomSync.updateRoom('room-edit-1', {
      name: 'Acoustic Midnight',
      description: 'Updated late-night session',
    })

    expect(updated.name).toBe('Acoustic Midnight')
    expect(updated.description).toBe('Updated late-night session')
    expect(mockCall).toHaveBeenCalledWith('room_update', expect.objectContaining({
      roomId: 'room-edit-1',
      name: 'Acoustic Midnight',
      description: 'Updated late-night session',
      deviceId: 'dev-test-123',
      memberToken: 'tok-owner-edit',
    }))
    expect(roomSync.currentRoom?.meta.name).toBe('Acoustic Midnight')
    expect(roomSync.currentRoom?.meta.description).toBe('Updated late-night session')
    expect(roomSync.rooms.find((r) => r.id === 'room-edit-1')?.name).toBe('Acoustic Midnight')
    expect(roomSync.rooms.find((r) => r.id === 'room-edit-1')?.description).toBe('Updated late-night session')

    // Directory-only browser (not inside any room) still receives live SSE room-meta-changed updates
    roomSync.currentRoom = null
    listeners['room-meta-changed']?.({
      payload: {
        room_id: 'room-edit-1',
        meta: {
          ...baseMeta,
          name: 'Cleared Desc Room',
          description: '',
        },
      },
    })

    expect(roomSync.rooms.find((r) => r.id === 'room-edit-1')?.name).toBe('Cleared Desc Room')
    expect(roomSync.rooms.find((r) => r.id === 'room-edit-1')?.description).toBe('')
    expect(roomSync.rooms.find((r) => r.id === 'room-other')?.name).toBe('Other Room')
  })
})
