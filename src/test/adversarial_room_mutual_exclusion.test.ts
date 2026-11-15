/**
 * Adversarial Empirical Verification Suite: Room Playback & Device Sync Mutual Exclusion
 *
 * Authored by: challenger_wave_r2_2 (teamwork_challenger)
 * Milestone: M3 (Wave R2: Svelte 5 Room Frontend)
 *
 * Core Mutual Exclusion Invariants Tested:
 * 1. Room Entry Contract:
 *    - audioState.stop() is executed to halt personal playback.
 *    - setRoomSyncActive(true) is activated.
 *    - publishSnapshot() in deviceSync.ts is silenced.
 *    - Incoming playback-state events do NOT interrupt room playback or alter player state.
 *    - Rollback safety: join failure restores setRoomSyncActive(false).
 * 2. Room Exit Contract:
 *    - setRoomSyncActive(false) is restored on leaveRoom(), deleteRoom(), or SSE evictions.
 *    - RoomAudioEngine stops room audio.
 *    - Snapshot publishing is re-enabled.
 *    - Client can cleanly resume personal playback.
 * 3. Rapid Toggling & Stress Harness:
 *    - 50 rapid alternating join/leave cycles without race conditions or memory/state corruption.
 *    - High-frequency flood of interleaved room-state and playback-state SSE events.
 *    - Static source code invariant verification for AST compliance.
 */

import { describe, it, expect, vi, beforeEach, afterEach } from 'vitest'
import fs from 'node:fs'
import path from 'node:path'

// Mock backend call & subscribe
const mockCall = vi.fn()
const eventListeners: Record<string, ((e: { payload: any }) => void)[]> = {}

vi.mock('../lib/backend', async () => {
  return {
    call: (...args: any[]) => mockCall(...args),
    subscribe: (event: string, handler: (e: { payload: any }) => void) => {
      if (!eventListeners[event]) eventListeners[event] = []
      eventListeners[event].push(handler)
      return Promise.resolve(() => {
        const idx = eventListeners[event]?.indexOf(handler) ?? -1
        if (idx >= 0) eventListeners[event].splice(idx, 1)
      })
    },
    isTauri: () => false,
    fileUrl: (p: string) => `http://127.0.0.1:37711/api/file?path=${encodeURIComponent(p)}`,
    apiBaseUrl: () => 'http://127.0.0.1:37711',
    authToken: () => 'mock-token',
  }
})

function emitEvent(event: string, payload: any) {
  const handlers = eventListeners[event] || []
  for (const h of handlers) {
    h({ payload })
  }
}

const REPO_ROOT = path.resolve(process.cwd())

