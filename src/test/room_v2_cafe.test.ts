/**
 * Room v2 Café Multi-Tenant Hardening Suite (Milestone V2-2 & V2-3)
 *
 * Verifies:
 * 1. Guest Mode (`setGuestMode(true)`):
 *    - `shouldMirror` returns `false` even when another device has a fresh playing snapshot.
 *    - `publishSnapshot` does NOT invoke `publish_playback_state`.
 * 2. `RoomSyncService`:
 *    - `member_token` & `creator_token` persistence in `localStorage` and forwarding on room commands.
 *    - `room-requests-changed`, `room-owner-changed`, and `room-meta-changed` SSE updates.
 *    - Independent `localHeadphoneVolume` vs `sync_volume === true` shared volume behavior.
 *    - `saveCurrentRoomPreset` & `reopenSavedPreset` (`room_create` + `room_join` + `room_queue_add_batch`).
 *    - `yt:<videoId>` online stream path fallback in `RoomAudioEngine.syncPlayback`.
 * 3. `OmniContextPane` / room context structure (`attachRoomContextToPayload`):
 *    - `members_count` computed accurately from `Record<string, RoomMember>`.
 *    - `current_track` and `pending_requests_count` included inside `parsed.room`.
 */

import { describe, it, expect, vi, beforeEach, afterEach } from 'vitest'

const {
  mockCall,
  mockSubscribe,
  mockState,
  mockWebPlay,
  mockWebPause,
  mockWebResume,
  mockWebSeek,
  mockWebSetVolume,
  mockWebStop,
  mockWebDestroy,
} = vi.hoisted(() => {
  if (typeof (globalThis as any).document === 'undefined') {
    ;(globalThis as any).document = {}
  }
  return {
    mockCall: vi.fn(),
    mockSubscribe: vi.fn((..._args: any[]) => Promise.resolve(() => {})),
    mockState: { isTauri: false },
    mockWebPlay: vi.fn(async () => {}),
    mockWebPause: vi.fn(),
    mockWebResume: vi.fn(async () => {}),
    mockWebSeek: vi.fn(),
    mockWebSetVolume: vi.fn(),
    mockWebStop: vi.fn(),
    mockWebDestroy: vi.fn(),
  }
})

vi.mock('../lib/backend', () => ({
  call: (...args: any[]) => mockCall(...args),
  subscribe: (...args: any[]) => mockSubscribe(...args),
  isTauri: () => mockState.isTauri,
  apiBaseUrl: () => 'http://127.0.0.1:37711',
  authToken: () => 'guest-token-test',
  fileUrl: (p: string) => `http://127.0.0.1:37711/api/file?path=${encodeURIComponent(p)}`,
  streamUrl: (id: string) => `http://127.0.0.1:37711/api/stream?v=${encodeURIComponent(id)}`,
  youtubeIdFromPath: (p?: string | null) => (p?.startsWith('yt:') ? p.slice(3) : null),
}))

vi.mock('../lib/webAudio', () => ({
  WebAudioPlayer: class {
    currentTime = 0
    play = mockWebPlay
    pause = mockWebPause
    resume = mockWebResume
    seek = mockWebSeek
    setVolume = mockWebSetVolume
    stop = mockWebStop
    destroy = mockWebDestroy
  },
}))

vi.mock('../lib/audio.svelte', () => ({
  audioState: {
    stop: vi.fn(),
    isPlaying: false,
    currentTime: 0,
  },
}))

import {
  setGuestMode,
  isGuestMode,
  shouldMirror,
  publishSnapshot,
  setRoomSyncActive,
  deviceId,
  type PlaybackSnapshot,
} from '../lib/deviceSync'
import { RoomSyncService, RoomAudioEngine, type RoomData, type RoomMeta } from '../lib/roomSync.svelte'
import { attachRoomContextToPayload, buildAgentContextPayload } from '../lib/omniContextHelpers'

