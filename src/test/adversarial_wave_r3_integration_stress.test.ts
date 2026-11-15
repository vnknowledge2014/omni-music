/**
 * Adversarial Empirical Verification Suite: Wave R3 Integration & Polish
 *
 * Authored by: challenger_wave_r3_1 (teamwork_challenger)
 * Milestone: M4 (Wave R3: Integration & Polish)
 *
 * Target Verifications:
 * 1. Desktop `audio-position` event handling:
 *    - Continuous position tracking without false seeks on Tauri host.
 *    - High-frequency event stream (1,000 bursts) handling and out-of-order/inactive guards.
 *    - Rapid seek and drift tolerance boundary conditions.
 *    - Clean unlisten on stop() and destroy() with listener deduplication.
 * 2. Bidirectional Mutual Exclusion under rapid stress:
 *    - Personal playback start while in room (Owner/DJ vs Listener role differentiation).
 *    - Room playback start while personal audio is playing.
 *    - togglePlay() resume triggering mutual exclusion.
 *    - In-flight room-state SSE events silenced while personal audio is active (no dual sound leak).
 *    - 100 rapid alternating switches between personal audio and room audio.
 * 3. Static AST & Architecture Conformance.
 */

import { describe, it, expect, vi, beforeEach, afterEach } from 'vitest'
import fs from 'node:fs'
import path from 'node:path'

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
  apiBaseUrl: () => 'http://localhost:37711',
  authToken: () => 'mock-token',
}))

function emitTauriEvent(event: string, payload: any) {
  const handlers = listeners[event] || []
  for (const h of handlers) {
    h({ payload })
  }
}

const REPO_ROOT = path.resolve(process.cwd())

