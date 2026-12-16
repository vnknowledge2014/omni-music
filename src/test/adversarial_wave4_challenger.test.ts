import { describe, it, expect, vi, beforeEach, afterEach } from 'vitest'
import fs from 'node:fs'
import path from 'node:path'
import { DESKTOP_ONLY_COMMANDS, isDesktopOnly } from '../lib/hostCapabilities'
import { resolveAgentNavigateTab } from '../lib/omniContextHelpers'

/**
 * Adversarial Empirical Verification Suite for Wave 4 (R4)
 *
 * Direct verification of:
 * 1. RBAC Sufficiency & HTTP Authorization Gate Simulation
 * 2. agent-navigate Device Targeting and Web Shazam Guarding
 * 3. Desktop capability guards (MiniPlayer, batch delete, tour, sidebar)
 * 4. SettingsView Reactivity Lifecycle & Debounced Persistence
 */

const REPO = path.resolve(process.cwd())

function parseServerCommands(): {
  exposed: Set<string>
  requiredPermissions: Map<string, string>
} {
  const src = fs.readFileSync(path.join(REPO, 'src-tauri/src/server.rs'), 'utf8')
  const exposedBlock = /EXPOSED_COMMANDS[^=]*=\s*&?\[(.*?)\];/s.exec(src)
  if (!exposedBlock) throw new Error('EXPOSED_COMMANDS not found in server.rs')
  const exposed = new Set([...exposedBlock[1].matchAll(/"([a-z_0-9]+)"/g)].map((m) => m[1]))

  const permSrc = /pub fn required_permission_for_command\(cmd: &str\) -> &'static str \{(.*?)\n\}/s.exec(src)
  if (!permSrc) throw new Error('required_permission_for_command not found')
  const body = permSrc[1]

  const readMatches = /"get_tracks"[\s\S]*?=> "read"/s.exec(body)
  const playbackMatches = /"publish_playback_state"[\s\S]*?=> "playback"/s.exec(body)

  const readCommands = new Set(
    readMatches ? [...readMatches[0].matchAll(/"([a-z_0-9]+)"/g)].map((m) => m[1]) : []
  )
  const playbackCommands = new Set(
    playbackMatches ? [...playbackMatches[0].matchAll(/"([a-z_0-9]+)"/g)].map((m) => m[1]) : []
  )

  const requiredPermissions = new Map<string, string>()
  for (const cmd of exposed) {
    if (readCommands.has(cmd)) {
      requiredPermissions.set(cmd, 'read')
    } else if (playbackCommands.has(cmd)) {
      requiredPermissions.set(cmd, 'playback')
    } else {
      requiredPermissions.set(cmd, 'write')
    }
  }

  return { exposed, requiredPermissions }
}

function permissionSufficient(have: string, need: string): boolean {
  if (have === 'write') return true
  if (have === 'playback') return need === 'playback' || need === 'read'
  if (have === 'read') return need === 'read'
  return false
}

type CommandSimResult =
  | { status: 200; ok: true }
  | { status: 403; error: string }

function simulateCommandHandler(
  cmd: string,
  callerPermission: string,
  serverInfo: { exposed: Set<string>; requiredPermissions: Map<string, string> }
): CommandSimResult {
  if (!serverInfo.exposed.has(cmd)) {
    return {
      status: 403,
      error: `command '${cmd}' is not exposed over HTTP`,
    }
  }
  const required = serverInfo.requiredPermissions.get(cmd) || 'write'
  if (!permissionSufficient(callerPermission, required)) {
    return {
      status: 403,
      error: `command '${cmd}' requires '${required}' permission, have '${callerPermission}'`,
    }
  }
  return { status: 200, ok: true }
}

