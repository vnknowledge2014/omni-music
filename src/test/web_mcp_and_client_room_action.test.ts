import { describe, it, expect, beforeEach, afterEach, vi } from 'vitest'
import { registerOmniWebMcp, type OmniWebMcpModelContext } from '../lib/webMcp'
import { audioState } from '../lib/audio.svelte.ts'
import { roomSync } from '../lib/roomSync.svelte.ts'

describe('GAP v1.5.0 W3C WebMCP & clientRoomAction Frontend Suite', () => {
  const g = globalThis as any
  const origFetch = g.fetch

  beforeEach(() => {
    vi.restoreAllMocks()
    g.fetch = vi.fn().mockRejectedValue(new Error('offline-test'))
    delete (navigator as any).modelContext
    roomSync.cleanupRoomLocal()
  })

  afterEach(() => {
    delete (navigator as any).modelContext
    roomSync.cleanupRoomLocal()
    g.fetch = origFetch
    vi.restoreAllMocks()
  })

  it('registers all 6 typed WebMCP tools with hints, zero secrets, delegates cleanly, and cleans up', async () => {
    let activeTab = 'home'
    const joinRoomAction = vi.fn(async ({ roomId, autoPlay }: { roomId: string; autoPlay: boolean; password?: string }) => ({
      ok: true,
      roomId,
      playbackSource: 'room' as const,
      isPlaying: autoPlay,
    }))
    const leaveRoomAction = vi.fn(async () => ({ ok: true }))
    const switchPlaybackSource = vi.fn((source: 'room' | 'personal') => ({ ok: true, playbackSource: source }))
    const roomPlaybackAction = vi.fn(async (action: 'play' | 'pause' | 'next' | 'prev') => ({ ok: true, action }))

    const unregister = registerOmniWebMcp({
      getActiveTab: () => activeTab,
      isTauri: () => true,
      canAccessDownloadTab: () => true,
      resolveTab: (raw) => (raw === 'rooms' || raw === 'home' || raw === 'settings' ? raw : null),
      setActiveTab: (tab) => {
        activeTab = tab
      },
      getRoomSnapshot: () => ({
        isInRoom: true,
        playbackSource: 'room',
        currentRoomId: 'room-1',
        currentRoomName: 'Cosmos Station',
        isPlaying: false,
        canControlPlayback: true,
        trackTitle: 'I Want It That Way',
        trackArtist: 'Backstreet Boys',
      }),
      joinRoomAction,
      leaveRoomAction,
      switchPlaybackSource,
      roomPlaybackAction,
    })

    const mc = (navigator as Navigator & { modelContext?: OmniWebMcpModelContext }).modelContext
    expect(mc).toBeDefined()
    const tools = mc!.getTools()
    expect(tools.map((t) => t.name)).toEqual([
      'omni_get_ui_state',
      'omni_navigate_tab',
      'omni_join_room',
      'omni_leave_room',
      'omni_switch_playback_source',
      'omni_room_playback',
    ])

    const byName = new Map(tools.map((t) => [t.name, t]))
    expect(byName.get('omni_get_ui_state')?.hints.readOnlyHint).toBe(true)
    expect(byName.get('omni_join_room')?.hints.consequentialHint).toBe(true)
    expect(byName.get('omni_leave_room')?.hints.consequentialHint).toBe(true)
    expect(byName.get('omni_room_playback')?.hints.consequentialHint).toBe(true)

    const uiState = await mc!.executeTool('omni_get_ui_state', {})
    expect(uiState).toMatchObject({
      ok: true,
      activeTab: 'home',
      isInRoom: true,
      currentRoomId: 'room-1',
      currentRoomName: 'Cosmos Station',
      playbackSource: 'room',
    })
    expect(JSON.stringify(uiState)).not.toMatch(/token|password|apiKey|secret/i)

    const navRes = await mc!.executeTool('omni_navigate_tab', { tab: 'rooms' })
    expect(navRes).toEqual({ ok: true, tab: 'rooms' })
    expect(activeTab).toBe('rooms')

    const joinRes = await mc!.executeTool('omni_join_room', {
      roomId: 'cosmos-1',
      autoPlay: true,
      password: 'never-echo-this-password',
    })
    expect(joinRoomAction).toHaveBeenCalledWith({
      roomId: 'cosmos-1',
      autoPlay: true,
      password: 'never-echo-this-password',
    })
    expect(joinRes).toEqual({
      ok: true,
      roomId: 'cosmos-1',
      playbackSource: 'room',
      isPlaying: true,
      autoPlay: true,
    })
    expect(JSON.stringify(joinRes)).not.toContain('never-echo-this-password')

    expect(await mc!.executeTool('omni_switch_playback_source', { source: 'personal' })).toEqual({
      ok: true,
      playbackSource: 'personal',
    })
    expect(await mc!.executeTool('omni_room_playback', { action: 'next' })).toEqual({
      ok: true,
      action: 'next',
    })
    expect(await mc!.executeTool('omni_leave_room', { roomId: 'cosmos-1' })).toEqual({
      ok: true,
      roomId: 'cosmos-1',
    })

    unregister()
    expect((navigator as any).modelContext).toBeUndefined()
  })

  it('handles agent-room-action join (suspendForRoom + auto joinRoom + autoPlay), switch_source, and leave', async () => {
    const hadTauri = '__TAURI_INTERNALS__' in g
    const hadWindow = 'window' in g
    const origWindow = g.window
    g.__TAURI_INTERNALS__ = g.__TAURI_INTERNALS__ ?? {}
    if (!hadWindow) {
      g.window = new EventTarget()
    }

    try {
      const suspendSpy = vi.spyOn(audioState, 'suspendForRoom').mockImplementation(() => {})
      const mockRoom = {
        meta: {
          id: 'cosmos-station',
          name: 'Cosmos Station',
          owner_device_id: 'other-owner',
          sync_volume: false,
        },
        members: {},
        playback: {
          track: { id: 't1', title: 'I Want It That Way', artist: 'Backstreet Boys' },
          position_seconds: 0,
          is_playing: false,
          volume: 80,
          queue: [{ id: 'q1', track_id: 't1' }],
          history: [],
        },
        requests: [],
        reports: [],
      } as any

      vi.spyOn(roomSync, 'getRoom').mockResolvedValue(mockRoom)
      const joinSpy = vi.spyOn(roomSync, 'joinRoom').mockImplementation(async (roomId: string) => {
        roomSync.currentRoom = { ...mockRoom, meta: { ...mockRoom.meta, id: roomId } }
        roomSync.myRole = 'owner'
        roomSync.playbackSource = 'room'
        return { role: 'owner', room: roomSync.currentRoom! }
      })
      const playSpy = vi.spyOn(roomSync, 'play').mockResolvedValue({ ok: true })
      const switchSpy = vi.spyOn(roomSync, 'selectPlaybackSource').mockImplementation(() => {})
      const leaveSpy = vi.spyOn(roomSync, 'leaveRoom').mockResolvedValue({ ok: true })

      const dispatched: string[] = []
      const onNav = () => dispatched.push('omni-navigate-rooms')
      window.addEventListener('omni-navigate-rooms', onNav)

      await roomSync.handleAgentRoomAction({
        action: 'join',
        room_id: 'cosmos-station',
        target_device_id: 'desktop',
        auto_play: true,
        password: 'pw',
        admin_bypass: true,
      })

      window.removeEventListener('omni-navigate-rooms', onNav)

      expect(suspendSpy).toHaveBeenCalledTimes(1)
      expect(joinSpy).toHaveBeenCalledWith('cosmos-station', 'pw', undefined, true)
      expect(dispatched).toEqual(['omni-navigate-rooms'])
      expect(playSpy).toHaveBeenCalledWith('cosmos-station')

      await roomSync.handleAgentRoomAction({
        action: 'switch_source',
        target_device_id: 'desktop',
        playback_source: 'personal',
      })
      expect(switchSpy).toHaveBeenCalledWith('personal')

      await roomSync.handleAgentRoomAction({
        action: 'leave',
        room_id: 'cosmos-station',
        target_device_id: 'desktop',
      })
      expect(leaveSpy).toHaveBeenCalledWith('cosmos-station')
    } finally {
      if (!hadTauri) delete g.__TAURI_INTERNALS__
      if (!hadWindow) delete g.window
      else g.window = origWindow
    }
  })
})