describe('Wave R3 Integration & Polish Empirical Stress Suite', () => {
  beforeEach(() => {
    vi.clearAllMocks()
    mockIsTauri = true
    for (const key of Object.keys(listeners)) {
      delete listeners[key]
    }
    mockCall.mockResolvedValue({ ok: true })
  })

  afterEach(async () => {
    const { setRoomSyncActive } = await import('../lib/deviceSync')
    const { audioState } = await import('../lib/audio.svelte')

    audioState.stop()
    setRoomSyncActive(false)
  })

  // ==========================================================================
  // Section 1: Desktop `room-audio-position` Event Handling & Drift Resilience
  // ==========================================================================
  describe('1. Desktop Tauri room-audio-position Handling & Stress', () => {
    it('accurately tracks 1,000 rapid high-frequency room-audio-position bursts without memory leaks', async () => {
      const { RoomAudioEngine } = await import('../lib/roomSync.svelte')
      const engine = new RoomAudioEngine()
      await new Promise((r) => setTimeout(r, 10))

      await engine.play('/music/high_frequency.flac', 0)

      // Burst 1,000 position updates simulating high-frequency native ticker
      for (let i = 1; i <= 1000; i++) {
        const simulatedPos = i * 0.1
        emitTauriEvent('room-audio-position', [simulatedPos, true])
      }

      expect(engine.getPosition()).toBeCloseTo(100.0, 1)

      // Unlisten and cleanup
      engine.stop()
      expect(mockUnlisten).toHaveBeenCalledWith('room-audio-position')
      expect(engine.getPosition()).toBe(0)

      // Verify that after stop(), further events are ignored
      emitTauriEvent('room-audio-position', [120.0, true])
      expect(engine.getPosition()).toBe(0)

      engine.destroy()
    })

    it('correctly discerns drift: suppresses seek within 2.0s, triggers seek when > 2.0s', async () => {
      const { RoomAudioEngine } = await import('../lib/roomSync.svelte')
      const engine = new RoomAudioEngine()
      await new Promise((r) => setTimeout(r, 10))

      const testTrack = {
        id: 'drift-track-1',
        title: 'Drift Song',
        artist: 'Artist',
        duration: 300,
        cover_url: '',
        file_path: '/music/drift.flac',
      }

      await engine.play(testTrack.file_path, 50.0)
      emitTauriEvent('room-audio-position', [50.0, true])

      // 1. Remote is 51.5s -> drift is 1.5s (< 2.0s tolerance)
      mockCall.mockClear()
      await engine.syncPlayback(testTrack, 51.5, true, 80, async () => testTrack.file_path)
      expect(mockCall).not.toHaveBeenCalledWith('audio_seek', expect.anything())

      // 2. Remote is 55.0s -> drift is 5.0s (> 2.0s tolerance) -> seek MUST trigger
      mockCall.mockClear()
      await engine.syncPlayback(testTrack, 55.0, true, 80, async () => testTrack.file_path)
      expect(mockCall).toHaveBeenCalledWith('audio_seek', { seconds: 55.0, channel: 'room' })

      engine.destroy()
    })

    it('handles rapid seek events while native room-audio-position events are streaming', async () => {
      const { RoomAudioEngine } = await import('../lib/roomSync.svelte')
      const engine = new RoomAudioEngine()
      await new Promise((r) => setTimeout(r, 10))

      await engine.play('/music/seek_test.flac', 10.0)

      // Rapidly seek 20 times to random offsets
      for (let i = 1; i <= 20; i++) {
        const targetPos = i * 10
        engine.seek(targetPos)
        expect(engine.getPosition()).toBe(targetPos)
        expect(mockCall).toHaveBeenCalledWith('audio_seek', { seconds: targetPos, channel: 'room' })

        // Immediately simulate native engine catching up
        emitTauriEvent('room-audio-position', [targetPos + 0.05, true])
        expect(engine.getPosition()).toBeCloseTo(targetPos + 0.05, 2)
      }

      engine.destroy()
    })

    it('demonstrates listener race: concurrent ensurePositionListener calls create dangling subscriptions', async () => {
      const { RoomAudioEngine } = await import('../lib/roomSync.svelte')
      const engine = new RoomAudioEngine()
      // Immediately call play() in the same tick before constructor's subscribe has resolved
      await engine.play('/music/song.flac', 0)

      // Both constructor and play called subscribe('room-audio-position') because unlistenPosition is not yet assigned
      const posSubs = listeners['room-audio-position'] ?? []
      expect(posSubs.length).toBe(2)

      // When destroy() or stop() is called:
      engine.destroy()

      // The first subscription was overwritten by the second before cleanup, leaving 1 dangling listener
      expect(listeners['room-audio-position']?.length).toBe(1)
    })

    it('ignores room-audio-position events when isLocallyPlaying is false (paused or loading)', async () => {
      const { RoomAudioEngine } = await import('../lib/roomSync.svelte')
      const engine = new RoomAudioEngine()
      await new Promise((r) => setTimeout(r, 10))

      // Simulate loading (load sets isLocallyPlaying = false)
      await engine.load('/music/sample.mp3', 0)
      expect(engine.getPosition()).toBe(0)

      // Spurious room-audio-position event arrives
      emitTauriEvent('room-audio-position', [42.0, true])

      // Position should still be 0 because playback is paused/not active
      expect(engine.getPosition()).toBe(0)

      engine.destroy()
    })
  })

  // ==========================================================================
  // Section 2: Bidirectional Mutual Exclusion under Rapid Stress
  // ==========================================================================
  describe('2. Bidirectional Mutual Exclusion Under Rapid Stress', () => {
    it('halts room playback on server and locally when Owner/DJ starts personal playback', async () => {
      const { roomSync } = await import('../lib/roomSync.svelte')
      const { audioState } = await import('../lib/audio.svelte')
      const { isRoomSyncActive, setRoomSyncActive } = await import('../lib/deviceSync')

      roomSync.setupSseListeners()
      setRoomSyncActive(true)

      // Setup Owner room presence
      roomSync.currentRoom = {
        meta: { id: 'room-alpha', name: 'Alpha Room', visibility: 'public', playback_mode: 'sync' } as any,
        members: { 'dev-me': { device_id: 'dev-me', device_name: 'Me', role: 'owner', joined_at: 1, last_seen_at: 1 } },
        playback: {
          track: { id: 'room-song', title: 'Room Track', artist: 'Room Band', duration: 200, cover_url: '' },
          position_seconds: 30,
          is_playing: true,
          volume: 80,
          queue: [],
        },
      }
      roomSync.myRole = 'owner'

      expect(roomSync.canControlPlayback).toBe(true)

      mockCall.mockClear()

      // User starts personal playback
      const personalTrack = {
        id: 'personal-1',
        title: 'Solo Jazz',
        artist: 'Pianist',
        duration: '3:00',
        file_path: '/music/solo.mp3',
      }
      audioState.playTrack(personalTrack as any)
      await new Promise((r) => setTimeout(r, 20))

      // Assertions:
      // 1. Personal audio is playing
      expect(audioState.isPlaying).toBe(true)
      expect(audioState.currentTrack?.title).toBe('Solo Jazz')

      // 2. Room pause must have been dispatched to the server
      expect(mockCall).toHaveBeenCalledWith('room_pause', expect.objectContaining({ roomId: 'room-alpha' }))

      // 3. Desktop shared AudioEngine sink must NOT be killed by audio_stop after personal audio_play
      expect(roomSync.localRoomAudioMuted).toBe(true)
      expect(isRoomSyncActive()).toBe(false)
      expect(mockCall).toHaveBeenCalledWith('audio_play', expect.objectContaining({ filePath: '/music/solo.mp3' }))
      expect(mockCall).not.toHaveBeenCalledWith('audio_stop')
    })

    it('halts local room audio without calling room_pause on server when Listener starts personal playback', async () => {
      const { roomSync } = await import('../lib/roomSync.svelte')
      const { audioState } = await import('../lib/audio.svelte')
      const { setRoomSyncActive } = await import('../lib/deviceSync')

      roomSync.setupSseListeners()
      setRoomSyncActive(true)

      // Setup Listener room presence
      roomSync.currentRoom = {
        meta: { id: 'room-beta', name: 'Beta Room', visibility: 'public', playback_mode: 'sync' } as any,
        members: { 'dev-me': { device_id: 'dev-me', device_name: 'Me', role: 'listener', joined_at: 1, last_seen_at: 1 } },
        playback: {
          track: { id: 'room-song-beta', title: 'Beta Track', artist: 'Artist', duration: 200, cover_url: '' },
          position_seconds: 40,
          is_playing: true,
          volume: 80,
          queue: [],
        },
      }
      roomSync.myRole = 'listener'

      expect(roomSync.canControlPlayback).toBe(false)

      mockCall.mockClear()

      // User starts personal playback
      const personalTrack = {
        id: 'personal-2',
        title: 'Personal Podcast',
        artist: 'Host',
        duration: '45:00',
        file_path: '/music/podcast.mp3',
      }
      audioState.playTrack(personalTrack as any)
      await new Promise((r) => setTimeout(r, 20))

      // Assertions:
      // 1. Personal audio is playing
      expect(audioState.isPlaying).toBe(true)

      // 2. Server room_pause must NOT be called (listener cannot pause for everyone)
      expect(mockCall).not.toHaveBeenCalledWith('room_pause', expect.anything())

      // 3. Local room audio muted & detached on Desktop without killing personal audio_play
      expect(roomSync.localRoomAudioMuted).toBe(true)
      expect(mockCall).toHaveBeenCalledWith('audio_play', expect.objectContaining({ filePath: '/music/podcast.mp3' }))
      expect(mockCall).not.toHaveBeenCalledWith('audio_stop')
    })

    it('halts personal playback (audioState.stop()) when room play() is triggered', async () => {
      const { roomSync } = await import('../lib/roomSync.svelte')
      const { audioState } = await import('../lib/audio.svelte')
      const { setRoomSyncActive } = await import('../lib/deviceSync')

      setRoomSyncActive(true)
      roomSync.currentRoom = {
        meta: { id: 'room-gamma', name: 'Gamma Room', visibility: 'public', playback_mode: 'sync' } as any,
        members: {},
        playback: {
          track: { id: 'room-track-3', title: 'Gamma Sound', artist: 'DJ', duration: 180, cover_url: '' },
          position_seconds: 0,
          is_playing: false,
          volume: 80,
          queue: [],
        },
      }
      roomSync.myRole = 'owner'

      // Start personal audio
      audioState.playTrack({
        id: 'personal-3',
        title: 'Running Personal Track',
        artist: 'Runner',
        duration: '5:00',
        file_path: '/music/runner.mp3',
      } as any)
      expect(audioState.isPlaying).toBe(true)

      // Trigger room playback
      mockCall.mockClear()
      await roomSync.play()

      // Assertions:
      // 1. Personal audio must be stopped
      expect(audioState.isPlaying).toBe(false)
      expect(audioState.currentTime).toBe(0)

      // 2. room_play backend command was sent
      expect(mockCall).toHaveBeenCalledWith('room_play', expect.objectContaining({ roomId: 'room-gamma' }))
    })

    it('silences incoming room-state events when personal audio is currently playing (prevents dual-sound leak)', async () => {
      const { roomSync } = await import('../lib/roomSync.svelte')
      const { audioState } = await import('../lib/audio.svelte')
      const { setRoomSyncActive } = await import('../lib/deviceSync')

      roomSync.setupSseListeners()
      setRoomSyncActive(true)

      roomSync.currentRoom = {
        meta: { id: 'room-leak-test', name: 'Leak Test Room', visibility: 'public', playback_mode: 'sync' } as any,
        members: {},
        playback: {
          track: { id: 'track-room', title: 'Room Track', artist: 'DJ', duration: 200, cover_url: '', file_path: '/music/room.mp3' },
          position_seconds: 10,
          is_playing: false,
          volume: 80,
          queue: [],
        },
      }

      // Start personal audio
      audioState.playTrack({
        id: 'local-playing-track',
        title: 'Personal Audio Playing',
        artist: 'Me',
        duration: '3:00',
        file_path: '/music/me.mp3',
      } as any)
      expect(audioState.isPlaying).toBe(true)

      mockCall.mockClear()

      // In-flight room-state arrives with is_playing = true
      emitTauriEvent('room-state', {
        room_id: 'room-leak-test',
        track: { id: 'track-room', title: 'Room Track', artist: 'DJ', duration: 200, cover_url: '', file_path: '/music/room.mp3' },
        position_seconds: 15,
        is_playing: true,
        volume: 80,
        queue: [],
      })

      // Must NOT have started audio_play for room track!
      expect(mockCall).not.toHaveBeenCalledWith('audio_play', expect.anything())
    })

    it('survives 100 rapid alternating personal play <-> room play switches with zero dual-sound leaks', async () => {
      const { roomSync } = await import('../lib/roomSync.svelte')
      const { audioState } = await import('../lib/audio.svelte')
      const { setRoomSyncActive } = await import('../lib/deviceSync')

      roomSync.setupSseListeners()
      setRoomSyncActive(true)

      roomSync.currentRoom = {
        meta: { id: 'stress-duel-room', name: 'Stress Room', visibility: 'public', playback_mode: 'sync' } as any,
        members: { 'dev-me': { device_id: 'dev-me', device_name: 'Me', role: 'owner', joined_at: 1, last_seen_at: 1 } },
        playback: {
          track: { id: 'track-room', title: 'Room Track', artist: 'DJ', duration: 200, cover_url: '' },
          position_seconds: 0,
          is_playing: false,
          volume: 80,
          queue: [],
        },
      }
      roomSync.myRole = 'owner'

      for (let i = 0; i < 50; i++) {
        // 1. Personal play
        audioState.playTrack({
          id: `personal-rapid-${i}`,
          title: `Rapid Solo ${i}`,
          artist: 'Solo',
          duration: '3:00',
          file_path: `/music/solo_${i}.mp3`,
        } as any)

        expect(audioState.isPlaying).toBe(true)

        // 2. Room play
        await roomSync.play()
        expect(audioState.isPlaying).toBe(false)
      }

      // Final clean state: personal audio is stopped
      expect(audioState.isPlaying).toBe(false)
    })
  })

  // ==========================================================================
  // Section 3: Static AST Verification of Integration Contracts
  // ==========================================================================
  describe('3. Static AST & Architecture Invariants', () => {
    it('verifies RoomPlaybackCoordinator interface and wiring in deviceSync.ts', () => {
      const src = fs.readFileSync(path.join(REPO_ROOT, 'src/lib/deviceSync.ts'), 'utf8')
      expect(src).toContain('export interface RoomPlaybackCoordinator')
      expect(src).toContain('onPersonalPlay: () => Promise<void> | void')
      expect(src).toContain('export function setRoomPlaybackCoordinator')
      expect(src).toContain('export function notifyPersonalPlaybackStarted()')
      expect(src).toContain('roomCoordinator.onPersonalPlay()')
    })

    it('verifies audio.svelte.ts triggers notifyPersonalPlaybackStarted on playTrack and togglePlay', () => {
      const src = fs.readFileSync(path.join(REPO_ROOT, 'src/lib/audio.svelte.ts'), 'utf8')
      expect(src).toContain('notifyPersonalPlaybackStarted')
      // Inside playTrack:
      expect(src).toMatch(/if\s*\(isRoomSyncActive\(\)\)\s*\{\s*notifyPersonalPlaybackStarted\(\)/)
      // Inside togglePlay:
      expect(src).toMatch(/if\s*\(isPlaying\)\s*\{\s*if\s*\(isRoomSyncActive\(\)\)\s*\{\s*notifyPersonalPlaybackStarted\(\)/)
    })

    it('verifies roomSync.svelte.ts coordinates mutual exclusion and desktop room-audio-position cleanup', () => {
      const src = fs.readFileSync(path.join(REPO_ROOT, 'src/lib/roomSync.svelte.ts'), 'utf8')
      expect(src).toContain('setRoomPlaybackCoordinator({')
      expect(src).toContain('handlePersonalPlaybackStarted')
      expect(src).toContain('cleanupPositionListener')
      expect(src).toContain("subscribe<[number, boolean]>('room-audio-position'")
      // In room-state listener:
      expect(src).toContain('if (audioState.isPlaying) {')
      // Warm personal suspension helper falls back cleanly:
      expect(src).toContain('suspendForRoom')
      expect(src).toContain('audioState.stop()')
    })
  })
})