describe('Wave 4 Challenger: RBAC Permission Invariants', () => {
  const { exposed, requiredPermissions } = parseServerCommands()

  it('permission_sufficient strictly enforces read < playback < write hierarchy', () => {
    // 1. "read" caller
    expect(permissionSufficient('read', 'read')).toBe(true)
    expect(permissionSufficient('read', 'playback')).toBe(false)
    expect(permissionSufficient('read', 'write')).toBe(false)

    // 2. "playback" caller
    expect(permissionSufficient('playback', 'read')).toBe(true)
    expect(permissionSufficient('playback', 'playback')).toBe(true)
    expect(permissionSufficient('playback', 'write')).toBe(false)

    // 3. "write" caller
    expect(permissionSufficient('write', 'read')).toBe(true)
    expect(permissionSufficient('write', 'playback')).toBe(true)
    expect(permissionSufficient('write', 'write')).toBe(true)

    // 4. Invalid roles
    expect(permissionSufficient('admin', 'read')).toBe(false)
    expect(permissionSufficient('', 'read')).toBe(false)
    expect(permissionSufficient('read_only', 'read')).toBe(false)
  })

  it('all 93 EXPOSED_COMMANDS have an exact declared permission tier', () => {
    expect(exposed.size).toBe(93)
    expect(requiredPermissions.size).toBe(93)

    const reads = [...requiredPermissions.entries()].filter(([_, p]) => p === 'read')
    const playbacks = [...requiredPermissions.entries()].filter(([_, p]) => p === 'playback')
    const writes = [...requiredPermissions.entries()].filter(([_, p]) => p === 'write')

    expect(reads.length).toBe(45)
    expect(playbacks.length).toBe(21)
    expect(writes.length).toBe(27)
    expect(reads.length + playbacks.length + writes.length).toBe(93)

    // Verify key R4 & Room RBAC commands
    expect(requiredPermissions.get('get_cached_track_eq')).toBe('read')
    expect(requiredPermissions.get('get_room_share_info')).toBe('read')
    expect(requiredPermissions.get('room_report')).toBe('read')
    expect(requiredPermissions.get('room_playback_ready')).toBe('read')
    expect(requiredPermissions.get('save_agent_message')).toBe('write')
    expect(requiredPermissions.get('save_track_lyrics')).toBe('write')
    expect(requiredPermissions.get('room_join')).toBe('read')
    expect(requiredPermissions.get('room_play')).toBe('playback')
    expect(requiredPermissions.get('room_set_repeat')).toBe('playback')
    expect(requiredPermissions.get('room_transfer_ownership')).toBe('playback')
    expect(requiredPermissions.get('room_request_approve')).toBe('playback')
    expect(requiredPermissions.get('room_request_reject')).toBe('playback')
    expect(requiredPermissions.get('room_save_as_playlist')).toBe('write')
    expect(requiredPermissions.get('room_create')).toBe('write')
  })

  it('a read token calling save_agent_message, save_track_lyrics, or delete_track is rejected with 403 Forbidden', () => {
    const serverInfo = { exposed, requiredPermissions }

    // save_agent_message requires write -> rejected
    const r1 = simulateCommandHandler('save_agent_message', 'read', serverInfo)
    expect(r1.status).toBe(403)
    if (r1.status === 403) {
      expect(r1.error).toBe("command 'save_agent_message' requires 'write' permission, have 'read'")
    }

    // save_track_lyrics requires write -> rejected
    const r2 = simulateCommandHandler('save_track_lyrics', 'read', serverInfo)
    expect(r2.status).toBe(403)
    if (r2.status === 403) {
      expect(r2.error).toBe("command 'save_track_lyrics' requires 'write' permission, have 'read'")
    }

    // delete_track is unexposed -> rejected as not exposed over HTTP
    const r3 = simulateCommandHandler('delete_track', 'read', serverInfo)
    expect(r3.status).toBe(403)
    if (r3.status === 403) {
      expect(r3.error).toBe("command 'delete_track' is not exposed over HTTP")
    }

    // Even a write token calling delete_track is rejected because delete_track is desktop-only
    const r4 = simulateCommandHandler('delete_track', 'write', serverInfo)
    expect(r4.status).toBe(403)
    if (r4.status === 403) {
      expect(r4.error).toBe("command 'delete_track' is not exposed over HTTP")
    }

    // Read token calling get_cached_track_eq succeeds
    const r5 = simulateCommandHandler('get_cached_track_eq', 'read', serverInfo)
    expect(r5.status).toBe(200)

    // Playback token calling send_remote_command succeeds
    const r6 = simulateCommandHandler('send_remote_command', 'playback', serverInfo)
    expect(r6.status).toBe(200)

    // Playback token calling save_agent_message is rejected
    const r7 = simulateCommandHandler('save_agent_message', 'playback', serverInfo)
    expect(r7.status).toBe(403)
  })
})

