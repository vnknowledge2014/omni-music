/**
 * Persisted Graph Agent Protocol (GAP 0.1.0-rc.1) operation catalog covering all 145
 * Omni Music query/mutation operations across the 7 native graph connectors
 * (`library`, `audio`, `sync`, `rooms`, `media`, `librarian`, `system`).
 */

export type GapOperationKind = 'query' | 'mutation'

export interface GapArgSpec {
  /** Exact GraphQL argument name in the connector SDL. */
  name: string
  /** Exact GraphQL SDL input type string (used for `$var: Type` declarations). */
  gqlType: string
  /** Accepted caller property aliases (camelCase / snake_case / legacy). */
  aliases: readonly string[]
  /** Fallback default when the SDL marks the argument NonNull (`!`). */
  requiredDefault?: unknown
  /** Optional input sanitizer/coercer matching strict typed GraphQL input objects. */
  coerce?: (val: unknown) => unknown
}

export interface GapOperationDef {
  cmd: string
  kind: GapOperationKind
  gqlField: string
  args: readonly GapArgSpec[]
  selection?: string
  normalizeResult?: (raw: unknown) => unknown
}

const TRACK_SELECTION =
  '{ id title artist album duration cover_url file_path is_favorite play_count genre source_type video_id year }'
const ALBUM_SELECTION = '{ id title artist_id artist_name year cover_url }'
const ARTIST_SELECTION = '{ id name cover_url }'
const PLAYLIST_SELECTION = '{ id name description cover_url created_at }'
const LIBRARY_FOLDER_SELECTION = '{ id path }'
const YOUTUBE_COLLECTION_SELECTION =
  '{ id kind title channel url thumbnail_url seed_video_id track_count }'
const GLOBAL_SEARCH_SELECTION = `{ local_tracks ${TRACK_SELECTION} youtube_tracks ${TRACK_SELECTION} youtube_collections ${YOUTUBE_COLLECTION_SELECTION} }`
const STREAM_MATCH_SELECTION = '{ matches { video_id track_id } }'
const EQ_PRESET_SELECTION = '{ id name gains is_custom }'
const CACHED_TRACK_EQ_SELECTION = '{ track_id bands }'
const AUDIO_PLAY_SELECTION = '{ file_path local_track_id }'
const SHAZAM_MATCH_SELECTION = '{ title artist album cover_url shazam_url isrc }'
const YOUTUBE_SEARCH_SELECTION =
  '{ id title url channel duration_string thumbnail_url view_count }'
const STREAM_TRACK_SELECTION = '{ video_id title artist duration thumbnail_url }'
const YOUTUBE_MIX_SELECTION = TRACK_SELECTION
const LYRICS_RESULT_SELECTION =
  '{ id name trackName artistName albumName duration instrumental syncedLyrics plainLyrics source matcherVersion candidates { id trackName artistName albumName duration hasSynced hasPlain } }'
const WEB_SEARCH_SELECTION = '{ query results }'
const IMAGE_SEARCH_SELECTION = '{ query urls }'
const HEADPHONE_EQ_SELECTION = '{ found headphone gains }'
const INSERT_STREAM_TRACK_SELECTION = '{ id video_id }'
const MEDIA_DOWNLOAD_SELECTION = '{ taskId message }'
const ALIGN_LYRICS_SELECTION = '{ lrc }'
const PREFETCH_STREAM_SELECTION = '{ ok videoId }'
const CHAT_MESSAGE_SELECTION = '{ id session_id role content created_at metadata_json }'
const CHAT_SESSION_SELECTION = '{ id title updated_at }'
const TRAJECTORY_EVENT_SELECTION =
  '{ id session_id turn_id seq event_type payload_json created_at }'
const AGENT_MEMORY_SELECTION = '{ id type content created_at trackId scope contextNodeId }'
const TRACK_ANALYSIS_SELECTION =
  '{ analysis { suggestion vibe sentiment bpm system_one { mood mood_confidence focus_fit workout_energy relax_calmness is_instrumental_prob backend } } }'
const EQ_ANALYSIS_SELECTION = '{ bands reason system_one_confidence backend }'
const AGENT_CHAT_SELECTION = '{ reply sessionId ownerDeviceId }'
const DELETE_CHAT_SESSION_SELECTION = '{ ok sessionId }'
const UNDO_ACTION_SELECTION = '{ message }'
const SAVE_AGENT_MESSAGE_SELECTION = '{ ok sessionId }'
const PROCESS_DOWNLOAD_FOLLOWUP_SELECTION = '{ ok message }'
const ADD_AGENT_MEMORY_SELECTION = '{ ok id contextNodeId }'
const DELETE_AGENT_MEMORY_SELECTION = '{ ok id }'
const LIBRARIAN_ACK_SELECTION = '{ ok }'
const LEARN_REASONING_SELECTION = '{ ok id contextNodeId text }'
const PLAYBACK_TRACK_SUMMARY_SELECTION =
  '{ id title artist album duration duration_seconds cover cover_url rawCoverUrl file_path source source_type video_id youtube_id bpm genre year track_number play_count is_favorite lyrics eq_gains }'
const PLAYBACK_STATE_SELECTION = `{ device_id device_name track ${PLAYBACK_TRACK_SUMMARY_SELECTION} position_seconds duration_seconds is_playing volume shuffle repeat_mode updated_at updated_at_ms queue ${PLAYBACK_TRACK_SUMMARY_SELECTION} }`
const SYNC_ACK_SELECTION = '{ ok }'
const SYNC_COMMAND_PAYLOAD_SELECTION = `{ action target query value band gain gains minutes tab track ${PLAYBACK_TRACK_SUMMARY_SELECTION} tracks ${PLAYBACK_TRACK_SUMMARY_SELECTION} target_device_id }`
const CLIENT_PLAYBACK_SELECTION = `{ ok event targetDeviceId action target payload ${SYNC_COMMAND_PAYLOAD_SELECTION} }`
const CLIENT_QUEUE_SELECTION = `{ ok event scope targetDeviceId queue ${PLAYBACK_TRACK_SUMMARY_SELECTION} payload ${SYNC_COMMAND_PAYLOAD_SELECTION} }`
const CLIENT_NAVIGATE_SELECTION = '{ ok event targetDeviceId tab }'
const ADD_TRACKS_TO_PLAYLIST_SELECTION =
  '{ ok playlist_id added_count skipped_count total_count }'
const CLIENT_SLEEP_TIMER_SELECTION = '{ ok event targetDeviceId minutes }'
const CLIENT_ROOM_SELECTION =
  '{ ok event action roomId targetDeviceId autoPlay playbackSource }'
const ROOM_META_FIELDS =
  'id name description visibility has_password owner_device_id owner_name cover_url max_members playback_mode created_at is_pinned repeat_mode sync_volume auto_play_queue request_policy creator_device_id linked_playlist_id'
const ROOM_META_SELECTION = `{ ${ROOM_META_FIELDS} }`
const ROOM_MEMBER_SELECTION = '{ device_id device_name role joined_at last_seen_at }'
const ROOM_QUEUE_ENTRY_SELECTION =
  '{ id track_id position added_by added_at requester_name note title artist duration cover_url file_path source_type video_id }'
const ROOM_REPORT_ENTRY_SELECTION =
  '{ id room_id reporter_device_id reporter_name reason created_at }'
const ROOM_LIST_ENTRY_SELECTION = `{ ${ROOM_META_FIELDS} member_count report_count is_playing current_track_id current_track_title current_track_artist reports ${ROOM_REPORT_ENTRY_SELECTION} }`
const ROOM_REQUEST_SELECTION =
  '{ id room_id track_id requested_by requester_name note upvotes created_at title artist duration cover_url }'