function makeRoomData(overrides?: Partial<RoomMeta>): RoomData {
  const selfId = deviceId()
  return {
    meta: {
      id: 'room-cafe-1',
      name: 'Café Acoustic Corner',
      description: 'Chill afternoon',
      visibility: 'public',
      has_password: false,
      owner_device_id: selfId,
      owner_name: 'Host A',
      cover_url: '',
      max_members: 20,
      playback_mode: 'sync',
      created_at: 1700000000,
      is_pinned: false,
      repeat_mode: 'off',
      request_policy: 'approval',
      sync_volume: false,
      ...overrides,
    },
    members: {
      [selfId]: {
        device_id: selfId,
        device_name: 'Host A',
        role: 'owner',
        joined_at: 1700000000,
        last_seen_at: 1700000005,
      },
      'guest-bob': {
        device_id: 'guest-bob',
        device_name: 'Bob',
        role: 'listener',
        joined_at: 1700000010,
        last_seen_at: 1700000015,
      },
    },
    playback: {
      track: {
        id: 't-local-1',
        title: 'Nàng Thơ',
        artist: 'Hoàng Dũng',
        duration: 254,
        cover_url: '',
        file_path: '/music/nang_tho.flac',
      },
      position_seconds: 12,
      is_playing: true,
      volume: 65,
      queue: [
        {
          id: 't-2',
          track_id: 't-2',
          position: 0,
          added_by: selfId,
          added_at: 1700000020,
          title: 'Có Hẹn Với Thanh Xuân',
          artist: 'MONSTAR',
          duration: 218,
          cover_url: '',
          file_path: '/music/thanh_xuan.mp3',
        },
      ],
    },
    requests: [],
  }
}