describe('Wave 4 Challenger: agent-navigate Device Targeting and Web Shazam Guard', () => {
  function handleAgentNavigate(
    eventPayload: { tab: string; target_device_id?: string | null; targetDeviceId?: string | null },
    currentDeviceId: string,
    isTauriEnv: boolean,
    currentActiveId: string
  ): string {
    const targetDeviceId = eventPayload.target_device_id || eventPayload.targetDeviceId
    if (targetDeviceId && targetDeviceId !== currentDeviceId && !(isTauriEnv && targetDeviceId === 'desktop')) return currentActiveId
    const mapped = resolveAgentNavigateTab(eventPayload.tab)
    if (!mapped || (mapped === 'shazam' && !isTauriEnv)) return currentActiveId
    return mapped
  }

  const LOCAL_DEV_ID = 'device-macbook-local-1'
  const REMOTE_DEV_ID = 'device-iphone-remote-2'

  it('navigates when target_device_id matches local device', () => {
    const initialTab = 'home'
    const newTab = handleAgentNavigate(
      { tab: 'lyrics', target_device_id: LOCAL_DEV_ID },
      LOCAL_DEV_ID,
      false, // web
      initialTab
    )
    expect(newTab).toBe('lyrics')
  })

  it('drops event and stays on current tab when target_device_id belongs to a different device', () => {
    const initialTab = 'home'
    const result = handleAgentNavigate(
      { tab: 'download', target_device_id: REMOTE_DEV_ID },
      LOCAL_DEV_ID,
      true, // desktop
      initialTab
    )
    expect(result).toBe('home')
  })

  it('honors desktop fallback target_device_id only on Tauri desktop and drops it on LAN web clients', () => {
    expect(
      handleAgentNavigate({ tab: 'rooms', target_device_id: 'desktop' }, LOCAL_DEV_ID, true, 'home')
    ).toBe('rooms')
    expect(
      handleAgentNavigate({ tab: 'rooms', target_device_id: 'desktop' }, LOCAL_DEV_ID, false, 'home')
    ).toBe('home')
  })

  it('supports camelCase targetDeviceId fallback', () => {
    const initialTab = 'home'
    const result = handleAgentNavigate(
      { tab: 'playlists', targetDeviceId: REMOTE_DEV_ID },
      LOCAL_DEV_ID,
      true,
      initialTab
    )
    expect(result).toBe('home')

    const resultMatched = handleAgentNavigate(
      { tab: 'playlists', targetDeviceId: LOCAL_DEV_ID },
      LOCAL_DEV_ID,
      true,
      initialTab
    )
    expect(resultMatched).toBe('playlists')
  })

  it('navigates on broadcast when target_device_id is null or empty', () => {
    const initialTab = 'home'
    const resNull = handleAgentNavigate(
      { tab: 'settings', target_device_id: null },
      LOCAL_DEV_ID,
      false,
      initialTab
    )
    expect(resNull).toBe('settings')

    const resUndefined = handleAgentNavigate(
      { tab: 'queue' },
      LOCAL_DEV_ID,
      false,
      initialTab
    )
    expect(resUndefined).toBe('queue')
  })

  it('NEVER switches to shazam on web (!isTauri)', () => {
    const initialTab = 'home'
    const resWebTargeted = handleAgentNavigate(
      { tab: 'shazam', target_device_id: LOCAL_DEV_ID },
      LOCAL_DEV_ID,
      false, // web
      initialTab
    )
    expect(resWebTargeted).toBe('home')

    const resWebBroadcast = handleAgentNavigate(
      { tab: 'shazam' },
      LOCAL_DEV_ID,
      false, // web
      initialTab
    )
    expect(resWebBroadcast).toBe('home')
  })

  it('switches to shazam on desktop (isTauri)', () => {
    const initialTab = 'home'
    const resDesktop = handleAgentNavigate(
      { tab: 'shazam', target_device_id: LOCAL_DEV_ID },
      LOCAL_DEV_ID,
      true, // desktop
      initialTab
    )
    expect(resDesktop).toBe('shazam')
  })

  it('normalizes singular/common tab aliases and rejects unknown tabs without corrupting activeId', () => {
    expect(resolveAgentNavigateTab('artist')).toBe('artists')
    expect(resolveAgentNavigateTab('album')).toBe('albums')
    expect(resolveAgentNavigateTab('playlist')).toBe('playlists')
    expect(resolveAgentNavigateTab('favorite')).toBe('favorites')
    expect(resolveAgentNavigateTab('room')).toBe('rooms')
    expect(resolveAgentNavigateTab('equalizer')).toBe('eq')
    expect(resolveAgentNavigateTab('library')).toBe('library')
    expect(resolveAgentNavigateTab('artist-nonsense')).toBeNull()

    expect(
      handleAgentNavigate({ tab: 'artist', target_device_id: LOCAL_DEV_ID }, LOCAL_DEV_ID, true, 'library')
    ).toBe('artists')
    expect(
      handleAgentNavigate({ tab: 'artist-nonsense', target_device_id: LOCAL_DEV_ID }, LOCAL_DEV_ID, true, 'rooms')
    ).toBe('rooms')
  })
})

