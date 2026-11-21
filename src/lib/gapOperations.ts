/**
 * Persisted Graph Agent Protocol (GAP 0.1.0-rc.1) operation catalog covering all 131
 * Omni Music domain commands (93 HTTP-exposed + 38 desktop-only) across the 7 native
 * graph connectors (`library`, `audio`, `sync`, `rooms`, `media`, `librarian`, `system`).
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
const GLOBAL_SEARCH_SELECTION = `{ local_tracks ${TRACK_SELECTION} youtube_tracks ${TRACK_SELECTION} }`
const EQ_PRESET_SELECTION = '{ id name gains is_custom }'
const YOUTUBE_SEARCH_SELECTION =
  '{ id title url channel duration_string thumbnail_url view_count }'
const STREAM_TRACK_SELECTION = '{ video_id title artist duration thumbnail_url }'
const CHAT_MESSAGE_SELECTION = '{ id session_id role content created_at metadata_json }'
const CHAT_SESSION_SELECTION = '{ id title updated_at }'
const TRAJECTORY_EVENT_SELECTION =
  '{ id session_id turn_id seq event_type payload_json created_at }'
const AGENT_MEMORY_SELECTION = '{ id type content created_at trackId scope contextNodeId }'
const ROOM_META_FIELDS =
  'id name description visibility has_password owner_device_id owner_name cover_url max_members playback_mode created_at is_pinned repeat_mode sync_volume request_policy creator_device_id linked_playlist_id'
const ROOM_META_SELECTION = `{ ${ROOM_META_FIELDS} }`
const ROOM_LIST_ENTRY_SELECTION = `{ ${ROOM_META_FIELDS} member_count report_count reports }`
const ROOM_REQUEST_SELECTION =
  '{ id room_id track_id requested_by requester_name note upvotes created_at title artist duration cover_url }'
const ROOM_DATA_SELECTION = `{ meta ${ROOM_META_SELECTION} members playback { trackId track ${TRACK_SELECTION} position_seconds is_playing volume queue history } requests ${ROOM_REQUEST_SELECTION} reports }`

function a(
  name: string,
  gqlType: string,
  aliases: readonly string[] = [name],
  requiredDefault?: unknown,
): GapArgSpec {
  return { name, gqlType, aliases, requiredDefault }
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
  if (!('library_tracks' in obj) && 'local_tracks' in obj) {
    return {
      ...obj,
      library_tracks: obj.local_tracks,
    }
  }
  return obj
}

function normalizeRoomGet(raw: unknown): unknown {
  if (!raw || typeof raw !== 'object') return raw
  const room = raw as Record<string, unknown>
  const playback = room.playback
  if (playback && typeof playback === 'object') {
    const pb = playback as Record<string, unknown>
    if ('trackId' in pb && !('track_id' in pb)) {
      return {
        ...room,
        playback: {
          ...pb,
          track_id: pb.trackId,
        },
      }
    }
  }
  return raw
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
    args: [],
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
    args: [],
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
    args: [a('videoId', 'ID', camelAliases('videoId')), a('limit', 'Int')],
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
    ],
  },
  {
    cmd: 'insert_stream_track',
    kind: 'mutation',
    gqlField: 'insertStreamTrack',
    args: [
      a('track', 'JSON'),
      a('videoId', 'ID', camelAliases('videoId')),
      a('title', 'String'),
      a('artist', 'String'),
      a('duration', 'Int'),
      a('thumbnailUrl', 'String', camelAliases('thumbnailUrl')),
    ],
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
    normalizeResult: unwrapKey('message'),
  },
  {
    cmd: 'align_lyrics_with_ai',
    kind: 'mutation',
    gqlField: 'alignLyricsWithAi',
    args: [
      a('audioPath', 'String', camelAliases('audioPath')),
      a('plainLyrics', 'String', camelAliases('plainLyrics')),
    ],
    normalizeResult: unwrapKey('lrc'),
  },
  {
    cmd: 'prefetch_stream',
    kind: 'mutation',
    gqlField: 'prefetchStream',
    args: [a('videoId', 'ID', camelAliases('videoId'))],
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
    ],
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
  },
  {
    cmd: 'undo_last_agent_action',
    kind: 'mutation',
    gqlField: 'undoLastAgentAction',
    args: [a('entryId', 'Int', camelAliases('entryId'))],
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
  },
  {
    cmd: 'delete_agent_memory',
    kind: 'mutation',
    gqlField: 'deleteAgentMemory',
    args: [a('id', 'ID')],
  },
  {
    cmd: 'clear_agent_memories',
    kind: 'mutation',
    gqlField: 'clearAgentMemories',
    args: [],
  },

  // ── Sync queries & mutations ────────────────────────────────────────
  {
    cmd: 'get_playback_state',
    kind: 'query',
    gqlField: 'getPlaybackState',
    args: [],
  },
  {
    cmd: 'publish_playback_state',
    kind: 'mutation',
    gqlField: 'publishPlaybackState',
    args: [
      a('snapshot', 'JSON', ['snapshot', 'state']),
      a('deviceId', 'ID', camelAliases('deviceId')),
      a('deviceName', 'String', camelAliases('deviceName')),
      a('isPlaying', 'Boolean', camelAliases('isPlaying')),
      a('positionSeconds', 'Float', camelAliases('positionSeconds')),
      a('volume', 'Float'),
      a('track', 'JSON'),
      a('queue', '[JSON!]'),
      a('shuffle', 'Boolean'),
      a('repeatMode', 'String', camelAliases('repeatMode')),
    ],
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
      a('payload', 'JSON'),
    ],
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
    args: [a('roomId', 'ID', camelAliases('roomId'))],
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
      a('requestPolicy', 'String', camelAliases('requestPolicy')),
      a('linkedPlaylistId', 'ID', camelAliases('linkedPlaylistId')),
    ],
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
  },
  {
    cmd: 'room_leave',
    kind: 'mutation',
    gqlField: 'roomLeave',
    args: ARGS_ROOM_COMMON,
  },
  {
    cmd: 'room_kick',
    kind: 'mutation',
    gqlField: 'roomKick',
    args: [
      ...ARGS_ROOM_COMMON,
      a('targetDeviceId', 'ID', camelAliases('targetDeviceId')),
    ],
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
  },
  {
    cmd: 'room_play',
    kind: 'mutation',
    gqlField: 'roomPlay',
    args: ARGS_ROOM_COMMON,
  },
  {
    cmd: 'room_playback_ready',
    kind: 'mutation',
    gqlField: 'roomPlaybackReady',
    args: [
      ...ARGS_ROOM_COMMON,
      a('trackId', 'ID', camelAliases('trackId')),
    ],
  },
  {
    cmd: 'room_pause',
    kind: 'mutation',
    gqlField: 'roomPause',
    args: ARGS_ROOM_COMMON,
  },
  {
    cmd: 'room_skip',
    kind: 'mutation',
    gqlField: 'roomSkip',
    args: ARGS_ROOM_COMMON,
  },
  {
    cmd: 'room_previous',
    kind: 'mutation',
    gqlField: 'roomPrevious',
    args: ARGS_ROOM_COMMON,
  },
  {
    cmd: 'room_seek',
    kind: 'mutation',
    gqlField: 'roomSeek',
    args: [
      ...ARGS_ROOM_COMMON,
      a('seconds', 'Float!', ['seconds'], 0),
    ],
  },
  {
    cmd: 'room_set_volume',
    kind: 'mutation',
    gqlField: 'roomSetVolume',
    args: [
      ...ARGS_ROOM_COMMON,
      a('value', 'Float!', ['value'], 80),
    ],
  },
  {
    cmd: 'room_set_repeat',
    kind: 'mutation',
    gqlField: 'roomSetRepeat',
    args: [
      ...ARGS_ROOM_COMMON,
      a('repeatMode', 'String', camelAliases('repeatMode')),
    ],
  },
  {
    cmd: 'room_queue_add',
    kind: 'mutation',
    gqlField: 'roomQueueAdd',
    args: [
      ...ARGS_ROOM_COMMON,
      a('trackId', 'ID', camelAliases('trackId')),
    ],
  },
  {
    cmd: 'room_queue_add_batch',
    kind: 'mutation',
    gqlField: 'roomQueueAddBatch',
    args: [
      ...ARGS_ROOM_COMMON,
      a('trackIds', '[ID!]', camelAliases('trackIds')),
    ],
  },
  {
    cmd: 'room_queue_remove',
    kind: 'mutation',
    gqlField: 'roomQueueRemove',
    args: [
      ...ARGS_ROOM_COMMON,
      a('position', 'Int!', ['position'], 0),
    ],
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
  },
  {
    cmd: 'room_queue_clear',
    kind: 'mutation',
    gqlField: 'roomQueueClear',
    args: ARGS_ROOM_COMMON,
  },
  {
    cmd: 'room_queue_add_playlist',
    kind: 'mutation',
    gqlField: 'roomQueueAddPlaylist',
    args: [
      ...ARGS_ROOM_COMMON,
      a('playlistId', 'ID', camelAliases('playlistId')),
    ],
  },
  {
    cmd: 'room_heartbeat',
    kind: 'mutation',
    gqlField: 'roomHeartbeat',
    args: [
      ...ARGS_ROOM_COMMON,
      a('agentSessionId', 'ID', camelAliases('agentSessionId')),
    ],
  },
  {
    cmd: 'room_transfer_ownership',
    kind: 'mutation',
    gqlField: 'roomTransferOwnership',
    args: [
      ...ARGS_ROOM_COMMON,
      a('targetDeviceId', 'ID', camelAliases('targetDeviceId')),
    ],
  },
  {
    cmd: 'room_save_as_playlist',
    kind: 'mutation',
    gqlField: 'roomSaveAsPlaylist',
    args: [
      ...ARGS_ROOM_COMMON,
      a('playlistName', 'String', camelAliases('playlistName')),
    ],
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
  },
  {
    cmd: 'room_request_vote',
    kind: 'mutation',
    gqlField: 'roomRequestVote',
    args: [
      ...ARGS_ROOM_COMMON,
      a('requestId', 'ID', camelAliases('requestId')),
    ],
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
  },
  {
    cmd: 'room_request_reject',
    kind: 'mutation',
    gqlField: 'roomRequestReject',
    args: [
      ...ARGS_ROOM_COMMON,
      a('requestId', 'ID', camelAliases('requestId')),
    ],
  },
  {
    cmd: 'room_request_remove',
    kind: 'mutation',
    gqlField: 'roomRequestRemove',
    args: [
      ...ARGS_ROOM_COMMON,
      a('requestId', 'ID', camelAliases('requestId')),
    ],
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
  },

  // ── System queries & mutations ──────────────────────────────────────
  {
    cmd: 'get_auth_info',
    kind: 'query',
    gqlField: 'getAuthInfo',
    args: [],
  },
  {
    cmd: 'get_agent_settings',
    kind: 'query',
    gqlField: 'getAgentSettings',
    args: [],
  },
  {
    cmd: 'get_server_info',
    kind: 'query',
    gqlField: 'getServerInfo',
    args: [],
  },
  {
    cmd: 'list_paired_devices_cmd',
    kind: 'query',
    gqlField: 'listPairedDevicesCmd',
    args: [],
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
    args: [],
  },
  {
    cmd: 'get_pending_deep_link',
    kind: 'query',
    gqlField: 'getPendingDeepLink',
    args: [],
  },
  {
    cmd: 'set_agent_settings',
    kind: 'mutation',
    gqlField: 'setAgentSettings',
    args: [
      a('agentModel', 'String', camelAliases('agentModel')),
      a('apiBaseUrl', 'String', camelAliases('apiBaseUrl')),
    ],
  },
  {
    cmd: 'revoke_paired_device_cmd',
    kind: 'mutation',
    gqlField: 'revokePairedDeviceCmd',
    args: [a('id', 'ID!', ['id', 'deviceId', 'device_id'], '')],
  },
  {
    cmd: 'open_web_ui',
    kind: 'mutation',
    gqlField: 'openWebUi',
    args: [],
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
  },
  {
    cmd: 'set_api_key',
    kind: 'mutation',
    gqlField: 'setApiKey',
    args: [a('key', 'String', ['key', 'apiKey', 'api_key'])],
  },
  {
    cmd: 'clear_api_key',
    kind: 'mutation',
    gqlField: 'clearApiKey',
    args: [],
  },
  {
    cmd: 'set_system_one_enabled',
    kind: 'mutation',
    gqlField: 'setSystemOneEnabled',
    args: [a('enabled', 'Boolean!', ['enabled'], false)],
  },
  {
    cmd: 'set_mini_player',
    kind: 'mutation',
    gqlField: 'setMiniPlayer',
    args: [
      a('mini', 'Boolean', ['mini', 'enabled']),
      a('enabled', 'Boolean', ['enabled', 'mini']),
    ],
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
  },
  {
    cmd: 'update_os_playback_state',
    kind: 'mutation',
    gqlField: 'updateOsPlaybackState',
    args: [a('playing', 'Boolean', ['playing', 'isPlaying', 'is_playing'])],
  },
  {
    cmd: 'install_siri_shortcut',
    kind: 'mutation',
    gqlField: 'installSiriShortcut',
    args: [],
  },
]

export const GAP_OPERATIONS: Record<string, GapOperationDef> = Object.fromEntries(
  OPS_LIST.map((op) => [op.cmd, op]),
)

export function getGapOperation(cmd: string): GapOperationDef | undefined {
  return GAP_OPERATIONS[cmd]
}
