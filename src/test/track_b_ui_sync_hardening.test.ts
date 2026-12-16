import { describe, it, expect, vi, beforeEach, afterEach } from 'vitest'
import fs from 'node:fs'
import path from 'node:path'

let mockIsTauri = true
const mockCall = vi.fn()
const listeners: Record<string, ((e: { payload: any }) => void)[]> = {}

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
  fileUrl: (p: string) => `http://localhost:37711/api/file?path=${encodeURIComponent(p)}`,
  apiBaseUrl: () => 'http://localhost:37711',
  authToken: () => 'mock-token',
}))

function emitEvent(event: string, payload: any) {
  for (const h of listeners[event] || []) {
    h({ payload })
  }
}

const REPO_ROOT = path.resolve(process.cwd())

describe('Track B: UI Zero-Emoji, Desktop/Room Audio Sync, A2A Isolation & IME Hardening', () => {
  beforeEach(() => {
    vi.clearAllMocks()
    mockIsTauri = true
    mockCall.mockResolvedValue({ ok: true })
  })

  afterEach(async () => {
    const { setRoomSyncActive } = await import('../lib/deviceSync')
    const { audioState } = await import('../lib/audio.svelte')
    const { roomSync } = await import('../lib/roomSync.svelte')
    roomSync.currentRoom = null
    roomSync.localRoomAudioMuted = false
    roomSync.localHeadphoneVolume = 100
    audioState.stop()
    setRoomSyncActive(false)
  })

  describe('1. Desktop Room & Personal Audio Non-Interference', () => {
    it('does NOT stop personal Desktop audio when leaving a room while localRoomAudioMuted is true, and resets headphone volume', async () => {
      const { roomSync } = await import('../lib/roomSync.svelte')
      const { audioState } = await import('../lib/audio.svelte')
      const { isRoomSyncActive, setRoomSyncActive } = await import('../lib/deviceSync')

      roomSync.setupSseListeners()
      setRoomSyncActive(true)
      roomSync.currentRoom = {
        meta: { id: 'room-leave-1', name: 'Cafe Room', visibility: 'public', playback_mode: 'sync' } as any,
        members: {
          'dev-me': { device_id: 'dev-me', device_name: 'Desktop', role: 'listener', joined_at: 1, last_seen_at: 1 },
        },
        playback: {
          track: { id: 'room-t1', title: 'Room Song', artist: 'Room DJ', duration: 200, cover_url: '' },
          position_seconds: 25,
          is_playing: true,
          volume: 75,
          queue: [],
        },
      }
      roomSync.myRole = 'listener'
      roomSync.localHeadphoneVolume = 42

      // Start personal playback while in the room
      audioState.playTrack({
        id: 'solo-1',
        title: 'Personal Lo-Fi',
        artist: 'Beatmaker',
        album: 'Cafe',
        duration: '2:45',
        file_path: '/music/personal_lofi.mp3',
      } as any)
      await new Promise((r) => setTimeout(r, 20))

      expect(audioState.isPlaying).toBe(true)
      expect(roomSync.localRoomAudioMuted).toBe(true)
      expect(isRoomSyncActive()).toBe(false)

      mockCall.mockClear()
      mockCall.mockImplementation(async (cmd: string) => {
        if (cmd === 'get_playback_state') {
          return {
            owner_device_id: null,
            owner_device_name: '',
            updated_at: Date.now(),
            is_playing: true,
            position_seconds: 5,
            duration_seconds: 165,
            volume: 80,
            is_shuffle: false,
            repeat_mode: 'none',
            current_track: null,
            up_next: [],
          }
        }
        return { ok: true }
      })

      await roomSync.leaveRoom()

      expect(mockCall).toHaveBeenCalledWith('room_leave', expect.objectContaining({ roomId: 'room-leave-1' }))
      // Personal Desktop audio sink MUST NOT be killed on room leave!
      expect(mockCall).not.toHaveBeenCalledWith('audio_stop')
      expect(audioState.isPlaying).toBe(true)
      // Headphone volume & mute state reset cleanly
      expect(roomSync.localHeadphoneVolume).toBe(100)
      expect(roomSync.localRoomAudioMuted).toBe(false)
      // Cross-device playback snapshot refreshed
      expect(mockCall).toHaveBeenCalledWith('get_playback_state')
    })

    it('pauses personal audio and restores setRoomSyncActive(true) when unmuting Room audio via toggleLocalMute()', async () => {
      const { roomSync } = await import('../lib/roomSync.svelte')
      const { audioState } = await import('../lib/audio.svelte')
      const { isRoomSyncActive, setRoomSyncActive } = await import('../lib/deviceSync')

      roomSync.setupSseListeners()
      setRoomSyncActive(true)
      roomSync.currentRoom = {
        meta: { id: 'room-unmute-1', name: 'Lounge', visibility: 'public', playback_mode: 'sync' } as any,
        members: {},
        playback: {
          track: {
            id: 'room-t2',
            title: 'Lounge Groove',
            artist: 'Band',
            duration: 180,
            cover_url: '',
            file_path: '/music/lounge.mp3',
          },
          position_seconds: 12,
          is_playing: true,
          volume: 80,
          queue: [],
        },
      }
      roomSync.myRole = 'listener'

      audioState.playTrack({
        id: 'solo-2',
        title: 'Solo Track',
        artist: 'Soloist',
        album: 'Solo',
        duration: '3:00',
        file_path: '/music/solo2.mp3',
      } as any)
      await new Promise((r) => setTimeout(r, 20))

      expect(roomSync.localRoomAudioMuted).toBe(true)
      expect(isRoomSyncActive()).toBe(false)
      expect(audioState.isPlaying).toBe(true)

      mockCall.mockClear()
      roomSync.toggleLocalMute()
      await new Promise((r) => setTimeout(r, 20))

      expect(roomSync.localRoomAudioMuted).toBe(false)
      expect(isRoomSyncActive()).toBe(true)
      expect(audioState.isPlaying).toBe(false)
      expect(mockCall).toHaveBeenCalledWith('audio_play', expect.objectContaining({ filePath: '/music/lounge.mp3' }))
    })

    it('hydrates created room via enterCreatedRoom() without issuing duplicate room_join', async () => {
      const { roomSync } = await import('../lib/roomSync.svelte')
      const { deviceId } = await import('../lib/deviceSync')

      const myId = deviceId()
      mockCall.mockImplementation(async (cmd: string) => {
        if (cmd === 'room_get') {
          return {
            meta: { id: 'created-room-1', name: 'My Room', visibility: 'public', playback_mode: 'sync' },
            members: {
              [myId]: { device_id: myId, device_name: 'Host', role: 'owner', joined_at: 1, last_seen_at: 1 },
            },
            playback: { track: null, position_seconds: 0, is_playing: false, volume: 80, queue: [] },
          }
        }
        if (cmd === 'room_request_list') return []
        return { ok: true }
      })

      await roomSync.enterCreatedRoom({
        meta: { id: 'created-room-1', name: 'My Room', visibility: 'public', playback_mode: 'sync' } as any,
      } as any)

      expect(mockCall).not.toHaveBeenCalledWith('room_join', expect.anything())
      expect(mockCall).toHaveBeenCalledWith('room_get', expect.objectContaining({ roomId: 'created-room-1' }))
      expect(roomSync.currentRoom?.meta.id).toBe('created-room-1')
      expect(roomSync.myRole).toBe('owner')
    })

    it('caches get_tracks once in resolveFilePath instead of dumping full library per track', async () => {
      const { roomSync } = await import('../lib/roomSync.svelte')
      let getTracksCalls = 0
      mockCall.mockImplementation(async (cmd: string) => {
        if (cmd === 'get_tracks') {
          getTracksCalls++
          return Array.from({ length: 50 }, (_, i) => ({
            id: `lib-track-${i}`,
            file_path: `/music/track_${i}.mp3`,
          }))
        }
        return { ok: true }
      })

      roomSync.currentRoom = {
        meta: { id: 'room-cache-1', name: 'Cache Room', visibility: 'public', playback_mode: 'sync' } as any,
        members: {},
        playback: {
          track: { id: 'lib-track-0', title: 'T0', artist: 'A', duration: 120, cover_url: '' },
          position_seconds: 0,
          is_playing: true,
          volume: 80,
          queue: [],
        },
      }
      roomSync.myRole = 'listener'

      // Trigger sync across multiple uncached tracks from that 50-track batch
      for (let i = 0; i < 10; i++) {
        emitEvent('room-state', {
          room_id: 'room-cache-1',
          track: { id: `lib-track-${i}`, title: `T${i}`, artist: 'A', duration: 120, cover_url: '' },
          position_seconds: 0,
          is_playing: true,
          volume: 80,
          server_timestamp_ms: Date.now(),
        })
        await new Promise((r) => setTimeout(r, 5))
      }

      expect(getTracksCalls).toBe(1)
    })

    it('reconciles room_get, room_request_list, and get_playback_state on sse-resync', async () => {
      const { roomSync } = await import('../lib/roomSync.svelte')
      const { deviceId } = await import('../lib/deviceSync')
      await import('../lib/audio.svelte')

      const myId = deviceId()
      roomSync.setupSseListeners()
      roomSync.currentRoom = {
        meta: { id: 'room-sse-1', name: 'SSE Room', visibility: 'public', playback_mode: 'sync' } as any,
        members: {
          [myId]: { device_id: myId, device_name: 'Me', role: 'dj', joined_at: 1, last_seen_at: 1 },
        },
        playback: { track: null, position_seconds: 0, is_playing: false, volume: 80, queue: [] },
      }

      mockCall.mockClear()
      mockCall.mockImplementation(async (cmd: string) => {
        if (cmd === 'room_get') return roomSync.currentRoom
        if (cmd === 'room_request_list') return []
        if (cmd === 'get_playback_state') {
          return {
            owner_device_id: null,
            owner_device_name: '',
            updated_at: 0,
            is_playing: false,
            position_seconds: 0,
            duration_seconds: 0,
            volume: 100,
            is_shuffle: false,
            repeat_mode: 'none',
            current_track: null,
            up_next: [],
          }
        }
        return { ok: true }
      })

      emitEvent('sse-resync', { reason: 'sse-lagged' })
      await new Promise((r) => setTimeout(r, 350))

      expect(mockCall).toHaveBeenCalledWith('room_get', expect.objectContaining({ roomId: 'room-sse-1' }))
      expect(mockCall).toHaveBeenCalledWith(
        'room_request_list',
        expect.objectContaining({ roomId: 'room-sse-1' }),
      )
      expect(mockCall).toHaveBeenCalledWith('get_playback_state')
    })

    it('handles extended remote commands and guards agent-audio-eq by target_device_id', async () => {
      const { audioState } = await import('../lib/audio.svelte')

      // audio.svelte resolves selfDeviceId = isTauri() ? 'desktop' : deviceId() at module init
      const selfId = 'desktop'
      audioState.setVolume(70)

      // Mute / Unmute / Crossfade / EQ / Auto-EQ remote commands addressed to self
      emitEvent('playback-remote-command', {
        target_device_id: selfId,
        from_device_id: 'phone-client',
        command: 'mute',
        value: null,
        payload: null,
      })
      expect(audioState.volume).toBe(0)

      emitEvent('playback-remote-command', {
        target_device_id: selfId,
        from_device_id: 'phone-client',
        command: 'unmute',
        value: null,
        payload: null,
      })
      expect(audioState.volume).toBe(70)

      emitEvent('playback-remote-command', {
        target_device_id: selfId,
        from_device_id: 'phone-client',
        command: 'set_crossfade',
        value: null,
        payload: { seconds: 6 },
      })
      expect(audioState.crossfadeDuration).toBe(6)

      emitEvent('playback-remote-command', {
        target_device_id: selfId,
        from_device_id: 'phone-client',
        command: 'set_eq_band',
        value: null,
        payload: { band: 0, gain: 4.5 },
      })
      expect(audioState.eqBands[0]).toBe(4.5)

      emitEvent('playback-remote-command', {
        target_device_id: selfId,
        from_device_id: 'phone-client',
        command: 'apply_eq_preset',
        value: null,
        payload: { preset: 'Bass Booster' },
      })
      expect(audioState.eqBands[0]).toBe(6)
      expect(audioState.activePreset).toBe('Bass Booster')

      emitEvent('playback-remote-command', {
        target_device_id: selfId,
        from_device_id: 'phone-client',
        command: 'reset_eq',
        value: null,
        payload: null,
      })
      expect(audioState.eqBands[0]).toBe(0)

      emitEvent('playback-remote-command', {
        target_device_id: selfId,
        from_device_id: 'phone-client',
        command: 'set_auto_eq',
        value: null,
        payload: { enabled: true },
      })
      expect(audioState.autoEqEnabled).toBe(true)

      emitEvent('playback-remote-command', {
        target_device_id: selfId,
        from_device_id: 'phone-client',
        command: 'set_auto_eq',
        value: null,
        payload: { enabled: false },
      })
      expect(audioState.autoEqEnabled).toBe(false)

      emitEvent('playback-remote-command', {
        target_device_id: selfId,
        from_device_id: 'phone-client',
        command: 'reset_eq',
        value: null,
        payload: null,
      })
      expect(audioState.eqBands[0]).toBe(0)

      // agent-audio-eq targeted at ANOTHER device must be ignored
      emitEvent('agent-audio-eq', {
        action: 'apply_preset',
        target: 'Bass Booster',
        target_device_id: 'some-other-phone-id',
      })
      expect(audioState.eqBands[0]).toBe(0)

      // agent-audio-eq targeted at THIS device applies cleanly
      emitEvent('agent-audio-eq', {
        action: 'apply_preset',
        target: 'Rock',
        target_device_id: selfId,
      })
      expect(audioState.eqBands[0]).toBe(3.5)
      expect(audioState.activePreset).toBe('Rock')

      // agent-audio-eq apply_preset with null target must NOT throw TypeError
      expect(() =>
        emitEvent('agent-audio-eq', {
          action: 'apply_preset',
          target: null,
          target_device_id: selfId,
        }),
      ).not.toThrow()
      expect(audioState.activePreset).toBe('Rock')

      // agent-queue-control handles plural `tracks` array for `add` and `play_next`
      emitEvent('agent-queue-control', { action: 'clear', target_device_id: selfId })
      emitEvent('agent-queue-control', {
        action: 'add',
        tracks: [
          { id: 'qt-1', title: 'Queue One', artist: 'A', album: 'Alb', duration: 120 },
          { id: 'qt-2', title: 'Queue Two', artist: 'B', album: 'Alb', duration: 130 },
        ],
        target_device_id: selfId,
      })
      expect(audioState.upcomingQueue.map((t) => t.id)).toEqual(['qt-1', 'qt-2'])

      emitEvent('agent-queue-control', {
        action: 'play_next',
        tracks: [
          { id: 'qt-3', title: 'Next First', artist: 'C', album: 'Alb', duration: 110 },
          { id: 'qt-4', title: 'Next Second', artist: 'D', album: 'Alb', duration: 115 },
        ],
        target_device_id: selfId,
      })
      expect(audioState.upcomingQueue.slice(0, 2).map((t) => t.id)).toEqual(['qt-3', 'qt-4'])

      // agent-favorite-toggled updates currentTrack and tracks idempotently when boolean given
      const favTrack = {
        id: 'fav-t-1',
        title: 'Fav Track',
        artist: 'Artist',
        album: 'Album',
        duration: '3:00',
        is_favorite: false,
      }
      audioState.purgeMissingTracks([favTrack])
      audioState.playTrack(favTrack)
      emitEvent('agent-favorite-toggled', { track_id: 'fav-t-1', is_favorite: true })
      emitEvent('agent-favorite-toggled', { track_id: 'fav-t-1', is_favorite: true })
      expect(audioState.currentTrack?.is_favorite).toBe(true)
      expect(audioState.tracks[0]?.is_favorite).toBe(true)
    })
  })

  describe('2. A2A Session Isolation', () => {
    it('rejects omni-a2a-default-session and all omni-a2a-* session IDs in shouldPersistExternalSessionId', async () => {
      const { shouldPersistExternalSessionId, A2A_DEFAULT_SESSION_ID } = await import(
        '../lib/omniContextHelpers'
      )

      expect(shouldPersistExternalSessionId(undefined)).toBe(false)
      expect(shouldPersistExternalSessionId(null)).toBe(false)
      expect(shouldPersistExternalSessionId('')).toBe(false)
      expect(shouldPersistExternalSessionId('   ')).toBe(false)
      expect(shouldPersistExternalSessionId(A2A_DEFAULT_SESSION_ID)).toBe(false)
      expect(shouldPersistExternalSessionId('omni-a2a-worker-42')).toBe(false)
      expect(shouldPersistExternalSessionId('omni-a2a-1762512000')).toBe(false)

      expect(shouldPersistExternalSessionId('session-user-main')).toBe(true)
      expect(shouldPersistExternalSessionId('cli-chat-991')).toBe(true)
    })
  })

  describe('3. Zero UI Emojis, Locale Symmetry, Host Capabilities & IME Safety', () => {
    const LOCALES = ['en', 'vi', 'zh'] as const
    const UI_EMOJI_RE = /[\u{1F300}-\u{1FAFF}\u{2600}-\u{27BF}\u2726\u266A\u2191\u2193]/u

    function collectKeys(obj: Record<string, any>, prefix = ''): string[] {
      const keys: string[] = []
      for (const [k, v] of Object.entries(obj)) {
        const full = prefix ? `${prefix}.${k}` : k
        if (v && typeof v === 'object' && !Array.isArray(v)) {
          keys.push(...collectKeys(v, full))
        } else {
          keys.push(full)
        }
      }
      return keys.sort()
    }

    function collectStringValues(obj: Record<string, any>): { key: string; value: string }[] {
      const out: { key: string; value: string }[] = []
      const walk = (node: Record<string, any>, prefix = '') => {
        for (const [k, v] of Object.entries(node)) {
          const full = prefix ? `${prefix}.${k}` : k
          if (typeof v === 'string') out.push({ key: full, value: v })
          else if (v && typeof v === 'object' && !Array.isArray(v)) walk(v, full)
        }
      }
      walk(obj)
      return out
    }

    it('maintains 100% key symmetry and zero UI emojis across en.json, vi.json, and zh.json', () => {
      const parsed = Object.fromEntries(
        LOCALES.map((loc) => [
          loc,
          JSON.parse(
            fs.readFileSync(path.join(REPO_ROOT, `src/lib/i18n/locales/${loc}.json`), 'utf8'),
          ),
        ]),
      ) as Record<(typeof LOCALES)[number], Record<string, any>>

      const enKeys = collectKeys(parsed.en)
      expect(collectKeys(parsed.vi)).toEqual(enKeys)
      expect(collectKeys(parsed.zh)).toEqual(enKeys)

      for (const loc of LOCALES) {
        for (const { key, value } of collectStringValues(parsed[loc])) {
          expect(
            UI_EMOJI_RE.test(value),
            `Unexpected UI emoji in ${loc}.json key "${key}": ${value}`,
          ).toBe(false)
        }
      }
    })

    it('contains zero UI emojis across all Svelte components (excluding comments)', () => {
      const compDir = path.join(REPO_ROOT, 'src/lib/components')
      for (const file of fs.readdirSync(compDir)) {
        if (!file.endsWith('.svelte')) continue
        const raw = fs.readFileSync(path.join(compDir, file), 'utf8')
        const stripped = raw
          .replace(/<!--[\s\S]*?-->/g, '')
          .replace(/\/\*[\s\S]*?\*\//g, '')
          .replace(/\/\/.*$/gm, '')
        expect(
          UI_EMOJI_RE.test(stripped),
          `Unexpected UI emoji found in src/lib/components/${file}`,
        ).toBe(false)
      }
    })

    it('preserves exact 42 DESKTOP_ONLY_COMMANDS in hostCapabilities.ts (41 domain + gap_execute)', async () => {
      const { DESKTOP_ONLY_COMMANDS, isDesktopOnly } = await import('../lib/hostCapabilities')
      expect(DESKTOP_ONLY_COMMANDS.length).toBe(42)
      expect(isDesktopOnly('gap_execute')).toBe(true)
      expect(isDesktopOnly('get_federation_status')).toBe(true)
      expect(isDesktopOnly('set_federation_inbound_enabled')).toBe(true)
      expect(isDesktopOnly('rotate_federation_peer_token')).toBe(true)
    })

    it('enforces IME composition guards in chat, download, settings, room, playlist, and search inputs', () => {
      const imeTargets = [
        'src/lib/components/OmniContextPane.svelte',
        'src/lib/components/DownloadView.svelte',
        'src/lib/components/SettingsView.svelte',
        'src/lib/components/RoomView.svelte',
        'src/lib/components/PlaylistsView.svelte',
        'src/lib/components/SearchView.svelte',
      ]
      for (const rel of imeTargets) {
        const src = fs.readFileSync(path.join(REPO_ROOT, rel), 'utf8')
        expect(src, `${rel} missing IME composition guard`).toMatch(/isComposing/)
      }
    })
  })
})
