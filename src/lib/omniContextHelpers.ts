import type { Track } from './audio.svelte.ts'

export interface ChatSessionSummary {
  id: string
  title: string | null
  updated_at: number
}

export interface AudioContextInput {
  currentTrack: Track | null
  isPlaying: boolean
  isBuffering: boolean
  bufferProgress: number | null
  isMirroring: boolean
  activeDeviceName: string | null
  currentTime: number
  volume: number
  isShuffle: boolean
  repeatMode: string
  autoEqEnabled: boolean
  activeTab?: string | null
  personalQueue?: Array<{ id: string; title: string; artist: string }>
  lastPlaybackError?: string | null
  playbackMode?: 'single' | 'playlist' | 'mix'
  activeCollectionTitle?: string | null
}

export const A2A_DEFAULT_SESSION_ID = 'omni-a2a-default-session'

/**
 * Build the authoritative live player context JSON sent with every `agent_chat` turn.
 * Includes `source_type`, `file_path`, `video_id`, `isBuffering`, and cross-device
 * mirroring fields so the backend AI never invents placeholder URLs or misses active tracks.
 */
export function buildAgentContextPayload(state: AudioContextInput): string {
  const track = state.currentTrack
  if (track) {
    const rawPath = track.file_path ?? null
    const resolvedVideoId =
      track.video_id ||
      (typeof rawPath === 'string' && rawPath.startsWith('yt:') ? rawPath.slice(3) : null)

    return JSON.stringify({
      id: track.id,
      title: track.title,
      artist: track.artist,
      album: track.album,
      duration: track.duration,
      source_type: track.source_type ?? null,
      file_path: rawPath,
      video_id: resolvedVideoId,
      isPlaying: state.isPlaying,
      isBuffering: state.isBuffering,
      bufferProgress: state.bufferProgress,
      isMirroring: state.isMirroring,
      activeDeviceName: state.activeDeviceName,
      currentTime: state.currentTime,
      volume: state.volume,
      isShuffle: state.isShuffle,
      repeatMode: state.repeatMode,
      autoEqEnabled: state.autoEqEnabled,
      activeTab: state.activeTab ?? null,
      personalQueue: state.personalQueue ?? [],
      playbackMode: state.playbackMode ?? 'single',
      activeCollectionTitle: state.activeCollectionTitle ?? null,
      lastPlaybackError: state.lastPlaybackError ?? null,
    })
  }

  return JSON.stringify({
    id: null,
    title: null,
    artist: null,
    album: null,
    duration: 0,
    source_type: null,
    file_path: null,
    video_id: null,
    isPlaying: false,
    isBuffering: false,
    bufferProgress: null,
    isMirroring: state.isMirroring,
    activeDeviceName: state.activeDeviceName,
    currentTime: 0,
    volume: state.volume,
    isShuffle: state.isShuffle,
    repeatMode: state.repeatMode,
    autoEqEnabled: state.autoEqEnabled,
    activeTab: state.activeTab ?? null,
    personalQueue: state.personalQueue ?? [],
    playbackMode: state.playbackMode ?? 'single',
    activeCollectionTitle: state.activeCollectionTitle ?? null,
    lastPlaybackError: state.lastPlaybackError ?? null,
  })
}

/**
 * Resolve a live tool execution name into a localized status string via `t`.
 */
export function formatActiveToolStatus(
  activeToolName: string | null,
  t: (key: string, params?: Record<string, string | number>) => string,
): string {
  if (!activeToolName) {
    return t('omni_context.thinking')
  }
  switch (activeToolName) {
    case 'playback_control':
    case 'queue_manage':
    case 'device_control':
    case 'sleep_timer':
    case 'room_manage':
      return t('omni_context.tool_playback')
    case 'search_youtube':
      return t('omni_context.tool_youtube')
    case 'web_search':
    case 'image_search':
      return t('omni_context.tool_web')
    case 'get_lyric':
    case 'search_lyrics':
    case 'apply_lyric':
    case 'set_custom_lyrics':
    case 'ai_sync_lyrics':
      return t('omni_context.tool_lyrics')
    case 'library_search':
    case 'search_all':
    case 'browse_library':
    case 'get_history':
    case 'get_ai_space':
      return t('omni_context.tool_library')
    case 'audio_eq':
    case 'search_headphone_eq':
    case 'save_eq_preset':
    case 'delete_eq_preset':
      return t('omni_context.tool_eq')
    case 'download_track':
    case 'library_manage':
      return t('omni_context.tool_download')
    case 'clarify_intent':
      return t('omni_context.tool_clarify')
    default:
      return t('omni_context.tool_generic', { tool: activeToolName })
  }
}