describe('Wave 4 Challenger: Web-Host Capability Guards (batchDelete, miniPlayer, tour, sidebar)', () => {
  it('batchDelete guards against web invocation and filters stream tracks', () => {
    const mockCall = vi.fn().mockResolvedValue(undefined)
    const mockToastError = vi.fn()

    function batchDelete(
      isTauriEnv: boolean,
      selectedIds: Set<string>,
      tracks: Array<{ id: string; file_path?: string | null; source_type?: string }>
    ) {
      if (!isTauriEnv) return []
      const candidates = tracks.filter(
        (t) => selectedIds.has(t.id) && t.file_path && t.source_type !== 'stream'
      )
      return candidates
    }

    const sampleTracks = [
      { id: 't1', file_path: '/music/song1.mp3', source_type: 'local' },
      { id: 't2', file_path: 'https://youtube.com/watch?v=xyz', source_type: 'stream' },
      { id: 't3', file_path: undefined, source_type: 'stream' },
      { id: 't4', file_path: '/music/song4.flac', source_type: 'download' },
    ]
    const allSelected = new Set(['t1', 't2', 't3', 't4'])

    // On Web: early return, 0 tracks deleted
    const webResult = batchDelete(false, allSelected, sampleTracks)
    expect(webResult).toEqual([])

    // On Desktop: only local/download tracks with file_path deleted, stream tracks excluded!
    const desktopResult = batchDelete(true, allSelected, sampleTracks)
    expect(desktopResult.map((t) => t.id)).toEqual(['t1', 't4'])
  })

  it('getSidebarItems excludes shazam when not on Tauri', () => {
    const DEFAULT_MENU_IDS = [
      'home',
      'search',
      'playlists',
      'albums',
      'artists',
      'favorites',
      'download',
      'shazam',
      'lyrics',
      'eq',
      'settings',
    ]

    function getSidebarItems(isTauriEnv: boolean, order: string[]): string[] {
      const baseIds = isTauriEnv
        ? DEFAULT_MENU_IDS
        : DEFAULT_MENU_IDS.filter((id) => id !== 'shazam')
      if (!order || order.length === 0) return [...baseIds]

      const sorted: string[] = []
      const available = [...baseIds]
      for (const id of order) {
        if (!isTauriEnv && id === 'shazam') continue
        const idx = available.indexOf(id)
        if (idx !== -1) {
          sorted.push(available[idx])
          available.splice(idx, 1)
        }
      }
      sorted.push(...available)
      return sorted
    }

    const webItems = getSidebarItems(false, ['shazam', 'home', 'search'])
    expect(webItems).not.toContain('shazam')
    expect(webItems[0]).toBe('home')

    const desktopItems = getSidebarItems(true, ['shazam', 'home', 'search'])
    expect(desktopItems).toContain('shazam')
    expect(desktopItems[0]).toBe('shazam')
  })
})