const ROOM_PLAYBACK_SELECTION = `{ trackId current_track_note current_track_requester_name track ${TRACK_SELECTION} position_seconds is_playing volume queue ${ROOM_QUEUE_ENTRY_SELECTION} history ${ROOM_QUEUE_ENTRY_SELECTION} }`
const ROOM_DATA_SELECTION = `{ meta ${ROOM_META_SELECTION} members ${ROOM_MEMBER_SELECTION} playback ${ROOM_PLAYBACK_SELECTION} requests ${ROOM_REQUEST_SELECTION} reports ${ROOM_REPORT_ENTRY_SELECTION} }`
const ROOM_SHARE_INFO_SELECTION = '{ baseUrl port lan lanIp guestEnabled guestToken }'
const ROOM_CREATE_SELECTION = `{ room ${ROOM_DATA_SELECTION} role member_token memberToken creator_token creatorToken room_id roomId meta ${ROOM_META_SELECTION} members ${ROOM_MEMBER_SELECTION} playback ${ROOM_PLAYBACK_SELECTION} requests ${ROOM_REQUEST_SELECTION} reports ${ROOM_REPORT_ENTRY_SELECTION} }`
const ROOM_DELETE_SELECTION = '{ ok dissolved_by_admin reason noop }'
const ROOM_JOIN_SELECTION = `{ role room ${ROOM_DATA_SELECTION} member_token memberToken }`
const ROOM_ACK_SELECTION = '{ ok noop }'
const ROOM_PLAYBACK_READY_SELECTION = '{ ok promoted }'
const ROOM_SET_REPEAT_SELECTION = '{ ok repeat_mode }'
const ROOM_QUEUE_ADD_BATCH_SELECTION = '{ ok added_count skipped_count total_count }'
const ROOM_QUEUE_ADD_PLAYLIST_SELECTION = '{ ok noop added_count skipped_count total_count }'
const ROOM_HEARTBEAT_SELECTION = '{ ok member_token memberToken creator_token creatorToken }'
const ROOM_SAVE_PLAYLIST_SELECTION = '{ ok playlist_id track_count }'
const ROOM_REQUEST_ADD_SELECTION = '{ status track_id request_id }'
const ROOM_REQUEST_VOTE_SELECTION = '{ ok upvotes }'
const ROOM_REPORT_SELECTION = '{ ok report_id report_count }'
const AUTH_INFO_SELECTION = '{ permission is_guest }'
const AGENT_SETTINGS_SELECTION =
  '{ agent_model api_base_url lan_access system_one_url system_one_provider system_one_model use_system_one fast_agent_model gap_response_cache_enabled gap_local_ipc_enabled gap_offline_lan_pqc_enabled gap_offline_lan_port guest_access_enabled federation_inbound_enabled youtube_browser_cookies }'
const SERVER_INFO_SELECTION =
  '{ port token url lan lanEnabled lanPending lanIp guestEnabled guestToken guestLanUrl lanUrl federation_inbound_enabled ngc_http_path ngc_grpc_path }'
const PAIRED_DEVICES_SELECTION =
  '{ devices { id name token_hash permission_level created_at last_seen_at } }'
const SYSTEM_ONE_STATUS_SELECTION =
  '{ enabled reachable installed url provider effective_provider model effective_model has_api_key ollama_reachable ollama_decision_models { name family size_bytes capabilities } laya_daemon_installed latency_ms error_detail }'
const PAIRING_SESSION_SELECTION = '{ session_id code expires_in_seconds }'
const SYSTEM_ACK_SELECTION = '{ ok id mini playing }'
const FEDERATION_STATUS_SELECTION =
  '{ inbound_enabled node_id max_hops http_path grpc_path peer_token_configured peer_token local_ipc_enabled local_ipc_endpoint ngc_peer_uds_enabled ngc_peer_uds_endpoint offline_lan_enabled offline_lan_endpoint offline_lan_node_id offline_lan_fingerprint offline_lan_paired_peers a2a_pqc_signed }'

function a(
  name: string,
  gqlType: string,
  aliases: readonly string[] = [name],
  requiredDefault?: unknown,
  coerce?: (val: unknown) => unknown,
): GapArgSpec {
  return coerce ? { name, gqlType, aliases, requiredDefault, coerce } : { name, gqlType, aliases, requiredDefault }
}

function camelAliases(camel: string, ...extra: string[]): readonly string[] {
  const snake = camel.replace(/[A-Z]/g, (m) => `_${m.toLowerCase()}`)
  const out = [camel]
  if (snake !== camel) out.push(snake)
  for (const e of extra) {
    if (!out.includes(e)) out.push(e)
  }
  return out
}

const ARGS_ROOM_COMMON: readonly GapArgSpec[] = [
  a('roomId', 'ID', camelAliases('roomId')),
  a('deviceId', 'ID', camelAliases('deviceId')),
  a('memberToken', 'String', camelAliases('memberToken')),
]

function normalizeFolders(raw: unknown): unknown {
  if (!Array.isArray(raw)) return raw
  return raw.map((item) => {
    if (Array.isArray(item)) return item
    if (item && typeof item === 'object' && 'id' in item && 'path' in item) {
      const obj = item as { id: string; path: string }
      return [obj.id, obj.path]
    }
    return item
  })
}

function normalizeGlobalSearch(raw: unknown): unknown {
  if (!raw || typeof raw !== 'object') return raw
  const obj = raw as Record<string, unknown>
  const withCollections = Array.isArray(obj.youtube_collections)
    ? obj
    : { ...obj, youtube_collections: [] }
  if (!('library_tracks' in withCollections) && 'local_tracks' in withCollections) {
    return {
      ...withCollections,
      library_tracks: withCollections.local_tracks,
    }
  }
  return withCollections
}

function normalizeStreamMatches(raw: unknown): unknown {
  if (raw && typeof raw === 'object' && !Array.isArray(raw) && 'matches' in raw) {
    const list = (raw as { matches?: unknown }).matches
    if (!Array.isArray(list)) return {}
    const out: Record<string, string> = {}
    for (const item of list) {
      if (item && typeof item === 'object') {
        const entry = item as Record<string, unknown>
        if (typeof entry.video_id === 'string' && typeof entry.track_id === 'string') {
          out[entry.video_id] = entry.track_id
        }
      }
    }
    return out
  }
  return raw
}

const PLAYBACK_TRACK_INPUT_KEYS = new Set([
  'id',
  'title',
  'artist',
  'album',
  'duration',
  'duration_seconds',
  'cover',
  'cover_url',
  'coverUrl',
  'rawCoverUrl',
  'file_path',
  'filePath',
  'source',
  'source_type',
  'sourceType',
  'video_id',
  'videoId',
  'youtube_id',
  'bpm',
  'genre',
  'year',
  'track_number',
  'play_count',
  'playCount',
  'is_favorite',
  'isFavorite',
  'lyrics',
  'eq_gains',
])

const PLAYBACK_SNAPSHOT_INPUT_KEYS = new Set([
  'device_id',
  'deviceId',
  'device_name',
  'deviceName',
  'track',
  'position_seconds',
  'positionSeconds',
  'position',
  'duration_seconds',
  'durationSeconds',
  'is_playing',
  'isPlaying',
  'volume',
  'shuffle',
  'repeat_mode',
  'repeatMode',
  'updated_at',
  'updatedAt',
  'updated_at_ms',
  'updatedAtMs',
  'queue',
])

const REMOTE_COMMAND_PAYLOAD_KEYS = new Set([
  'track',
  'ids',
  'index',
  'mode',
  'preset',
  'name',
  'band',
  'gain',
  'gains',
  'enabled',
  'duration',
  'seconds',
  'crossfade',
  'value',
  'target_device_id',
  'targetDeviceId',
])

const STREAM_TRACK_INPUT_KEYS = new Set([
  'video_id',
  'videoId',
  'title',
  'artist',
  'duration',
  'thumbnail_url',
  'thumbnailUrl',
])

function pickKeys(obj: Record<string, unknown>, allowed: Set<string>): Record<string, unknown> {
  const out: Record<string, unknown> = {}
  for (const [k, v] of Object.entries(obj)) {
    if (allowed.has(k) && v !== undefined) {
      out[k] = v
    }
  }
  return out
}

function coercePlaybackTrackInput(raw: unknown): unknown {
  if (!raw || typeof raw !== 'object' || Array.isArray(raw)) return raw
  const picked = pickKeys(raw as Record<string, unknown>, PLAYBACK_TRACK_INPUT_KEYS)
  if (typeof picked.duration === 'number' && Number.isFinite(picked.duration)) {
    if (picked.duration_seconds === undefined) {
      picked.duration_seconds = picked.duration
    }
    picked.duration = String(picked.duration)
  }
  return picked
}

function coercePlaybackSnapshotInput(raw: unknown): unknown {
  if (!raw || typeof raw !== 'object' || Array.isArray(raw)) return raw
  const picked = pickKeys(raw as Record<string, unknown>, PLAYBACK_SNAPSHOT_INPUT_KEYS)
  if (picked.track && typeof picked.track === 'object') {
    picked.track = coercePlaybackTrackInput(picked.track)
  }
  if (Array.isArray(picked.queue)) {
    picked.queue = picked.queue.map(coercePlaybackTrackInput)
  }
  return picked
}