describe('Adversarial Room Playback & Device Sync Mutual Exclusion Suite', () => {
  beforeEach(() => {
    mockCall.mockReset()
    mockCall.mockImplementation((cmd: string) => {
      if (cmd === 'room_join') {
        return Promise.resolve({
          role: 'listener',
          room: {
            meta: {
              id: 'room-alpha',
              name: 'Alpha Lounge',
              visibility: 'public',
              playback_mode: 'sync',
              owner_device_id: 'dev-owner',
            },
            members: {
              'dev-owner': { device_id: 'dev-owner', device_name: 'Owner', role: 'owner' },
            },
            playback: {
              track: { id: 'track-room-1', title: 'Room Track', artist: 'Room Artist', duration: 200, cover_url: '' },
              position_seconds: 15.0,
              is_playing: true,
              volume: 80,
              queue: [],
            },
          },
        })
      }
      return Promise.resolve({ ok: true })
    })
    localStorage.clear()
    for (const key of Object.keys(eventListeners)) {
      delete eventListeners[key]
    }
  })

  afterEach(async () => {
    const { roomSync } = await import('../lib/roomSync.svelte')
    const { setRoomSyncActive } = await import('../lib/deviceSync')
    roomSync.destroy()
    setRoomSyncActive(false)
    localStorage.clear()
  })

  // ==========================================================================
  // Section 1: Joining Room — Personal Audio Halt, Flag Activation & Silencing
  // ==========================================================================
  describe('1. Room Join Contract & Mutual Exclusion', () => {
    it('halts personal audio playback via audioState.stop() and activates setRoomSyncActive(true)', async () => {
      const { audioState } = await import('../lib/audio.svelte')
      const { roomSync } = await import('../lib/roomSync.svelte')
      const { isRoomSyncActive } = await import('../lib/deviceSync')

      // Ensure room listeners are set up
      roomSync.setupSseListeners()

      // 1. Simulate active personal playback
      const testTrack = {
        id: 'track-local-1',
        title: 'Personal Song',
        artist: 'Local Artist',
        duration: '3:30',
        file_path: '/music/local.mp3',
      }
      audioState.playTrack(testTrack as any)
      expect(audioState.isPlaying).toBe(true)
      expect(audioState.currentTrack?.title).toBe('Personal Song')

      // 2. Prepare room_join mock response
      mockCall.mockImplementation((cmd: string, args: any) => {
        if (cmd === 'room_join') {
          return Promise.resolve({
            role: 'listener',
            room: {
              meta: {
                id: 'room-alpha',
                name: 'Alpha Lounge',
                visibility: 'public',
                playback_mode: 'sync',
                owner_device_id: 'dev-owner',
              },
              members: {
                'dev-owner': { device_id: 'dev-owner', device_name: 'Owner', role: 'owner' },
              },
              playback: {
                track: { id: 'track-room-1', title: 'Room Track', artist: 'Room Artist', duration: 200, cover_url: '' },
                position_seconds: 15.0,
                is_playing: true,
                volume: 80,
                queue: [],
              },
            },
          })
        }
        if (cmd === 'publish_playback_state') return Promise.resolve()
        if (cmd === 'get_tracks') return Promise.resolve([])
        return Promise.resolve({ ok: true })
      })

      // 3. Join room
      await roomSync.joinRoom('room-alpha')

      // 4. Assertions:
      // a) audioState personal audio must be stopped (isPlaying = false, currentTime = 0)
      expect(audioState.isPlaying).toBe(false)
      expect(audioState.currentTime).toBe(0)

      // b) setRoomSyncActive(true) must be active
      expect(isRoomSyncActive()).toBe(true)

      // c) roomSync must reflect room presence
      expect(roomSync.isInRoom).toBe(true)
      expect(roomSync.currentRoom?.meta.id).toBe('room-alpha')
      expect(roomSync.currentTrack?.title).toBe('Room Track')
    })

    it('silences publishSnapshot() in deviceSync.ts while room sync is active', async () => {
      const { setRoomSyncActive, isRoomSyncActive, publishSnapshot } = await import('../lib/deviceSync')

      // Reset mockCall
      mockCall.mockClear()

      // Before activating room sync: snapshot publishing reaches backend call
      setRoomSyncActive(false)
      expect(isRoomSyncActive()).toBe(false)

      await publishSnapshot({
        device_id: 'my-device',
        device_name: 'Browser',
        track: { id: 'track-1' },
        position_seconds: 10,
        duration_seconds: 200,
        is_playing: true,
        volume: 80,
        shuffle: false,
        repeat_mode: 'none',
      })

      expect(mockCall).toHaveBeenCalledWith('publish_playback_state', expect.anything())
      mockCall.mockClear()

      // Now activate room sync
      setRoomSyncActive(true)
      expect(isRoomSyncActive()).toBe(true)

      // Call publishSnapshot again — MUST BE SILENCED
      await publishSnapshot({
        device_id: 'my-device',
        device_name: 'Browser',
        track: { id: 'track-1' },
        position_seconds: 11,
        duration_seconds: 200,
        is_playing: true,
        volume: 80,
        shuffle: false,
        repeat_mode: 'none',
      })

      // Must NOT have called publish_playback_state
      expect(mockCall).not.toHaveBeenCalledWith('publish_playback_state', expect.anything())
    })

    it('silences audioState.publishState() while room sync is active', async () => {
      const { audioState } = await import('../lib/audio.svelte')
      const { setRoomSyncActive } = await import('../lib/deviceSync')

      mockCall.mockClear()

      // Activate room sync
      setRoomSyncActive(true)

      // Trigger personal state publish
      audioState.stop() // stop() normally calls publishState(true)

      // Backend call publish_playback_state must NOT have been called while room sync is active
      const publishCalls = mockCall.mock.calls.filter((c) => c[0] === 'publish_playback_state')
      expect(publishCalls).toHaveLength(0)
    })

    it('incoming playback-state events do NOT interrupt room playback or adopt remote mirror', async () => {
      const { audioState } = await import('../lib/audio.svelte')
      const { roomSync } = await import('../lib/roomSync.svelte')
      const { setRoomSyncActive, deviceId } = await import('../lib/deviceSync')

      roomSync.setupSseListeners()
      setRoomSyncActive(true)

      // Setup room state
      roomSync.currentRoom = {
        meta: {
          id: 'room-isolation-test',
          name: 'Isolation Room',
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
        playback: {
          track: { id: 'room-song', title: 'Room Invariant Song', artist: 'Band', duration: 240, cover_url: '' },
          position_seconds: 50.0,
          is_playing: true,
          volume: 80,
          queue: [],
        },
      }

      expect(roomSync.isPlaying).toBe(true)
      expect(roomSync.currentTrack?.title).toBe('Room Invariant Song')

      // Emit incoming playback-state from a different device on the LAN
      emitEvent('playback-state', {
        device_id: 'other-device-on-lan',
        device_name: 'Other Device',
        track: { id: 'other-song', title: 'Other Intruder Song', artist: 'Intruder' },
        position_seconds: 120,
        duration_seconds: 300,
        is_playing: true,
        volume: 90,
        shuffle: false,
        repeat_mode: 'none',
        updated_at: Date.now() / 1000,
      })

      // Assertions:
      // 1. Personal audio state must not mirror or switch to intruder track
      expect(audioState.isMirroring).toBe(false)
      expect(audioState.activeDeviceName).toBeNull()

      // 2. Room playback must remain uninterrupted
      expect(roomSync.isInRoom).toBe(true)
      expect(roomSync.isPlaying).toBe(true)
      expect(roomSync.currentTrack?.title).toBe('Room Invariant Song')
      expect(roomSync.currentRoom?.playback.position_seconds).toBe(50.0)
    })

    it('safely rolls back setRoomSyncActive(false) if room_join fails with error', async () => {
      const { roomSync } = await import('../lib/roomSync.svelte')
      const { isRoomSyncActive, setRoomSyncActive } = await import('../lib/deviceSync')

      setRoomSyncActive(false)
      mockCall.mockImplementation((cmd: string) => {
        if (cmd === 'room_join') {
          return Promise.reject(new Error('Incorrect room password (403)'))
        }
        return Promise.resolve({ ok: true })
      })

      await expect(roomSync.joinRoom('locked-room', 'bad-pass')).rejects.toThrow('Incorrect room password')

      // Mutual exclusion flag must NOT remain stuck at true on failure
      expect(isRoomSyncActive()).toBe(false)
      expect(roomSync.isInRoom).toBe(false)
      expect(roomSync.lastError).toContain('Incorrect room password')
    })
  })

  // ==========================================================================
  // Section 2: Leaving Room — Clean State Restoration & Personal Audio Resume
  // ==========================================================================
  describe('2. Room Leave & Teardown Contract', () => {
    it('restores setRoomSyncActive(false), stops room engine, and clears room state on leaveRoom()', async () => {
      const { roomSync } = await import('../lib/roomSync.svelte')
      const { isRoomSyncActive, setRoomSyncActive } = await import('../lib/deviceSync')

      // Put client in room
      setRoomSyncActive(true)
      roomSync.currentRoom = {
        meta: {
          id: 'room-to-leave',
          name: 'Leaving Room',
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
          track: { id: 'room-track-xyz', title: 'Playing Track', artist: 'Artist', duration: 180, cover_url: '' },
          position_seconds: 30,
          is_playing: true,
          volume: 80,
          queue: [],
        },
      }
      roomSync.myRole = 'listener'
      expect(roomSync.isInRoom).toBe(true)
      expect(isRoomSyncActive()).toBe(true)

      mockCall.mockResolvedValueOnce({ ok: true })

      // Leave room
      await roomSync.leaveRoom()

      // Assertions:
      expect(isRoomSyncActive()).toBe(false)
      expect(roomSync.isInRoom).toBe(false)
      expect(roomSync.currentRoom).toBeNull()
      expect(roomSync.isPlaying).toBe(false)
      expect(roomSync.currentTrack).toBeNull()
      expect(roomSync.myRole).toBe('listener')
    })

    it('re-enables snapshot publishing after leaving room', async () => {
      const { roomSync } = await import('../lib/roomSync.svelte')
      const { isRoomSyncActive, publishSnapshot } = await import('../lib/deviceSync')

      // Join mock
      mockCall.mockResolvedValueOnce({
        role: 'listener',
        room: {
          meta: { id: 'room-temp', name: 'Temp', playback_mode: 'sync' },
          members: {},
          playback: { track: null, position_seconds: 0, is_playing: false, volume: 80, queue: [] },
        },
      })
      await roomSync.joinRoom('room-temp')
      expect(isRoomSyncActive()).toBe(true)

      // Leave room
      mockCall.mockResolvedValueOnce({ ok: true })
      await roomSync.leaveRoom()
      expect(isRoomSyncActive()).toBe(false)

      mockCall.mockClear()

      // Publish snapshot now
      await publishSnapshot({
        device_id: 'my-device',
        device_name: 'Browser',
        track: { id: 'track-resumed' },
        position_seconds: 5,
        duration_seconds: 200,
        is_playing: true,
        volume: 80,
        shuffle: false,
        repeat_mode: 'none',
      })

      // Backend call MUST happen
      expect(mockCall).toHaveBeenCalledWith('publish_playback_state', expect.anything())
    })

    it('allows client to resume personal playback cleanly after leaving room', async () => {
      const { roomSync } = await import('../lib/roomSync.svelte')
      const { audioState } = await import('../lib/audio.svelte')
      const { isRoomSyncActive } = await import('../lib/deviceSync')

      // Leave any room
      mockCall.mockResolvedValue({ ok: true })
      await roomSync.leaveRoom()
      expect(isRoomSyncActive()).toBe(false)

      // Start personal playback
      const personalTrack = {
        id: 'track-resume-local',
        title: 'Fresh Personal Track',
        artist: 'Solo Artist',
        duration: '4:00',
        file_path: '/music/solo.mp3',
      }
      audioState.playTrack(personalTrack as any)

      expect(audioState.isPlaying).toBe(true)
      expect(audioState.currentTrack?.title).toBe('Fresh Personal Track')
      expect(roomSync.isInRoom).toBe(false)
    })

    it('cleans up mutual exclusion on room-deleted SSE event', async () => {
      const { roomSync } = await import('../lib/roomSync.svelte')
      const { isRoomSyncActive, setRoomSyncActive } = await import('../lib/deviceSync')

      roomSync.setupSseListeners()
      setRoomSyncActive(true)
      roomSync.currentRoom = {
        meta: { id: 'room-evicted', name: 'Evicted Room', visibility: 'public', playback_mode: 'sync' } as any,
        members: {},
        playback: { track: null, position_seconds: 0, is_playing: false, volume: 80, queue: [] },
      }

      expect(isRoomSyncActive()).toBe(true)

      // Emit room-deleted SSE
      emitEvent('room-deleted', { room_id: 'room-evicted' })

      expect(roomSync.isInRoom).toBe(false)
      expect(isRoomSyncActive()).toBe(false)
    })

    it('cleans up mutual exclusion when client is kicked via room-member-left SSE', async () => {
      const { roomSync } = await import('../lib/roomSync.svelte')
      const { isRoomSyncActive, setRoomSyncActive, deviceId } = await import('../lib/deviceSync')

      roomSync.setupSseListeners()
      setRoomSyncActive(true)
      const myId = deviceId()
      roomSync.currentRoom = {
        meta: { id: 'room-kicked', name: 'Kick Room', visibility: 'public', playback_mode: 'sync' } as any,
        members: {
          [myId]: { device_id: myId, device_name: 'Me', role: 'listener', joined_at: 1, last_seen_at: 1 },
        },
        playback: { track: null, position_seconds: 0, is_playing: false, volume: 80, queue: [] },
      }

      // Emit room-member-left for self
      emitEvent('room-member-left', { room_id: 'room-kicked', device_id: myId })

      expect(roomSync.isInRoom).toBe(false)
      expect(isRoomSyncActive()).toBe(false)
    })
  })

  // ==========================================================================
  // Section 3: Rapid Toggling, Interleaved Events & AST Code Integrity
  // ==========================================================================
  describe('3. Adversarial Stress & Rapid Toggling Harness', () => {
    it('survives 50 rapid alternating join and leave cycles without corruption or stuck flags', async () => {
      const { roomSync } = await import('../lib/roomSync.svelte')
      const { isRoomSyncActive } = await import('../lib/deviceSync')
      const { audioState } = await import('../lib/audio.svelte')

      mockCall.mockImplementation((cmd: string) => {
        if (cmd === 'room_join') {
          return Promise.resolve({
            role: 'listener',
            room: {
              meta: { id: 'stress-room', name: 'Stress Room', playback_mode: 'sync' },
              members: {},
              playback: { track: null, position_seconds: 0, is_playing: false, volume: 80, queue: [] },
            },
          })
        }
        return Promise.resolve({ ok: true })
      })

      // Run 50 rapid back-to-back cycles
      for (let i = 0; i < 50; i++) {
        // 1. Join
        await roomSync.joinRoom('stress-room')
        expect(isRoomSyncActive()).toBe(true)
        expect(roomSync.isInRoom).toBe(true)

        // 2. Leave
        await roomSync.leaveRoom()
        expect(isRoomSyncActive()).toBe(false)
        expect(roomSync.isInRoom).toBe(false)
      }

      // Final state verification
      expect(isRoomSyncActive()).toBe(false)
      expect(roomSync.isInRoom).toBe(false)
      expect(audioState.isPlaying).toBe(false)
    })

    it('handles high-frequency interleaved room-state and personal playback-state SSE flood', async () => {
      const { roomSync } = await import('../lib/roomSync.svelte')
      const { audioState } = await import('../lib/audio.svelte')
      const { setRoomSyncActive } = await import('../lib/deviceSync')

      roomSync.setupSseListeners()
      setRoomSyncActive(true)

      roomSync.currentRoom = {
        meta: { id: 'flood-room', name: 'Flood Room', visibility: 'public', playback_mode: 'sync' } as any,
        members: {},
        playback: {
          track: { id: 'track-initial', title: 'Initial Room Track', artist: 'Artist', duration: 300, cover_url: '' },
          position_seconds: 0,
          is_playing: true,
          volume: 80,
          queue: [],
        },
      }

      // Flood 100 alternating events
      for (let i = 1; i <= 100; i++) {
        // Room event
        emitEvent('room-state', {
          room_id: 'flood-room',
          track: { id: `room-track-${i}`, title: `Room Track ${i}`, artist: 'DJ', duration: 300, cover_url: '' },
          position_seconds: i * 1.5,
          is_playing: true,
          volume: 80,
          queue: [],
        })

        // Personal device sync event from intruder
        emitEvent('playback-state', {
          device_id: 'rogue-device',
          device_name: 'Rogue Device',
          track: { id: `rogue-${i}`, title: `Rogue Track ${i}` },
          position_seconds: i * 2,
          duration_seconds: 300,
          is_playing: true,
          volume: 100,
          shuffle: false,
          repeat_mode: 'none',
          updated_at: Date.now() / 1000,
        })
      }

      // Verify that after 100 interleaved packets:
      // Room state advanced cleanly to 100
      expect(roomSync.currentTrack?.title).toBe('Room Track 100')
      expect(roomSync.localCurrentTime).toBe(150)
      expect(roomSync.isPlaying).toBe(true)

      // Personal audio state did NOT get hijacked by rogue device
      expect(audioState.isMirroring).toBe(false)
      expect(audioState.activeDeviceName).toBeNull()
    })

    it('statically verifies implementation source code AST contracts for mutual exclusion', () => {
      // 1. Check src/lib/deviceSync.ts
      const deviceSyncSrc = fs.readFileSync(path.join(REPO_ROOT, 'src/lib/deviceSync.ts'), 'utf8')
      expect(deviceSyncSrc).toContain('let roomSyncActive = false')
      expect(deviceSyncSrc).toContain('export function setRoomSyncActive(active: boolean)')
      expect(deviceSyncSrc).toContain('export function isRoomSyncActive(): boolean')
      expect(deviceSyncSrc).toContain('if (roomSyncActive) return')

      // 2. Check src/lib/roomSync.svelte.ts
      const roomSyncSrc = fs.readFileSync(path.join(REPO_ROOT, 'src/lib/roomSync.svelte.ts'), 'utf8')
      expect(roomSyncSrc).toContain("import { deviceId, deviceName, setRoomSyncActive } from './deviceSync'")
      expect(roomSyncSrc).toContain("import { audioState } from './audio.svelte'")
      // In joinRoom:
      expect(roomSyncSrc).toContain('audioState.stop()')
      expect(roomSyncSrc).toContain('setRoomSyncActive(true)')
      // In catch:
      expect(roomSyncSrc).toContain('setRoomSyncActive(false)')
      // In cleanupRoomLocal:
      expect(roomSyncSrc).toContain('setRoomSyncActive(false)')

      // 3. Check src/lib/audio.svelte.ts
      const audioSrc = fs.readFileSync(path.join(REPO_ROOT, 'src/lib/audio.svelte.ts'), 'utf8')
      expect(audioSrc).toContain('isRoomSyncActive')
      // publishState check:
      expect(audioSrc).toContain('if (isMirroring || isRoomSyncActive()) return')
      // applyRemoteSnapshot check:
      expect(audioSrc).toContain('if (isRoomSyncActive()) return')
      // stop() method export:
      expect(audioSrc).toContain('stop() {')
      expect(audioSrc).toContain('audio.stop()')
    })
  })
})