describe('Room v2 Café Multi-Tenant Hardening (Vitest)', () => {
  let sseHandlers: Record<string, (e: { payload: any }) => any> = {}
  let service: RoomSyncService

  beforeEach(() => {
    vi.clearAllMocks()
    localStorage.clear()
    localStorage.setItem('omni_device_id', 'guest-alice-dev')
    mockState.isTauri = false
    setGuestMode(false)
    setRoomSyncActive(false)
    sseHandlers = {}
    mockSubscribe.mockImplementation((event: string, cb: (e: { payload: any }) => any) => {
      sseHandlers[event] = cb
      return Promise.resolve(() => {
        delete sseHandlers[event]
      })
    })
    service = new RoomSyncService()
  })

  afterEach(() => {
    service.destroy()
    setGuestMode(false)
    setRoomSyncActive(false)
  })

  describe('1. Guest Mode Isolation (shouldMirror & publishSnapshot)', () => {
    it('returns false from shouldMirror and blocks publish_playback_state when guest mode is active', async () => {
      const nowSecs = Math.floor(Date.now() / 1000)
      const cafeSpeakerSnapshot: PlaybackSnapshot = {
        device_id: 'desktop-cafe-main',
        device_name: 'Café Main Speaker',
        track: { id: 't1', title: 'Jazz', artist: 'Trio' },
        position_seconds: 42,
        duration_seconds: 240,
        is_playing: true,
        volume: 80,
        shuffle: false,
        repeat_mode: 'all',
        updated_at: nowSecs,
      }

      // Standard non-guest browser mirrors active host
      expect(isGuestMode()).toBe(false)
      expect(shouldMirror(cafeSpeakerSnapshot, 'guest-alice-dev', nowSecs)).toBe(true)

      // Enable Café Guest Mode
      setGuestMode(true)
      expect(isGuestMode()).toBe(true)
      expect(shouldMirror(cafeSpeakerSnapshot, 'guest-alice-dev', nowSecs)).toBe(false)

      // Attempting to publish personal playback state in guest mode must be a strict no-op
      await publishSnapshot({
        device_id: 'guest-alice-dev',
        device_name: 'Alice iPhone',
        track: { id: 't2', title: 'My Headphone Track' },
        position_seconds: 5,
        duration_seconds: 180,
        is_playing: true,
        volume: 50,
        shuffle: false,
        repeat_mode: 'none',
      })
      expect(mockCall).not.toHaveBeenCalledWith('publish_playback_state', expect.anything())
    })
  })

  describe('2. RoomSyncService Token Persistence, SSE Events, Volume & Presets', () => {
    it('persists member_token and creator_token on createRoom and forwards them on room commands', async () => {
      const room = makeRoomData()
      mockCall.mockImplementation(async (cmd: string) => {
        if (cmd === 'room_create') {
          return {
            room,
            role: 'owner',
            member_token: 'mem-secret-xyz',
            creator_token: 'creator-secret-abc',
          }
        }
        if (cmd === 'room_join') {
          return {
            room,
            role: 'owner',
            member_token: 'mem-secret-rejoined',
          }
        }
        if (cmd === 'room_update') {
          return { ...room.meta, request_policy: 'auto' }
        }
        return { ok: true }
      })

      const created = await service.createRoom({ name: 'Café Acoustic Corner' })
      expect(created.meta.id).toBe('room-cafe-1')
      expect(service.getMemberToken('room-cafe-1')).toBe('mem-secret-xyz')
      expect(service.getCreatorToken('room-cafe-1')).toBe('creator-secret-abc')

      // Verify localStorage persistence
      expect(JSON.parse(localStorage.getItem('omni_room_member_tokens') || '{}')['room-cafe-1']).toBe(
        'mem-secret-xyz',
      )
      expect(
        JSON.parse(localStorage.getItem('omni_room_creator_tokens') || '{}')['room-cafe-1'],
      ).toBe('creator-secret-abc')

      // Join forwards creator_token and updates member_token
      await service.joinRoom('room-cafe-1')
      expect(mockCall).toHaveBeenCalledWith(
        'room_join',
        expect.objectContaining({
          room_id: 'room-cafe-1',
          creator_token: 'creator-secret-abc',
        }),
      )
      expect(service.getMemberToken('room-cafe-1')).toBe('mem-secret-rejoined')

      // Subsequent commands forward member_token and update local reactive state
      await service.requestSong('t-99', 'Tặng bàn số 5')
      expect(mockCall).toHaveBeenCalledWith(
        'room_request_add',
        expect.objectContaining({
          room_id: 'room-cafe-1',
          track_id: 't-99',
          note: 'Tặng bàn số 5',
          member_token: 'mem-secret-rejoined',
        }),
      )

      await service.setRepeatMode('room-cafe-1', 'all')
      expect(mockCall).toHaveBeenCalledWith(
        'room_set_repeat',
        expect.objectContaining({
          room_id: 'room-cafe-1',
          repeat_mode: 'all',
          member_token: 'mem-secret-rejoined',
        }),
      )
      expect(service.currentRoom?.meta.repeat_mode).toBe('all')

      await service.updateRoom('room-cafe-1', { requestPolicy: 'auto' })
      expect(service.currentRoom?.meta.request_policy).toBe('auto')
    })

    it('reacts to room-requests-changed, room-owner-changed, and room-meta-changed SSE broadcasts', async () => {
      const room = makeRoomData({ sync_volume: false })
      mockCall.mockResolvedValueOnce({
        room,
        role: 'owner',
        member_token: 'tok-owner',
      })
      await service.joinRoom('room-cafe-1')
      service.setLocalVolume(35)
      vi.clearAllMocks()

      // 1. room-requests-changed
      sseHandlers['room-requests-changed']({
        payload: {
          room_id: 'room-cafe-1',
          requests: [
            {
              id: 'req-1',
              room_id: 'room-cafe-1',
              track_id: 't-req-1',
              requested_by: 'guest-bob',
              requester_name: 'Bob',
              note: 'For table 3',
              upvotes: ['guest-bob', 'guest-carol'],
              created_at: 1700000100,
              title: 'Lạ Lùng',
              artist: 'Vũ.',
            },
          ],
        },
      })
      expect(service.requests.length).toBe(1)
      expect(service.pendingRequestsCount).toBe(1)
      expect(service.requests[0].upvotes.length).toBe(2)

      // 2. room-owner-changed (host transferred to Bob -> Alice demoted to dj)
      sseHandlers['room-owner-changed']({
        payload: {
          room_id: 'room-cafe-1',
          new_owner_device_id: 'guest-bob',
          new_owner_name: 'Bob',
          reason: 'manual_transfer',
        },
      })
      expect(service.currentRoom?.meta.owner_device_id).toBe('guest-bob')
      expect(service.myRole).toBe('dj')
      expect(service.currentRoom?.members['guest-bob'].role).toBe('owner')

      // 3. room-meta-changed: toggling sync_volume true applies room playback volume (65),
      //    toggling sync_volume false restores localHeadphoneVolume (35)
      sseHandlers['room-meta-changed']({
        payload: {
          room_id: 'room-cafe-1',
          meta: {
            ...room.meta,
            owner_device_id: 'guest-bob',
            sync_volume: true,
            repeat_mode: 'all',
            request_policy: 'off',
          },
        },
      })
      expect(service.currentRoom?.meta.sync_volume).toBe(true)
      expect(service.currentRoom?.meta.repeat_mode).toBe('all')
      expect(service.currentRoom?.meta.request_policy).toBe('off')
      expect(mockWebSetVolume).toHaveBeenLastCalledWith(65)

      // Also verify room-state SSE respects sync_volume === false vs true
      sseHandlers['room-meta-changed']({
        payload: {
          room_id: 'room-cafe-1',
          meta: {
            ...room.meta,
            sync_volume: false,
          },
        },
      })
      expect(mockWebSetVolume).toHaveBeenLastCalledWith(35)

      await sseHandlers['room-state']({
        payload: {
          room_id: 'room-cafe-1',
          track: room.playback.track,
          position_seconds: 13,
          is_playing: true,
          volume: 95,
          queue: room.playback.queue,
        },
      })
      // Independent headphone volume (35) preserved despite room volume 95!
      expect(mockWebSetVolume).toHaveBeenLastCalledWith(35)
    })

    it('saves current room preset and reopens it via room_create + room_join + room_queue_add_batch', async () => {
      const room = makeRoomData({ repeat_mode: 'all', request_policy: 'approval' })
      mockCall.mockResolvedValueOnce({
        room,
        role: 'owner',
        member_token: 'tok-1',
      })
      await service.joinRoom('room-cafe-1')

      service.saveCurrentRoomPreset('MorningAcousticSet')
      expect(service.savedPresets.length).toBe(1)
      const preset = service.savedPresets[0]
      expect(preset.name).toBe('MorningAcousticSet')
      expect(preset.track_ids).toEqual(['t-local-1', 't-2'])

      vi.clearAllMocks()
      const reopenedRoom = makeRoomData({ id: 'room-reopened-2', name: 'MorningAcousticSet' })
      mockCall.mockImplementation(async (cmd: string) => {
        if (cmd === 'room_create') {
          return {
            room: reopenedRoom,
            role: 'owner',
            member_token: 'tok-reopen-mem',
            creator_token: 'tok-reopen-creator',
          }
        }
        if (cmd === 'room_join') {
          return {
            room: reopenedRoom,
            role: 'owner',
            member_token: 'tok-reopen-mem',
          }
        }
        return { ok: true }
      })

      const res = await service.reopenSavedPreset(preset)
      expect(res.meta.id).toBe('room-reopened-2')
      expect(mockCall).toHaveBeenCalledWith(
        'room_create',
        expect.objectContaining({
          name: 'MorningAcousticSet',
          repeat_mode: 'all',
        }),
      )
      expect(mockCall).toHaveBeenCalledWith(
        'room_queue_add_batch',
        expect.objectContaining({
          room_id: 'room-reopened-2',
          track_ids: ['t-local-1', 't-2'],
          member_token: 'tok-reopen-mem',
        }),
      )
    })

    it('falls back to yt:<video_id> stream path in RoomAudioEngine.syncPlayback for online tracks', async () => {
      const engine = new RoomAudioEngine()
      const resolveSpy = vi.fn(async () => null)

      await engine.syncPlayback(
        {
          id: 'yt-track-1',
          title: 'Online Café Track',
          artist: 'Indie Artist',
          duration: 210,
          cover_url: '',
          file_path: '',
          source_type: 'youtube',
          video_id: 'dQw4w9WgXcQ',
        },
        8,
        true,
        70,
        resolveSpy,
      )

      expect(resolveSpy).not.toHaveBeenCalled()
      expect(mockWebPlay).toHaveBeenCalledWith('yt:dQw4w9WgXcQ', 8)
      engine.destroy()
    })
  })

  describe('3. OmniContextPane Room Context Serialization', () => {
    it('computes members_count from Record<string, RoomMember> and includes current_track & pending_requests_count', () => {
      const room = makeRoomData({
        is_pinned: true,
        repeat_mode: 'all',
        request_policy: 'approval',
        sync_volume: false,
      })

      const base = buildAgentContextPayload({
        currentTrack: null,
        isPlaying: false,
        isBuffering: false,
        bufferProgress: null,
        isMirroring: false,
        activeDeviceName: null,
        currentTime: 0,
        volume: 80,
        isShuffle: false,
        repeatMode: 'none',
        autoEqEnabled: false,
      })

      const enriched = attachRoomContextToPayload(base, {
        id: room.meta.id,
        name: room.meta.name,
        role: 'listener',
        members: room.members,
        playback_mode: room.meta.playback_mode,
        repeat_mode: room.meta.repeat_mode,
        sync_volume: room.meta.sync_volume,
        is_pinned: room.meta.is_pinned,
        request_policy: room.meta.request_policy,
        current_track: room.playback.track,
        pending_requests_count: 3,
      })

      const parsed = JSON.parse(enriched)
      expect(parsed.room).toEqual({
        id: 'room-cafe-1',
        name: 'Café Acoustic Corner',
        role: 'listener',
        members_count: 2,
        playback_mode: 'sync',
        repeat_mode: 'all',
        sync_volume: false,
        is_pinned: true,
        request_policy: 'approval',
        current_track: room.playback.track,
        pending_requests_count: 3,
      })
    })
  })

  describe('auto_play_queue room configuration', () => {
    it('forwards autoPlayQueue on createRoom and setAutoPlayQueue', async () => {
      const service = new RoomSyncService()
      const room = makeRoomData({ id: 'room-apq-1', auto_play_queue: true })
      mockCall.mockResolvedValueOnce({
        room,
        member_token: 'tok-apq',
        creator_token: 'ctok-apq',
      })

      await service.createRoom({
        name: 'Auto Queue Room',
        autoPlayQueue: true,
      })
      expect(mockCall).toHaveBeenCalledWith(
        'room_create',
        expect.objectContaining({
          name: 'Auto Queue Room',
          autoPlayQueue: true,
          auto_play_queue: true,
        }),
      )

      service.currentRoom = room
      mockCall.mockResolvedValueOnce({ ...room.meta, auto_play_queue: false })
      await service.setAutoPlayQueue(false)
      expect(mockCall).toHaveBeenCalledWith(
        'room_update',
        expect.objectContaining({
          roomId: 'room-apq-1',
          room_id: 'room-apq-1',
          autoPlayQueue: false,
          auto_play_queue: false,
        }),
      )
      expect(service.currentRoom?.meta.auto_play_queue).toBe(false)
    })
  })
})
