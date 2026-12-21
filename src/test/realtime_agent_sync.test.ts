import { describe, it, expect } from 'vitest'
import fs from 'node:fs'
import path from 'node:path'

const REPO_ROOT = path.resolve(process.cwd())

function readRepo(rel: string): string {
  return fs.readFileSync(path.join(REPO_ROOT, rel), 'utf8')
}

describe('realtime agent sync contracts across Svelte views and frontend stores', () => {
  it('backend.ts routes new invalidation events to library and sync GAP subscription branches', () => {
    const src = readRepo('src/lib/backend.ts')
    expect(src).toMatch(/const LIBRARY_EVENTS = new Set\(\[[\s\S]*?'custom_presets_changed'[\s\S]*?\]\)/)
    expect(src).toMatch(/const LIBRARY_EVENTS = new Set\(\[[\s\S]*?'library-folders-changed'[\s\S]*?\]\)/)
    expect(src).toMatch(/const SYNC_EVENTS = new Set\(\[[\s\S]*?'agent-memories-changed'[\s\S]*?\]\)/)
    expect(src).toMatch(/const SYNC_EVENTS = new Set\(\[[\s\S]*?'agent-chat-sessions-changed'[\s\S]*?\]\)/)
    expect(src).toMatch(/const SYNC_EVENTS = new Set\(\[[\s\S]*?'system-settings-changed'[\s\S]*?\]\)/)
  })

  it('audio.svelte.ts persists activePreset after both applyEqPreset and agent-audio-eq DB lookup', () => {
    const src = readRepo('src/lib/audio.svelte.ts')
    expect(src).toMatch(/activePreset = matchedKey;\s*\n\s*persistState\(\);/)
    expect(src).toMatch(/activePreset = p\.name;\s*\n\s*persistState\(\);/)
  })

  it('App.svelte avoids double set_mini_player when already_applied is set and reloads tracks on sse-resync', () => {
    const src = readRepo('src/App.svelte')
    expect(src).toMatch(/agent-mini-player[\s\S]*?if \(!event\.payload\.already_applied\)/)
    expect(src).toMatch(/sse-resync[\s\S]*?scheduleReloadTracks\(200\)/)
  })

  it('EqualizerView reloads immediately on custom_presets_changed and sse-resync, guards races, and clears deleted activePreset', () => {
    const src = readRepo('src/lib/components/EqualizerView.svelte')
    expect(src).toContain("subscribe('custom_presets_changed'")
    expect(src).toContain("subscribe('sse-resync'")
    expect(src).toContain('if (seq !== loadSeq) return;')
    expect(src).toMatch(/audioState\.activePreset &&[\s\S]*?!builtInPresets\[audioState\.activePreset\] &&[\s\S]*?!mapped\[audioState\.activePreset\][\s\S]*?audioState\.setActivePreset\(null\)/)
    expect(src).toContain('unlistenPreset.then')
    expect(src).toContain('unlistenResync.then')
  })

  it('PlaylistsView supports string and object playlist-updated payloads, listens to playlists_changed/library events, and exits deleted detail view', () => {
    const src = readRepo('src/lib/components/PlaylistsView.svelte')
    expect(src).toContain('function extractPlaylistId(payload: unknown): string')
    expect(src).toContain('obj.playlistId')
    expect(src).toContain('obj.playlist_id')
    for (const ev of ['playlist-updated', 'playlists_changed', 'metadata_fixed', 'library-updated', 'audio-library-updated', 'sse-resync']) {
      expect(src).toContain(`track('${ev}'`)
    }
    expect(src).toMatch(/if \(!updated\) \{[\s\S]*?selectedPlaylist = null;[\s\S]*?playlistTracks = \[\];[\s\S]*?isEditingPlaylist = false;/)
    expect(src).toContain('clearTimeout(refreshTimer)')
  })

  it('LyricsView reloads external lyrics-updated saves while suppressing its own immediate save flicker', () => {
    const src = readRepo('src/lib/components/LyricsView.svelte')
    expect(src).toContain('let selfSavedTrackId =')
    expect(src).toContain('let selfSavedAt =')
    expect(src).toMatch(/if \(p\.track_id !== currentTrackId\) \{[\s\S]*?safeLocalRemove\(`lyricsCache_\$\{p\.track_id\}`\);[\s\S]*?return;/)
    expect(src).toMatch(/if \(selfSavedTrackId === currentTrackId && Date\.now\(\) - selfSavedAt < 1500\)/)
    expect(src).toMatch(/safeLocalRemove\(`lyricsCache_\$\{currentTrackId\}`\);\s*\n\s*void loadLyrics\(\);/)
  })

  it('RoomsView refreshes immediately on room-created/deleted/reported and debounced on membership/owner events', () => {
    const src = readRepo('src/lib/components/RoomsView.svelte')
    for (const ev of [
      'room-created',
      'room-meta-changed',
      'room-deleted',
      'room-reported',
      'room-reports-changed',
      'room-member-joined',
      'room-member-left',
      'room-owner-changed',
      'sse-resync',
    ]) {
      expect(src).toContain(`'${ev}'`)
    }
    expect(src).toContain('scheduleLoadRooms(120)')
    expect(src).toContain('clearTimeout(reloadTimer)')
  })

  it('SettingsView subscribes to agent-memories-changed, library-folders-changed, system-settings-changed, and sse-resync with clean teardown', () => {
    const src = readRepo('src/lib/components/SettingsView.svelte')
    expect(src).toMatch(/import \{[^}]*subscribe[^}]*\} from '\.\.\/backend'/)
    for (const ev of ['agent-memories-changed', 'library-folders-changed', 'system-settings-changed', 'sse-resync']) {
      expect(src).toContain(`'${ev}'`)
    }
    for (const sec of ['agent_settings', 'system_one', 'server_access', 'paired_devices', 'api_key', 'federation']) {
      expect(src).toContain(`case '${sec}':`)
    }
    expect(src).toMatch(/if \(!saveDebounceTimer\) void loadAgentSettings\(\)/)
    expect(src).toContain('mounted = false')
  })

  it('OmniContextPane refreshes chat sessions and active chat history on agent-chat-sessions-changed when idle', () => {
    const src = readRepo('src/lib/components/OmniContextPane.svelte')
    expect(src).toContain("'agent-chat-sessions-changed'")
    expect(src).toMatch(/if \(!isLocalTurnInFlight && !isChatting && \(isTauri\(\) \|\| authToken\(\)\)\)/)
    expect(src).toContain('unlistenChatSessions.then')
  })

  it('library/search/space/download/picker views all subscribe to realtime invalidation events with clean teardown', () => {
    const checks: Array<[string, string[]]> = [
      ['src/lib/components/SpaceView.svelte', ['metadata_fixed', 'library-updated', 'audio-library-updated', 'sse-resync']],
      ['src/lib/components/HomeView.svelte', ['metadata_fixed', 'library-updated', 'audio-library-updated', 'sse-resync']],
      ['src/lib/components/AlbumsView.svelte', ['metadata_fixed', 'library-updated', 'audio-library-updated', 'sse-resync', 'backToAlbums()']],
      ['src/lib/components/ArtistsView.svelte', ['metadata_fixed', 'library-updated', 'audio-library-updated', 'sse-resync', 'backToArtists()']],
      ['src/lib/components/FavoritesView.svelte', ['favorites-updated', 'metadata_fixed', 'library-updated', 'audio-library-updated', 'sse-resync']],
      ['src/lib/components/SearchView.svelte', ['metadata_fixed', 'library-updated', 'audio-library-updated', 'sse-resync', 'playlists_changed', 'playlist-updated', 'search_tracks']],
      ['src/lib/components/DownloadView.svelte', ['metadata_fixed', 'library-updated', 'audio-library-updated', 'sse-resync']],
      ['src/lib/components/MainView.svelte', ['playlists_changed', 'playlist-updated', 'showPlaylistModal']],
      ['src/lib/components/RoomView.svelte', ['playlists_changed', 'playlist-updated', 'showAddPlaylistModal']],
    ]
    for (const [file, tokens] of checks) {
      const src = readRepo(file)
      for (const token of tokens) {
        expect(src, `${file} missing ${token}`).toContain(token)
      }
      expect(
        src.includes('mounted = false') || src.includes('disposed = true'),
        `${file} missing unmount guard`,
      ).toBe(true)
    }
  })
})