export interface RoomContextInput {
  id: string
  name: string
  role: string
  members: Record<string, unknown> | null | undefined
  playback_mode: string
  repeat_mode?: string
  sync_volume?: boolean
  is_pinned?: boolean
  request_policy?: string
  current_track: unknown | null
  pending_requests_count: number
  active_playback_source?: 'room' | 'personal'
  local_room_audio_muted?: boolean
}

/**
 * Attach room context metadata to an existing agent context JSON string.
 * Uses `Object.keys(members ?? {}).length` since `RoomData.members` is a `Record<string, RoomMember>`.
 */
export function attachRoomContextToPayload(basePayload: string, room: RoomContextInput): string {
  try {
    const parsed = JSON.parse(basePayload)
    parsed.room = {
      id: room.id,
      name: room.name,
      role: room.role,
      members_count: Object.keys(room.members ?? {}).length,
      playback_mode: room.playback_mode,
      repeat_mode: room.repeat_mode,
      sync_volume: room.sync_volume,
      is_pinned: room.is_pinned,
      request_policy: room.request_policy,
      current_track: room.current_track,
      pending_requests_count: room.pending_requests_count,
      ...(room.active_playback_source !== undefined
        ? { active_playback_source: room.active_playback_source }
        : {}),
      ...(room.local_room_audio_muted !== undefined
        ? { local_room_audio_muted: room.local_room_audio_muted }
        : {}),
    }
    return JSON.stringify(parsed)
  } catch {
    return basePayload
  }
}

/**
 * Determine whether an external session ID should be persisted into `localStorage`.
 * `omni-a2a-default-session` is transient so CLI invocations never permanently hijack
 * the user's personal Desktop/Web chat session across app restarts.
 */
export function shouldPersistExternalSessionId(externalSessionId?: string | null): boolean {
  if (!externalSessionId || !externalSessionId.trim()) return false
  const trimmed = externalSessionId.trim()
  return trimmed !== A2A_DEFAULT_SESSION_ID && !trimmed.startsWith('omni-a2a-')
}

const AGENT_NAVIGATE_TAB_MAP: Record<string, string> = {
  home: 'home',
  search: 'search',
  library: 'library',
  all: 'library',
  all_tracks: 'library',
  'all-tracks': 'library',
  tracks: 'library',
  songs: 'library',
  playlists: 'playlists',
  playlist: 'playlists',
  rooms: 'rooms',
  room: 'rooms',
  listening_rooms: 'rooms',
  'listening-rooms': 'rooms',
  albums: 'albums',
  album: 'albums',
  artists: 'artists',
  artist: 'artists',
  'artist-view': 'artists',
  artist_view: 'artists',
  favorites: 'favorites',
  favorite: 'favorites',
  favourites: 'favorites',
  favourite: 'favorites',
  liked: 'favorites',
  liked_songs: 'favorites',
  eq: 'eq',
  equalizer: 'eq',
  equaliser: 'eq',
  download: 'download',
  downloads: 'download',
  settings: 'settings',
  setting: 'settings',
  preferences: 'settings',
  lyrics: 'lyrics',
  lyric: 'lyrics',
  queue: 'queue',
  up_next: 'queue',
  'up-next': 'queue',
  shazam: 'shazam',
}

/**
 * Normalize an incoming `agent-navigate` tab name (including singular/common aliases)
 * to a canonical frontend view ID, or `null` if the tab is unknown.
 */
export function resolveAgentNavigateTab(rawTab: string | null | undefined): string | null {
  if (!rawTab) return null
  const key = rawTab.trim().toLowerCase()
  return AGENT_NAVIGATE_TAB_MAP[key] ?? null
}