function coerceRemoteCommandPayloadInput(raw: unknown): unknown {
  if (typeof raw === 'string') {
    return { preset: raw, name: raw }
  }
  if (!raw || typeof raw !== 'object' || Array.isArray(raw)) return raw
  const picked = pickKeys(raw as Record<string, unknown>, REMOTE_COMMAND_PAYLOAD_KEYS)
  if (picked.track && typeof picked.track === 'object') {
    picked.track = coercePlaybackTrackInput(picked.track)
  }
  return picked
}

function coerceStreamTrackInput(raw: unknown): unknown {
  if (!raw || typeof raw !== 'object' || Array.isArray(raw)) return raw
  const picked = pickKeys(raw as Record<string, unknown>, STREAM_TRACK_INPUT_KEYS)
  if (typeof picked.duration === 'number' && Number.isFinite(picked.duration)) {
    picked.duration = Math.round(picked.duration)
  }
  return picked
}

function indexRoomMembers(rawMembers: unknown): unknown {
  if (!Array.isArray(rawMembers)) return rawMembers
  const map: Record<string, unknown> = {}
  for (const item of rawMembers) {
    if (item && typeof item === 'object') {
      const m = item as Record<string, unknown>
      const id = typeof m.device_id === 'string' ? m.device_id : ''
      if (id) map[id] = item
    }
  }
  return map
}

function normalizeRoomGet(raw: unknown): unknown {
  if (!raw || typeof raw !== 'object') return raw
  const room = raw as Record<string, unknown>
  let changed = false
  let nextMembers = room.members
  if (Array.isArray(room.members)) {
    nextMembers = indexRoomMembers(room.members)
    changed = true
  }
  let nextPlayback = room.playback
  if (nextPlayback && typeof nextPlayback === 'object') {
    const pb = nextPlayback as Record<string, unknown>
    if ('trackId' in pb && !('track_id' in pb)) {
      nextPlayback = {
        ...pb,
        track_id: pb.trackId,
      }
      changed = true
    }
  }
  if (!changed) return raw
  return {
    ...room,
    members: nextMembers,
    playback: nextPlayback,
  }
}

function normalizeRoomResult(raw: unknown): unknown {
  if (!raw || typeof raw !== 'object') return raw
  const next = normalizeRoomGet(raw) as Record<string, unknown>
  if ('room' in next && next.room && typeof next.room === 'object') {
    const normalizedInner = normalizeRoomGet(next.room)
    if (normalizedInner !== next.room) {
      return { ...next, room: normalizedInner }
    }
  }
  return next
}

function unwrapKey(key: string): (raw: unknown) => unknown {
  return (raw: unknown) => {
    if (raw && typeof raw === 'object' && key in raw) {
      return (raw as Record<string, unknown>)[key]
    }
    return raw
  }
}