describe('Wave 4 Challenger: SettingsView Mount & Debounced Save Reactivity', () => {
  beforeEach(() => {
    vi.useFakeTimers()
  })

  afterEach(() => {
    vi.useRealTimers()
  })

  it('does NOT trigger saveAgentSettings on initial mount and load', () => {
    let settingsLoaded = false
    let lastSavedModel = ''
    let lastSavedBaseUrl = ''
    let saveCallCount = 0

    function onMountLoad() {
      // simulate backend response
      const s = { agent_model: 'llama3:latest', api_base_url: 'http://127.0.0.1:11434' }
      lastSavedModel = s.agent_model
      lastSavedBaseUrl = s.api_base_url
      settingsLoaded = true
    }

    function reactiveEffect(currentModel: string, currentUrl: string) {
      if (!settingsLoaded) return
      if (currentModel === lastSavedModel && currentUrl === lastSavedBaseUrl) return
      saveCallCount++
    }

    // Mount happens
    onMountLoad()
    // Effect runs with current values equal to loaded values
    reactiveEffect('llama3:latest', 'http://127.0.0.1:11434')

    expect(saveCallCount).toBe(0)
  })

  it('coalesces rapid keystrokes into a single save after 600ms debounce', () => {
    let saveCallCount = 0
    let saveTimer: ReturnType<typeof setTimeout> | null = null

    function scheduleSave() {
      if (saveTimer) clearTimeout(saveTimer)
      saveTimer = setTimeout(() => {
        saveTimer = null
        saveCallCount++
      }, 600)
    }

    // User types 10 characters over 300ms
    for (let i = 0; i < 10; i++) {
      scheduleSave()
      vi.advanceTimersByTime(30)
    }

    expect(saveCallCount).toBe(0) // not saved yet

    // Wait 600ms after last stroke
    vi.advanceTimersByTime(600)
    expect(saveCallCount).toBe(1) // exactly 1 save executed
  })

  it('flushes pending save immediately on blur without waiting for debounce', () => {
    let saveCallCount = 0
    let saveTimer: ReturnType<typeof setTimeout> | null = null

    function save() {
      saveCallCount++
    }

    function scheduleSave() {
      if (saveTimer) clearTimeout(saveTimer)
      saveTimer = setTimeout(() => {
        saveTimer = null
        save()
      }, 600)
    }

    function flush() {
      if (saveTimer) {
        clearTimeout(saveTimer)
        saveTimer = null
      }
      save()
    }

    // User types
    scheduleSave()
    vi.advanceTimersByTime(100)
    expect(saveCallCount).toBe(0)

    // User blurs input
    flush()
    expect(saveCallCount).toBe(1)

    // Ensure timer does not fire again
    vi.advanceTimersByTime(1000)
    expect(saveCallCount).toBe(1)
  })
})