const OPS_LIST: readonly GapOperationDef[] = [
  // ── Library queries & mutations ─────────────────────────────────────
  {
    cmd: 'get_tracks',
    kind: 'query',
    gqlField: 'getTracks',
    args: [a('id', 'ID'), a('ids', '[ID!]')],
    selection: TRACK_SELECTION,
  },
  {
    cmd: 'search_tracks',
    kind: 'query',
    gqlField: 'searchTracks',
    args: [a('query', 'String', ['query', 'q'])],
    selection: TRACK_SELECTION,
  },
  {
    cmd: 'get_tracks_by_genre',
    kind: 'query',
    gqlField: 'getTracksByGenre',
    args: [a('genre', 'String')],
    selection: TRACK_SELECTION,
  },
  {
    cmd: 'get_genres',
    kind: 'query',
    gqlField: 'getGenres',
    args: [],
  },
  {
    cmd: 'get_albums',
    kind: 'query',
    gqlField: 'getAlbums',
    args: [],
    selection: ALBUM_SELECTION,
  },
  {
    cmd: 'get_album_tracks',
    kind: 'query',
    gqlField: 'getAlbumTracks',
    args: [a('albumId', 'ID', camelAliases('albumId'))],
    selection: TRACK_SELECTION,
  },
  {
    cmd: 'get_artists',
    kind: 'query',
    gqlField: 'getArtists',
    args: [],
    selection: ARTIST_SELECTION,
  },
  {
    cmd: 'get_artist_tracks',
    kind: 'query',
    gqlField: 'getArtistTracks',
    args: [a('artistId', 'ID', camelAliases('artistId'))],
    selection: TRACK_SELECTION,
  },
  {
    cmd: 'get_playlists',
    kind: 'query',
    gqlField: 'getPlaylists',
    args: [a('query', 'String', ['query'])],
    selection: PLAYLIST_SELECTION,
  },
  {
    cmd: 'get_playlist_tracks',
    kind: 'query',
    gqlField: 'getPlaylistTracks',
    args: [a('playlistId', 'ID', camelAliases('playlistId'))],
    selection: TRACK_SELECTION,
  },
  {
    cmd: 'get_favorite_tracks',
    kind: 'query',
    gqlField: 'getFavoriteTracks',
    args: [],
    selection: TRACK_SELECTION,
  },
  {
    cmd: 'get_playback_history',
    kind: 'query',
    gqlField: 'getPlaybackHistory',
    args: [],
    selection: TRACK_SELECTION,
  },
  {
    cmd: 'get_daily_mix',
    kind: 'query',
    gqlField: 'getDailyMix',
    args: [],
    selection: TRACK_SELECTION,
  },
  {
    cmd: 'get_focus_space',
    kind: 'query',
    gqlField: 'getFocusSpace',
    args: [],
    selection: TRACK_SELECTION,
  },
  {
    cmd: 'get_workout_space',
    kind: 'query',
    gqlField: 'getWorkoutSpace',
    args: [],
    selection: TRACK_SELECTION,
  },
  {
    cmd: 'get_relax_space',
    kind: 'query',
    gqlField: 'getRelaxSpace',
    args: [],
    selection: TRACK_SELECTION,
  },
  {
    cmd: 'get_similar_track',
    kind: 'query',
    gqlField: 'getSimilarTrack',
    args: [a('trackId', 'ID', camelAliases('trackId', 'id'))],
    selection: TRACK_SELECTION,
  },
  {
    cmd: 'get_library_folders',
    kind: 'query',
    gqlField: 'getLibraryFolders',
    args: [],
    selection: LIBRARY_FOLDER_SELECTION,
    normalizeResult: normalizeFolders,
  },
  {
    cmd: 'global_search',
    kind: 'query',
    gqlField: 'globalSearch',
    args: [
      a('query', 'String', ['query', 'q']),
      a('source', 'String'),
      a('ytLimit', 'Int', camelAliases('ytLimit')),
    ],
    selection: GLOBAL_SEARCH_SELECTION,
    normalizeResult: normalizeGlobalSearch,
  },
  {
    cmd: 'resolve_stream_matches',
    kind: 'query',
    gqlField: 'resolveStreamMatches',
    args: [a('videoIds', '[ID!]', camelAliases('videoIds'))],
    selection: STREAM_MATCH_SELECTION,
    normalizeResult: normalizeStreamMatches,
  },
  {
    cmd: 'create_playlist',
    kind: 'mutation',
    gqlField: 'createPlaylist',
    args: [
      a('name', 'String'),
      a('description', 'String'),
      a('coverUrl', 'String', camelAliases('coverUrl')),
    ],
    selection: PLAYLIST_SELECTION,
  },
  {
    cmd: 'update_playlist',
    kind: 'mutation',
    gqlField: 'updatePlaylist',
    args: [
      a('id', 'ID', ['id', 'playlistId', 'playlist_id']),
      a('name', 'String'),
      a('description', 'String'),
      a('coverUrl', 'String', camelAliases('coverUrl')),
    ],
  },
  {
    cmd: 'delete_playlist',
    kind: 'mutation',
    gqlField: 'deletePlaylist',
    args: [a('playlistId', 'ID', camelAliases('playlistId', 'id'))],
  },
  {
    cmd: 'add_track_to_playlist',
    kind: 'mutation',
    gqlField: 'addTrackToPlaylist',
    args: [
      a('playlistId', 'ID', camelAliases('playlistId')),
      a('trackId', 'ID', camelAliases('trackId')),
    ],
  },
  {
    cmd: 'add_tracks_to_playlist',
    kind: 'mutation',
    gqlField: 'addTracksToPlaylist',
    args: [
      a('playlistId', 'ID', camelAliases('playlistId')),
      a('trackIds', '[ID!]', camelAliases('trackIds')),
    ],
    selection: ADD_TRACKS_TO_PLAYLIST_SELECTION,
  },
  {
    cmd: 'remove_track_from_playlist',
    kind: 'mutation',
    gqlField: 'removeTrackFromPlaylist',
    args: [
      a('playlistId', 'ID', camelAliases('playlistId')),
      a('position', 'Int'),
    ],
  },
  {
    cmd: 'toggle_favorite',
    kind: 'mutation',
    gqlField: 'toggleFavorite',
    args: [a('trackId', 'ID', camelAliases('trackId', 'id'))],
  },
  {
    cmd: 'increment_play_count',
    kind: 'mutation',
    gqlField: 'incrementPlayCount',
    args: [a('trackId', 'ID', camelAliases('trackId', 'id'))],
  },
  {
    cmd: 'batch_edit_metadata',
    kind: 'mutation',
    gqlField: 'batchEditMetadata',
    args: [
      a('trackIds', '[ID!]', camelAliases('trackIds')),
      a('artist', 'String'),
      a('album', 'String'),
      a('genre', 'String'),
    ],
  },
  {
    cmd: 'save_track_lyrics',
    kind: 'mutation',
    gqlField: 'saveTrackLyrics',
    args: [
      a('trackId', 'ID', camelAliases('trackId')),
      a('title', 'String'),
      a('artist', 'String'),
      a('lrcContent', 'String', camelAliases('lrcContent')),
      a('source', 'String'),
      a('clear', 'Boolean'),
      a('matchedTitle', 'String', camelAliases('matchedTitle')),
      a('matchedArtist', 'String', camelAliases('matchedArtist')),
      a('lrclibId', 'Int', camelAliases('lrclibId')),
    ],
  },
  {
    cmd: 'scan_folder',
    kind: 'mutation',
    gqlField: 'scanFolder',
    args: [a('path', 'String', ['path', 'folderPath', 'folder_path'])],
  },
  {
    cmd: 'import_files',
    kind: 'mutation',
    gqlField: 'importFiles',
    args: [a('filePaths', '[String!]', camelAliases('filePaths'))],
  },
  {
    cmd: 'delete_track',
    kind: 'mutation',
    gqlField: 'deleteTrack',
    args: [
      a('filePath', 'String', camelAliases('filePath')),
      a('id', 'ID', ['id', 'trackId', 'track_id']),
    ],
  },
  {
    cmd: 'fix_metadata',
    kind: 'mutation',
    gqlField: 'fixMetadata',
    args: [
      a('trackId', 'ID', camelAliases('trackId')),
      a('filePath', 'String', camelAliases('filePath')),
      a('title', 'String'),
      a('artist', 'String'),
      a('agentModel', 'String', camelAliases('agentModel')),
      a('apiKey', 'String', camelAliases('apiKey')),
      a('apiBaseUrl', 'String', camelAliases('apiBaseUrl')),
      a('agentSessionId', 'String', camelAliases('agentSessionId')),
    ],
  },
  {
    cmd: 'remove_library_folder',
    kind: 'mutation',
    gqlField: 'removeLibraryFolder',
    args: [a('folderId', 'ID', camelAliases('folderId', 'id'))],
  },

  // ── Audio queries & mutations ───────────────────────────────────────
  {
    cmd: 'get_eq_presets',
    kind: 'query',
    gqlField: 'getEqPresets',
    args: [],
    selection: EQ_PRESET_SELECTION,
  },
  {
    cmd: 'get_cached_track_eq',
    kind: 'query',
    gqlField: 'getCachedTrackEq',
    args: [a('trackId', 'ID', camelAliases('trackId'))],
    selection: CACHED_TRACK_EQ_SELECTION,
    normalizeResult: unwrapKey('bands'),
  },
  {
    cmd: 'save_eq_preset',
    kind: 'mutation',
    gqlField: 'saveEqPreset',
    args: [a('name', 'String'), a('gains', '[Float!]', ['gains', 'bands'])],
  },
  {
    cmd: 'delete_eq_preset',
    kind: 'mutation',
    gqlField: 'deleteEqPreset',
    args: [a('id', 'ID', ['id', 'presetId', 'preset_id'])],
  },
  {
    cmd: 'cache_track_eq',
    kind: 'mutation',
    gqlField: 'cacheTrackEq',
    args: [
      a('trackId', 'ID', camelAliases('trackId')),
      a('bands', '[Float!]', ['bands', 'gains']),
      a('presetName', 'String', camelAliases('presetName')),
      a('source', 'String'),
    ],
  },
  {
    cmd: 'audio_stop',
    kind: 'mutation',
    gqlField: 'audioStop',
    args: [a('channel', 'String')],
  },
  {
    cmd: 'audio_play',
    kind: 'mutation',
    gqlField: 'audioPlay',
    args: [
      a('filePath', 'String', camelAliases('filePath')),
      a('crossfadeDuration', 'Float', camelAliases('crossfadeDuration')),
      a('startOffset', 'Float', camelAliases('startOffset')),
      a('channel', 'String'),
      a('playGen', 'Int', camelAliases('playGen')),
    ],
    selection: AUDIO_PLAY_SELECTION,
  },
  {
    cmd: 'audio_pause',
    kind: 'mutation',
    gqlField: 'audioPause',
    args: [a('channel', 'String')],
  },
  {
    cmd: 'audio_resume',
    kind: 'mutation',
    gqlField: 'audioResume',
    args: [a('channel', 'String')],
  },
  {
    cmd: 'audio_seek',
    kind: 'mutation',
    gqlField: 'audioSeek',
    args: [a('seconds', 'Float'), a('channel', 'String')],
  },
  {
    cmd: 'audio_set_volume',
    kind: 'mutation',
    gqlField: 'audioSetVolume',
    args: [a('value', 'Float'), a('channel', 'String')],
  },
  {
    cmd: 'audio_set_eq_band',
    kind: 'mutation',
    gqlField: 'audioSetEqBand',
    args: [a('index', 'Int'), a('gain', 'Float')],
  },
  {
    cmd: 'audio_switch_source',
    kind: 'mutation',
    gqlField: 'audioSwitchSource',
    args: [
      a('filePath', 'String', camelAliases('filePath')),
      a('offsetSeconds', 'Float', camelAliases('offsetSeconds')),
      a('streamVideoId', 'String', camelAliases('streamVideoId')),
      a('channel', 'String'),
    ],
  },
  {
    cmd: 'fingerprint_stream',
    kind: 'mutation',
    gqlField: 'fingerprintStream',
    args: [a('videoId', 'ID', camelAliases('videoId'))],
  },
  {
    cmd: 'shazam_recognize',
    kind: 'mutation',
    gqlField: 'shazamRecognize',
    args: [a('deviceName', 'String', camelAliases('deviceName'))],
    selection: SHAZAM_MATCH_SELECTION,
  },
  {
    cmd: 'shazam_stop',
    kind: 'mutation',
    gqlField: 'shazamStop',
    args: [],
  },

  // ── Media (T2) queries & mutations ──────────────────────────────────
  {
    cmd: 'search_youtube',
    kind: 'query',
    gqlField: 'searchYoutube',
    args: [a('query', 'String!', ['query'], ''), a('limit', 'Int')],
    selection: YOUTUBE_SEARCH_SELECTION,
  },
  {
    cmd: 'stream_youtube_search',
    kind: 'query',
    gqlField: 'streamYoutubeSearch',
    args: [a('query', 'String!', ['query'], ''), a('limit', 'Int')],
    selection: STREAM_TRACK_SELECTION,
  },
  {
    cmd: 'youtube_mix',
    kind: 'query',
    gqlField: 'youtubeMix',
    args: [
      a('videoId', 'ID', camelAliases('videoId')),
      a('mixId', 'ID', camelAliases('mixId')),
      a('url', 'String'),
      a('limit', 'Int'),
    ],
    selection: YOUTUBE_MIX_SELECTION,
  },
  {
    cmd: 'youtube_playlist',
    kind: 'query',
    gqlField: 'youtubePlaylist',
    args: [
      a('playlistId', 'ID', camelAliases('playlistId')),
      a('url', 'String'),
      a('limit', 'Int'),
    ],
    selection: YOUTUBE_MIX_SELECTION,
  },
  {
    cmd: 'fetch_lyrics',
    kind: 'query',
    gqlField: 'fetchLyrics',
    args: [
      a('title', 'String!', ['title'], ''),
      a('artist', 'String!', ['artist'], ''),
      a('duration', 'Float'),
      a('trackId', 'ID', camelAliases('trackId')),
      a('filePath', 'String', camelAliases('filePath')),
      a('forceRefresh', 'Boolean', camelAliases('forceRefresh')),
      a('lrclibId', 'Int', camelAliases('lrclibId')),
      a('searchQuery', 'String', camelAliases('searchQuery')),
      a('includeWebFallback', 'Boolean', camelAliases('includeWebFallback')),
    ],
    selection: LYRICS_RESULT_SELECTION,
  },
  {
    cmd: 'web_search',
    kind: 'query',
    gqlField: 'webSearch',
    args: [a('query', 'String!', ['query', 'q'], '')],
    selection: WEB_SEARCH_SELECTION,
  },
  {
    cmd: 'image_search',
    kind: 'query',
    gqlField: 'imageSearch',
    args: [a('query', 'String!', ['query', 'q'], '')],
    selection: IMAGE_SEARCH_SELECTION,
  },
  {
    cmd: 'search_headphone_eq',
    kind: 'query',
    gqlField: 'searchHeadphoneEq',
    args: [a('query', 'String!', ['query', 'q'], '')],
    selection: HEADPHONE_EQ_SELECTION,
  },
  {
    cmd: 'insert_stream_track',
    kind: 'mutation',
    gqlField: 'insertStreamTrack',
    args: [
      a('track', 'media_StreamTrackInput', ['track'], undefined, coerceStreamTrackInput),
      a('videoId', 'ID', camelAliases('videoId')),
      a('title', 'String'),
      a('artist', 'String'),
      a('duration', 'Int'),
      a('thumbnailUrl', 'String', camelAliases('thumbnailUrl')),
    ],
    selection: INSERT_STREAM_TRACK_SELECTION,
    normalizeResult: unwrapKey('id'),
  },
  {
    cmd: 'download_youtube',
    kind: 'mutation',
    gqlField: 'downloadYoutube',
    args: [
      a('url', 'String!', ['url'], ''),
      a('agentModel', 'String', camelAliases('agentModel')),
      a('apiKey', 'String', camelAliases('apiKey')),
      a('apiBaseUrl', 'String', camelAliases('apiBaseUrl')),
      a('isPlaylist', 'Boolean', camelAliases('isPlaylist')),
      a('playlistLimit', 'Int', camelAliases('playlistLimit')),
      a('targetPlaylist', 'String', camelAliases('targetPlaylist')),
      a('audioQuality', 'String', camelAliases('audioQuality')),
      a('autoFixMetadata', 'Boolean', camelAliases('autoFixMetadata')),
    ],
    selection: MEDIA_DOWNLOAD_SELECTION,
    normalizeResult: unwrapKey('message'),
  },
  {
    cmd: 'convert_stream_to_download',
    kind: 'mutation',
    gqlField: 'convertStreamToDownload',
    args: [
      a('trackId', 'ID', camelAliases('trackId')),
      a('agentModel', 'String', camelAliases('agentModel')),
      a('apiKey', 'String', camelAliases('apiKey')),
      a('apiBaseUrl', 'String', camelAliases('apiBaseUrl')),
    ],
    selection: MEDIA_DOWNLOAD_SELECTION,
    normalizeResult: unwrapKey('message'),
  },
  {
    cmd: 'align_lyrics_with_ai',
    kind: 'mutation',
    gqlField: 'alignLyricsWithAi',
    args: [
      a('audioPath', 'String', camelAliases('audioPath')),
      a('plainLyrics', 'String', camelAliases('plainLyrics')),
      a('mode', 'String'),
      a('language', 'String'),
    ],
    selection: ALIGN_LYRICS_SELECTION,
    normalizeResult: unwrapKey('lrc'),
  },
  {
    cmd: 'prefetch_stream',
    kind: 'mutation',
    gqlField: 'prefetchStream',
    args: [a('videoId', 'ID', camelAliases('videoId'))],
    selection: PREFETCH_STREAM_SELECTION,
  },

  // ── Librarian queries & mutations ───────────────────────────────────
  {
    cmd: 'get_chat_session',
    kind: 'query',
    gqlField: 'getChatSession',
    args: [
      a('sessionId', 'ID', camelAliases('sessionId')),
      a('deviceId', 'ID', camelAliases('deviceId')),
    ],
    selection: CHAT_MESSAGE_SELECTION,
  },
  {
    cmd: 'list_chat_sessions',
    kind: 'query',
    gqlField: 'listChatSessions',
    args: [a('limit', 'Int'), a('deviceId', 'ID', camelAliases('deviceId'))],
    selection: CHAT_SESSION_SELECTION,
  },
  {
    cmd: 'get_session_trajectory',
    kind: 'query',
    gqlField: 'getSessionTrajectory',
    args: [
      a('sessionId', 'ID', camelAliases('sessionId')),
      a('limit', 'Int'),
      a('deviceId', 'ID', camelAliases('deviceId')),
    ],
    selection: TRAJECTORY_EVENT_SELECTION,
  },
  {
    cmd: 'get_agent_memories',
    kind: 'query',
    gqlField: 'getAgentMemories',
    args: [
      a('query', 'String'),
      a('trackId', 'ID', camelAliases('trackId')),
      a('limit', 'Int'),
    ],
    selection: AGENT_MEMORY_SELECTION,
  },
  {
    cmd: 'analyze_track',
    kind: 'query',
    gqlField: 'analyzeTrack',
    args: [
      a('title', 'String!', ['title'], ''),
      a('artist', 'String!', ['artist'], ''),
      a('model', 'String'),
      a('apiKey', 'String', camelAliases('apiKey')),
      a('apiBaseUrl', 'String', camelAliases('apiBaseUrl')),
      a('trackId', 'ID', camelAliases('trackId')),
      a('filePath', 'String', camelAliases('filePath')),
      a('videoId', 'ID', camelAliases('videoId')),
    ],
    selection: TRACK_ANALYSIS_SELECTION,
    normalizeResult: unwrapKey('analysis'),
  },
  {
    cmd: 'analyze_eq',
    kind: 'query',
    gqlField: 'analyzeEq',
    args: [
      a('title', 'String!', ['title'], ''),
      a('artist', 'String!', ['artist'], ''),
      a('album', 'String'),
      a('genre', 'String'),
      a('model', 'String'),
      a('apiKey', 'String', camelAliases('apiKey')),
      a('apiBaseUrl', 'String', camelAliases('apiBaseUrl')),
      a('trackId', 'ID', camelAliases('trackId')),
      a('autoApply', 'Boolean', camelAliases('autoApply')),
    ],
    selection: EQ_ANALYSIS_SELECTION,
  },
  {
    cmd: 'agent_chat',
    kind: 'mutation',
    gqlField: 'agentChat',
    args: [
      a('sessionId', 'ID', camelAliases('sessionId')),
      a('prompt', 'String', ['prompt', 'message']),
      a('contextJson', 'String', camelAliases('contextJson')),
      a('agentModel', 'String', camelAliases('agentModel')),
      a('apiBaseUrl', 'String', camelAliases('apiBaseUrl')),
      a('apiKey', 'String', camelAliases('apiKey')),
      a('deviceId', 'ID', camelAliases('deviceId')),
      a('roomMemberToken', 'String', camelAliases('roomMemberToken')),
    ],
    selection: AGENT_CHAT_SELECTION,
    normalizeResult: unwrapKey('reply'),
  },
  {
    cmd: 'delete_chat_session',
    kind: 'mutation',
    gqlField: 'deleteChatSession',
    args: [
      a('sessionId', 'ID', camelAliases('sessionId')),
      a('deviceId', 'ID', camelAliases('deviceId')),
    ],
    selection: DELETE_CHAT_SESSION_SELECTION,
  },
  {
    cmd: 'undo_last_agent_action',
    kind: 'mutation',
    gqlField: 'undoLastAgentAction',
    args: [a('entryId', 'Int', camelAliases('entryId'))],
    selection: UNDO_ACTION_SELECTION,
    normalizeResult: unwrapKey('message'),
  },
  {
    cmd: 'save_agent_message',
    kind: 'mutation',
    gqlField: 'saveAgentMessage',
    args: [
      a('sessionId', 'ID', camelAliases('sessionId')),
      a('content', 'String!', ['content'], ''),
      a('deviceId', 'ID', camelAliases('deviceId')),
    ],
    selection: SAVE_AGENT_MESSAGE_SELECTION,
  },
  {
    cmd: 'process_download_followup',
    kind: 'mutation',
    gqlField: 'processDownloadFollowup',
    args: [
      a('sessionId', 'ID', camelAliases('sessionId')),
      a('successTracks', '[String!]', camelAliases('successTracks')),
      a('targetPlaylist', 'String', camelAliases('targetPlaylist')),
      a('url', 'String!', ['url'], ''),
      a('deviceId', 'ID', camelAliases('deviceId')),
    ],
    selection: PROCESS_DOWNLOAD_FOLLOWUP_SELECTION,
    normalizeResult: (raw: unknown) => {
      if (raw && typeof raw === 'object' && 'message' in raw) {
        return (raw as Record<string, unknown>).message ?? null
      }
      return raw
    },
  },
  {
    cmd: 'add_agent_memory',
    kind: 'mutation',
    gqlField: 'addAgentMemory',
    args: [
      a('memoryType', 'String', camelAliases('memoryType', 'type')),
      a('content', 'String!', ['content'], ''),
      a('scope', 'String'),
      a('trackId', 'ID', camelAliases('trackId')),
      a('supersedesId', 'ID', camelAliases('supersedesId')),
    ],
    selection: ADD_AGENT_MEMORY_SELECTION,
  },
  {
    cmd: 'delete_agent_memory',
    kind: 'mutation',
    gqlField: 'deleteAgentMemory',
    args: [a('id', 'ID')],
    selection: DELETE_AGENT_MEMORY_SELECTION,
  },
  {
    cmd: 'clear_agent_memories',
    kind: 'mutation',
    gqlField: 'clearAgentMemories',
    args: [],
    selection: LIBRARIAN_ACK_SELECTION,
  },
  {
    cmd: 'learn_reasoning',
    kind: 'mutation',
    gqlField: 'learnReasoning',
    args: [
      a('problem', 'String!', ['problem'], ''),
      a('solution', 'String!', ['solution'], ''),
      a('scope', 'String'),
      a('supersedesId', 'ID', camelAliases('supersedesId')),
    ],
    selection: LEARN_REASONING_SELECTION,
  },

  // ── Sync queries & mutations ────────────────────────────────────────
  {
    cmd: 'get_playback_state',
    kind: 'query',
    gqlField: 'getPlaybackState',
    args: [],
    selection: PLAYBACK_STATE_SELECTION,
  },
  {
    cmd: 'publish_playback_state',
    kind: 'mutation',
    gqlField: 'publishPlaybackState',
    args: [
      a('snapshot', 'sync_PlaybackSnapshotInput', ['snapshot', 'state'], undefined, coercePlaybackSnapshotInput),
      a('deviceId', 'ID', camelAliases('deviceId')),
      a('deviceName', 'String', camelAliases('deviceName')),
      a('isPlaying', 'Boolean', camelAliases('isPlaying')),
      a('positionSeconds', 'Float', camelAliases('positionSeconds')),
      a('volume', 'Float'),
      a('track', 'sync_PlaybackTrackInput', ['track'], undefined, coercePlaybackTrackInput),
      a('queue', '[sync_PlaybackTrackInput!]', ['queue'], undefined, (q) =>
        Array.isArray(q) ? q.map(coercePlaybackTrackInput) : q,
      ),
      a('shuffle', 'Boolean'),
      a('repeatMode', 'String', camelAliases('repeatMode')),
    ],
    selection: SYNC_ACK_SELECTION,
  },
  {
    cmd: 'send_remote_command',
    kind: 'mutation',
    gqlField: 'sendRemoteCommand',
    args: [
      a('command', 'String!', ['command'], ''),
      a('fromDeviceId', 'ID', camelAliases('fromDeviceId')),
      a('targetDeviceId', 'ID', camelAliases('targetDeviceId')),
      a('value', 'Float'),
      a('payload', 'sync_RemoteCommandPayloadInput', ['payload'], undefined, coerceRemoteCommandPayloadInput),
    ],
    selection: SYNC_ACK_SELECTION,
  },
  {
    cmd: 'client_playback_action',
    kind: 'mutation',
    gqlField: 'clientPlaybackAction',
    args: [
      a('action', 'String!', ['action'], ''),
      a('value', 'Float'),
      a('query', 'String'),
      a('preset', 'String'),
      a('target', 'String'),
      a('band', 'Int'),
      a('gain', 'Float'),
      a('gains', '[Float!]'),
      a('targetDeviceId', 'ID', camelAliases('targetDeviceId')),
      a('deviceId', 'ID', camelAliases('deviceId')),
      a('requesterDeviceId', 'ID', camelAliases('requesterDeviceId')),
    ],
    selection: CLIENT_PLAYBACK_SELECTION,
  },
  {
    cmd: 'client_queue_action',
    kind: 'mutation',
    gqlField: 'clientQueueAction',
    args: [
      a('action', 'String!', ['action'], ''),
      a('trackId', 'ID', camelAliases('trackId')),
      a('trackQuery', 'String', camelAliases('trackQuery')),
      a('tracks', '[String!]'),
      a('trackIds', '[ID!]', camelAliases('trackIds')),
      a('targetDeviceId', 'ID', camelAliases('targetDeviceId')),
      a('deviceId', 'ID', camelAliases('deviceId')),
      a('requesterDeviceId', 'ID', camelAliases('requesterDeviceId')),
    ],
    selection: CLIENT_QUEUE_SELECTION,
  },
  {
    cmd: 'client_navigate_ui',
    kind: 'mutation',
    gqlField: 'clientNavigateUi',
    args: [
      a('tab', 'String!', ['tab'], ''),
      a('targetDeviceId', 'ID', camelAliases('targetDeviceId')),
      a('deviceId', 'ID', camelAliases('deviceId')),
      a('requesterDeviceId', 'ID', camelAliases('requesterDeviceId')),
    ],
    selection: CLIENT_NAVIGATE_SELECTION,
  },
  {
    cmd: 'client_sleep_timer',
    kind: 'mutation',
    gqlField: 'clientSleepTimer',
    args: [
      a('minutes', 'Float!', ['minutes'], 0),
      a('targetDeviceId', 'ID', camelAliases('targetDeviceId')),
      a('deviceId', 'ID', camelAliases('deviceId')),
      a('requesterDeviceId', 'ID', camelAliases('requesterDeviceId')),
    ],
    selection: CLIENT_SLEEP_TIMER_SELECTION,
  },
  {
    cmd: 'client_room_action',
    kind: 'mutation',
    gqlField: 'clientRoomAction',
    args: [
      a('action', 'String!', ['action'], 'join'),
      a('roomId', 'ID', camelAliases('roomId')),
      a('password', 'String', ['password']),
      a('autoPlay', 'Boolean', camelAliases('autoPlay')),
      a('playbackSource', 'String', camelAliases('playbackSource')),
      a('targetDeviceId', 'ID', camelAliases('targetDeviceId')),
      a('deviceId', 'ID', camelAliases('deviceId')),
      a('requesterDeviceId', 'ID', camelAliases('requesterDeviceId')),
    ],
    selection: CLIENT_ROOM_SELECTION,
  },

  // ── Rooms v2 queries & mutations ────────────────────────────────────
  {
    cmd: 'room_list',
    kind: 'query',
    gqlField: 'roomList',
    args: [a('deviceId', 'ID', camelAliases('deviceId'))],
    selection: ROOM_LIST_ENTRY_SELECTION,
  },
  {
    cmd: 'room_get',
    kind: 'query',
    gqlField: 'roomGet',
    args: [
      a('roomId', 'ID', camelAliases('roomId')),
      a('roomName', 'String', camelAliases('roomName')),
    ],
    selection: ROOM_DATA_SELECTION,
    normalizeResult: normalizeRoomGet,
  },
  {
    cmd: 'room_request_list',
    kind: 'query',
    gqlField: 'roomRequestList',
    args: [a('roomId', 'ID', camelAliases('roomId'))],
    selection: ROOM_REQUEST_SELECTION,
  },
  {
    cmd: 'get_room_share_info',
    kind: 'query',
    gqlField: 'getRoomShareInfo',
    args: [],
    selection: ROOM_SHARE_INFO_SELECTION,
  },
  {
    cmd: 'room_create',
    kind: 'mutation',
    gqlField: 'roomCreate',
    args: [
      a('name', 'String!', ['name'], ''),
      a('description', 'String'),
      a('visibility', 'String'),
      a('password', 'String'),
      a('maxMembers', 'Int', camelAliases('maxMembers')),
      a('playbackMode', 'String', camelAliases('playbackMode')),
      a('ownerDeviceId', 'ID', camelAliases('ownerDeviceId')),
      a('ownerName', 'String', camelAliases('ownerName')),
      a('coverUrl', 'String', camelAliases('coverUrl')),
      a('isPinned', 'Boolean', camelAliases('isPinned')),
      a('repeatMode', 'String', camelAliases('repeatMode')),
      a('syncVolume', 'Boolean', camelAliases('syncVolume')),
      a('autoPlayQueue', 'Boolean', camelAliases('autoPlayQueue')),
      a('requestPolicy', 'String', camelAliases('requestPolicy')),
      a('linkedPlaylistId', 'ID', camelAliases('linkedPlaylistId')),
    ],
    selection: ROOM_CREATE_SELECTION,
    normalizeResult: normalizeRoomResult,
  },
  {
    cmd: 'room_update',
    kind: 'mutation',
    gqlField: 'roomUpdate',
    args: [
      a('roomId', 'ID', camelAliases('roomId')),
      a('name', 'String'),
      a('description', 'String'),
      a('visibility', 'String'),
      a('password', 'String'),
      a('maxMembers', 'Int', camelAliases('maxMembers')),
      a('playbackMode', 'String', camelAliases('playbackMode')),
      a('coverUrl', 'String', camelAliases('coverUrl')),
      a('deviceId', 'ID', camelAliases('deviceId')),
      a('memberToken', 'String', camelAliases('memberToken')),
      a('isPinned', 'Boolean', camelAliases('isPinned')),
      a('repeatMode', 'String', camelAliases('repeatMode')),
      a('syncVolume', 'Boolean', camelAliases('syncVolume')),
      a('autoPlayQueue', 'Boolean', camelAliases('autoPlayQueue')),
      a('requestPolicy', 'String', camelAliases('requestPolicy')),
      a('linkedPlaylistId', 'ID', camelAliases('linkedPlaylistId')),
    ],
    selection: ROOM_META_SELECTION,
  },
  {
    cmd: 'room_delete',
    kind: 'mutation',
    gqlField: 'roomDelete',
    args: [
      ...ARGS_ROOM_COMMON,
      a('reason', 'String'),
      a('adminBypass', 'Boolean', camelAliases('adminBypass')),
    ],
    selection: ROOM_DELETE_SELECTION,
  },
  {
    cmd: 'room_join',
    kind: 'mutation',
    gqlField: 'roomJoin',
    args: [
      a('roomId', 'ID', camelAliases('roomId')),
      a('password', 'String'),
      a('deviceName', 'String', camelAliases('deviceName')),
      a('deviceId', 'ID', camelAliases('deviceId')),
      a('creatorToken', 'String', camelAliases('creatorToken')),
      a('adminBypass', 'Boolean', camelAliases('adminBypass')),
    ],
    selection: ROOM_JOIN_SELECTION,
    normalizeResult: normalizeRoomResult,
  },
  {
    cmd: 'room_leave',
    kind: 'mutation',
    gqlField: 'roomLeave',
    args: ARGS_ROOM_COMMON,
    selection: ROOM_ACK_SELECTION,
  },
  {
    cmd: 'room_kick',
    kind: 'mutation',
    gqlField: 'roomKick',
    args: [
      ...ARGS_ROOM_COMMON,
      a('targetDeviceId', 'ID', camelAliases('targetDeviceId')),
    ],
    selection: ROOM_ACK_SELECTION,
  },
  {
    cmd: 'room_set_role',
    kind: 'mutation',
    gqlField: 'roomSetRole',
    args: [
      ...ARGS_ROOM_COMMON,
      a('targetDeviceId', 'ID', camelAliases('targetDeviceId')),
      a('role', 'String!', ['role'], ''),
    ],
    selection: ROOM_ACK_SELECTION,
  },
  {
    cmd: 'room_play',
    kind: 'mutation',
    gqlField: 'roomPlay',
    args: ARGS_ROOM_COMMON,
    selection: ROOM_ACK_SELECTION,
  },
  {
    cmd: 'room_playback_ready',
    kind: 'mutation',
    gqlField: 'roomPlaybackReady',
    args: [
      ...ARGS_ROOM_COMMON,
      a('trackId', 'ID', camelAliases('trackId')),
    ],
    selection: ROOM_PLAYBACK_READY_SELECTION,
  },
  {
    cmd: 'room_pause',
    kind: 'mutation',
    gqlField: 'roomPause',
    args: ARGS_ROOM_COMMON,
    selection: ROOM_ACK_SELECTION,
  },
  {
    cmd: 'room_skip',
    kind: 'mutation',
    gqlField: 'roomSkip',
    args: ARGS_ROOM_COMMON,
    selection: ROOM_ACK_SELECTION,
  },
  {
    cmd: 'room_previous',
    kind: 'mutation',
    gqlField: 'roomPrevious',
    args: ARGS_ROOM_COMMON,
    selection: ROOM_ACK_SELECTION,
  },
  {
    cmd: 'room_seek',
    kind: 'mutation',
    gqlField: 'roomSeek',
    args: [
      ...ARGS_ROOM_COMMON,
      a('seconds', 'Float!', ['seconds'], 0),
    ],
    selection: ROOM_ACK_SELECTION,
  },
  {
    cmd: 'room_set_volume',
    kind: 'mutation',
    gqlField: 'roomSetVolume',
    args: [
      ...ARGS_ROOM_COMMON,
      a('value', 'Float!', ['value'], 80),
    ],
    selection: ROOM_ACK_SELECTION,
  },
  {
    cmd: 'room_set_repeat',
    kind: 'mutation',
    gqlField: 'roomSetRepeat',
    args: [
      ...ARGS_ROOM_COMMON,
      a('repeatMode', 'String', camelAliases('repeatMode')),
    ],
    selection: ROOM_SET_REPEAT_SELECTION,
  },
  {
    cmd: 'room_queue_add',
    kind: 'mutation',
    gqlField: 'roomQueueAdd',
    args: [
      ...ARGS_ROOM_COMMON,
      a('trackId', 'ID', camelAliases('trackId')),
    ],
    selection: ROOM_ACK_SELECTION,
  },
  {
    cmd: 'room_queue_add_batch',
    kind: 'mutation',
    gqlField: 'roomQueueAddBatch',
    args: [
      ...ARGS_ROOM_COMMON,
      a('trackIds', '[ID!]', camelAliases('trackIds')),
      a('deduplicate', 'Boolean', ['deduplicate']),
    ],
    selection: ROOM_QUEUE_ADD_BATCH_SELECTION,
  },
  {
    cmd: 'room_queue_remove',
    kind: 'mutation',
    gqlField: 'roomQueueRemove',
    args: [
      ...ARGS_ROOM_COMMON,
      a('position', 'Int!', ['position'], 0),
    ],
    selection: ROOM_ACK_SELECTION,
  },
  {
    cmd: 'room_queue_reorder',
    kind: 'mutation',
    gqlField: 'roomQueueReorder',
    args: [
      ...ARGS_ROOM_COMMON,
      a('from', 'Int!', ['from'], 0),
      a('to', 'Int!', ['to'], 0),
    ],
    selection: ROOM_ACK_SELECTION,
  },
  {
    cmd: 'room_queue_clear',
    kind: 'mutation',
    gqlField: 'roomQueueClear',
    args: ARGS_ROOM_COMMON,
    selection: ROOM_ACK_SELECTION,
  },
  {
    cmd: 'room_queue_add_playlist',
    kind: 'mutation',
    gqlField: 'roomQueueAddPlaylist',
    args: [
      ...ARGS_ROOM_COMMON,
      a('playlistId', 'ID', camelAliases('playlistId')),
      a('replace', 'Boolean', ['replace']),
      a('deduplicate', 'Boolean', ['deduplicate']),
    ],
    selection: ROOM_QUEUE_ADD_PLAYLIST_SELECTION,
  },
  {
    cmd: 'room_heartbeat',
    kind: 'mutation',
    gqlField: 'roomHeartbeat',
    args: [
      ...ARGS_ROOM_COMMON,
      a('agentSessionId', 'ID', camelAliases('agentSessionId')),
    ],
    selection: ROOM_HEARTBEAT_SELECTION,
  },
  {
    cmd: 'room_transfer_ownership',
    kind: 'mutation',
    gqlField: 'roomTransferOwnership',
    args: [
      ...ARGS_ROOM_COMMON,
      a('targetDeviceId', 'ID', camelAliases('targetDeviceId')),
    ],
    selection: ROOM_ACK_SELECTION,
  },
  {
    cmd: 'room_save_as_playlist',
    kind: 'mutation',
    gqlField: 'roomSaveAsPlaylist',
    args: [
      ...ARGS_ROOM_COMMON,
      a('playlistName', 'String', camelAliases('playlistName')),
    ],
    selection: ROOM_SAVE_PLAYLIST_SELECTION,
  },
  {
    cmd: 'room_request_add',
    kind: 'mutation',
    gqlField: 'roomRequestAdd',
    args: [
      ...ARGS_ROOM_COMMON,
      a('trackId', 'ID', camelAliases('trackId')),
      a('note', 'String'),
    ],
    selection: ROOM_REQUEST_ADD_SELECTION,
  },
  {
    cmd: 'room_request_vote',
    kind: 'mutation',
    gqlField: 'roomRequestVote',
    args: [
      ...ARGS_ROOM_COMMON,
      a('requestId', 'ID', camelAliases('requestId')),
    ],
    selection: ROOM_REQUEST_VOTE_SELECTION,
  },
  {
    cmd: 'room_request_approve',
    kind: 'mutation',
    gqlField: 'roomRequestApprove',
    args: [
      ...ARGS_ROOM_COMMON,
      a('requestId', 'ID', camelAliases('requestId')),
      a('mode', 'String'),
      a('saveToPlaylistId', 'ID', camelAliases('saveToPlaylistId')),
    ],
    selection: ROOM_ACK_SELECTION,
  },
  {
    cmd: 'room_request_reject',
    kind: 'mutation',
    gqlField: 'roomRequestReject',
    args: [
      ...ARGS_ROOM_COMMON,
      a('requestId', 'ID', camelAliases('requestId')),
    ],
    selection: ROOM_ACK_SELECTION,
  },
  {
    cmd: 'room_request_remove',
    kind: 'mutation',
    gqlField: 'roomRequestRemove',
    args: [
      ...ARGS_ROOM_COMMON,
      a('requestId', 'ID', camelAliases('requestId')),
    ],
    selection: ROOM_ACK_SELECTION,
  },
  {
    cmd: 'room_report',
    kind: 'mutation',
    gqlField: 'roomReport',
    args: [
      ...ARGS_ROOM_COMMON,
      a('reason', 'String!', ['reason'], ''),
      a('reporterName', 'String', camelAliases('reporterName', 'deviceName', 'device_name')),
    ],
    selection: ROOM_REPORT_SELECTION,
  },

  // ── System queries & mutations ──────────────────────────────────────
  {
    cmd: 'get_auth_info',
    kind: 'query',
    gqlField: 'getAuthInfo',
    args: [],
    selection: AUTH_INFO_SELECTION,
  },
  {
    cmd: 'get_agent_settings',
    kind: 'query',
    gqlField: 'getAgentSettings',
    args: [],
    selection: AGENT_SETTINGS_SELECTION,
  },
  {
    cmd: 'get_server_info',
    kind: 'query',
    gqlField: 'getServerInfo',
    args: [],
    selection: SERVER_INFO_SELECTION,
  },
  {
    cmd: 'list_paired_devices_cmd',
    kind: 'query',
    gqlField: 'listPairedDevicesCmd',
    args: [],
    selection: PAIRED_DEVICES_SELECTION,
  },
  {
    cmd: 'has_api_key',
    kind: 'query',
    gqlField: 'hasApiKey',
    args: [],
  },
  {
    cmd: 'get_system_one_status',
    kind: 'query',
    gqlField: 'getSystemOneStatus',
    args: [a('probe', 'Boolean', ['probe'])],
    selection: SYSTEM_ONE_STATUS_SELECTION,
  },
  {
    cmd: 'get_pending_deep_link',
    kind: 'query',
    gqlField: 'getPendingDeepLink',
    args: [],
  },
  {
    cmd: 'get_federation_status',
    kind: 'query',
    gqlField: 'getFederationStatus',
    args: [],
    selection: FEDERATION_STATUS_SELECTION,
  },
  {
    cmd: 'set_agent_settings',
    kind: 'mutation',
    gqlField: 'setAgentSettings',
    args: [
      a('agentModel', 'String', camelAliases('agentModel')),
      a('apiBaseUrl', 'String', camelAliases('apiBaseUrl')),
      a('fastAgentModel', 'String', camelAliases('fastAgentModel')),
      a('gapResponseCacheEnabled', 'Boolean', camelAliases('gapResponseCacheEnabled')),
      a('gapLocalIpcEnabled', 'Boolean', camelAliases('gapLocalIpcEnabled')),
      a('gapOfflineLanPqcEnabled', 'Boolean', camelAliases('gapOfflineLanPqcEnabled')),
      a('gapOfflineLanPort', 'Int', camelAliases('gapOfflineLanPort')),
      a('youtubeBrowserCookies', 'Boolean', camelAliases('youtubeBrowserCookies')),
    ],
    selection: AGENT_SETTINGS_SELECTION,
  },
  {
    cmd: 'revoke_paired_device_cmd',
    kind: 'mutation',
    gqlField: 'revokePairedDeviceCmd',
    args: [a('id', 'ID!', ['id', 'deviceId', 'device_id'], '')],
    selection: SYSTEM_ACK_SELECTION,
  },
  {
    cmd: 'open_web_ui',
    kind: 'mutation',
    gqlField: 'openWebUi',
    args: [a('target', 'String', ['target'])],
  },
  {
    cmd: 'set_lan_access',
    kind: 'mutation',
    gqlField: 'setLanAccess',
    args: [a('enabled', 'Boolean!', ['enabled', 'allow'], false)],
  },
  {
    cmd: 'set_guest_access',
    kind: 'mutation',
    gqlField: 'setGuestAccess',
    args: [a('enabled', 'Boolean!', ['enabled', 'allow'], false)],
  },
  {
    cmd: 'rotate_guest_token',
    kind: 'mutation',
    gqlField: 'rotateGuestToken',
    args: [],
  },
  {
    cmd: 'start_pairing_cmd',
    kind: 'mutation',
    gqlField: 'startPairingCmd',
    args: [
      a('permissionLevel', 'String', camelAliases('permissionLevel')),
      a('deviceName', 'String', camelAliases('deviceName')),
    ],
    selection: PAIRING_SESSION_SELECTION,
  },
  {
    cmd: 'set_api_key',
    kind: 'mutation',
    gqlField: 'setApiKey',
    args: [a('key', 'String', ['key', 'apiKey', 'api_key'])],
    selection: SYSTEM_ACK_SELECTION,
  },
  {
    cmd: 'clear_api_key',
    kind: 'mutation',
    gqlField: 'clearApiKey',
    args: [],
    selection: SYSTEM_ACK_SELECTION,
  },
  {
    cmd: 'set_system_one_enabled',
    kind: 'mutation',
    gqlField: 'setSystemOneEnabled',
    args: [
      a('enabled', 'Boolean!', ['enabled'], false),
      a('provider', 'String', ['provider']),
      a('model', 'String', ['model']),
      a('systemOneUrl', 'String', camelAliases('systemOneUrl')),
      a('apiKey', 'String', camelAliases('apiKey')),
      a('clearApiKey', 'Boolean', camelAliases('clearApiKey')),
    ],
  },
  {
    cmd: 'set_mini_player',
    kind: 'mutation',
    gqlField: 'setMiniPlayer',
    args: [
      a('mini', 'Boolean', ['mini', 'enabled']),
      a('enabled', 'Boolean', ['enabled', 'mini']),
    ],
    selection: SYSTEM_ACK_SELECTION,
  },
  {
    cmd: 'update_os_metadata',
    kind: 'mutation',
    gqlField: 'updateOsMetadata',
    args: [
      a('title', 'String!', ['title'], ''),
      a('artist', 'String!', ['artist'], ''),
      a('album', 'String'),
      a('coverUrl', 'String', camelAliases('coverUrl')),
    ],
    selection: SYSTEM_ACK_SELECTION,
  },
  {
    cmd: 'update_os_playback_state',
    kind: 'mutation',
    gqlField: 'updateOsPlaybackState',
    args: [a('playing', 'Boolean', ['playing', 'isPlaying', 'is_playing'])],
    selection: SYSTEM_ACK_SELECTION,
  },
  {
    cmd: 'install_siri_shortcut',
    kind: 'mutation',
    gqlField: 'installSiriShortcut',
    args: [],
  },
  {
    cmd: 'set_federation_inbound_enabled',
    kind: 'mutation',
    gqlField: 'setFederationInboundEnabled',
    args: [a('enabled', 'Boolean!', ['enabled', 'allow'], false)],
    selection: FEDERATION_STATUS_SELECTION,
  },
  {
    cmd: 'rotate_federation_peer_token',
    kind: 'mutation',
    gqlField: 'rotateFederationPeerToken',
    args: [],
    selection: FEDERATION_STATUS_SELECTION,
  },
]

export const GAP_OPERATIONS: Record<string, GapOperationDef> = Object.fromEntries(
  OPS_LIST.map((op) => [op.cmd, op]),
)

export function getGapOperation(cmd: string): GapOperationDef | undefined {
  return GAP_OPERATIONS[cmd]
}
