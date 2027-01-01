//! `library` GAP Connector (`TrustTier::T0`, `Protocol::Sql`, 36 operations).
//!
//! Includes batched SQL `WHERE ... IN (...)` hydration on `ReadOnlyPool` for nested
//! `Album.tracks`, `Artist.tracks`, `Playlist.tracks`, `Track.lyrics`, and `Track.cachedEq`,
//! cross-branch `foreach` support on `getTracks` (backing `rooms_RoomPlayback.track`),
//! and Cordis 2-Phase `@compensate` hooks backed by `agent_undo_log` and `lofty` tag restoration.

use std::collections::{BTreeMap, HashMap};
use std::path::PathBuf;
use std::sync::Arc;

use gap_core::error::NgcErrorInfo;
use gap_ngc_sdk::connector::{BoxStream, CallScope, Connector, NgcResult};
use gap_proto::ngc::v1::{
    Capabilities, DescribeRequest, DescribeResponse, Event, MetaSummary, MutateRequest,
    MutateResponse, OpKind as ProtoOpKind, Protocol, QueryRequest, QueryResponse, Selection,
    SideEffectHint, SubscribeRequest,
};
use serde_json::{Map as JsonMap, Value, json};
use tauri::Manager;

use crate::connectors::{
    OmniRuntimeHandles, arg_bool, arg_str, arg_string_vec, arg_u32, broadcast_events_stream,
    caller_meta_and_sanitize, default_limits, ex, mutate_dry_run_ok, mutate_ok, ngc_forbidden,
    ngc_from_domain_err, ngc_internal, ngc_invalid, now_unix_ms, ok_foreach_stream,
    ok_object_stream, ok_scalar_list_stream, ok_single_object_stream, op_desc, prost_struct_to_map,
    req_str, selection_has_field, strip_branch, with_op_annotations,
};

const SDL: &str = r#"
type Track {
    id: ID!
    title: String!
    artist: String!
    album: String!
    duration: Int!
    cover_url: String!
    file_path: String!
    is_favorite: Boolean!
    play_count: Int!
    genre: String
    source_type: String!
    video_id: String
    year: Int
    lyrics: TrackLyrics
    cachedEq: [Float!]
}

type TrackLyrics {
    track_id: ID!
    title: String
    artist: String
    lrc_content: String!
    source: String!
    synced_at: Int!
}

type Album {
    id: ID!
    title: String!
    artist_id: ID!
    artist_name: String!
    year: Int
    cover_url: String!
    tracks: [Track!]!
}

type Artist {
    id: ID!
    name: String!
    cover_url: String
    tracks: [Track!]!
}

type Playlist {
    id: ID!
    name: String!
    description: String
    cover_url: String!
    created_at: Int!
    tracks: [Track!]!
}

type LibraryFolder {
    id: ID!
    path: String!
}

type YouTubeCollection {
    id: ID!
    kind: String!
    title: String!
    channel: String!
    url: String!
    thumbnail_url: String!
    seed_video_id: String
    track_count: Int
}

type GlobalSearchResult {
    local_tracks: [Track!]!
    youtube_tracks: [Track!]!
    youtube_collections: [YouTubeCollection!]!
}

type StreamMatchEntry {
    video_id: ID!
    track_id: ID!
}

type StreamMatchResult {
    matches: [StreamMatchEntry!]!
}

type AddTracksToPlaylistResult {
    ok: Boolean!
    playlist_id: ID!
    added_count: Int!
    skipped_count: Int!
    total_count: Int!
}

type LibraryEvent {
    event: String!
    playlist_id: ID
    track_id: ID
    detail: String
    timestamp_ms: Float!
}

type Query {
    getTracks(id: ID, ids: [ID!]): [Track!]!
    searchTracks(query: String): [Track!]!
    getTracksByGenre(genre: String): [Track!]!
    getGenres: [String!]!
    getAlbums: [Album!]!
    getAlbumTracks(albumId: ID, album_id: ID): [Track!]!
    getArtists: [Artist!]!
    getArtistTracks(artistId: ID, artist_id: ID): [Track!]!
    getPlaylists(query: String): [Playlist!]!
    getPlaylistTracks(playlistId: ID, playlist_id: ID): [Track!]!
    getFavoriteTracks: [Track!]!
    getPlaybackHistory: [Track!]!
    getDailyMix: [Track!]!
    getFocusSpace: [Track!]!
    getWorkoutSpace: [Track!]!
    getRelaxSpace: [Track!]!
    getSimilarTrack(trackId: ID, track_id: ID): Track
    getLibraryFolders: [LibraryFolder!]!
    globalSearch(query: String, source: String, ytLimit: Int, yt_limit: Int): GlobalSearchResult!
    resolveStreamMatches(videoIds: [ID!], video_ids: [ID!]): StreamMatchResult!
}

type Subscription {
    libraryUpdated: LibraryEvent!
}

type Mutation {
    createPlaylist(name: String, description: String, coverUrl: String, cover_url: String): Playlist!
    updatePlaylist(id: ID, playlistId: ID, playlist_id: ID, name: String, description: String, coverUrl: String, cover_url: String, compensationToken: String): Boolean!
    deletePlaylist(playlistId: ID, playlist_id: ID, id: ID, compensationToken: String): Boolean!
    addTrackToPlaylist(playlistId: ID, playlist_id: ID, trackId: ID, track_id: ID, compensationToken: String): Boolean!
    addTracksToPlaylist(playlistId: ID, playlist_id: ID, trackIds: [ID!], track_ids: [ID!], compensationToken: String): AddTracksToPlaylistResult!
    removeTrackFromPlaylist(playlistId: ID, playlist_id: ID, position: Int, compensationToken: String): Boolean!
    toggleFavorite(trackId: ID, track_id: ID, compensationToken: String): Boolean!
    incrementPlayCount(trackId: ID, track_id: ID): Boolean!
    batchEditMetadata(trackIds: [ID!], track_ids: [ID!], artist: String, album: String, genre: String, compensationToken: String): Boolean!
    saveTrackLyrics(trackId: ID, track_id: ID, title: String, artist: String, lrcContent: String, lrc_content: String, source: String, clear: Boolean, matchedTitle: String, matched_title: String, matchedArtist: String, matched_artist: String, lrclibId: Int, lrclib_id: Int): Boolean!
    scanFolder(path: String, folderPath: String, folder_path: String): Int!
    importFiles(filePaths: [String!], file_paths: [String!]): Int!
    deleteTrack(filePath: String, file_path: String, id: ID, trackId: ID, track_id: ID): Boolean!
    fixMetadata(trackId: ID, track_id: ID, filePath: String, file_path: String, title: String, artist: String, agentModel: String, agent_model: String, apiKey: String, api_key: String, apiBaseUrl: String, api_base_url: String, agentSessionId: String, agent_session_id: String): String!
    removeLibraryFolder(folderId: ID, folder_id: ID, id: ID): Boolean!
}
"#;

pub fn compensation_map() -> BTreeMap<String, String> {
    let mut map = BTreeMap::new();
    map.insert("createPlaylist".to_owned(), "library.deletePlaylist".to_owned());
    map.insert("updatePlaylist".to_owned(), "library.updatePlaylist".to_owned());
    map.insert(
        "addTrackToPlaylist".to_owned(),
        "library.removeTrackFromPlaylist".to_owned(),
    );
    map.insert(
        "addTracksToPlaylist".to_owned(),
        "library.addTracksToPlaylist".to_owned(),
    );
    map.insert(
        "removeTrackFromPlaylist".to_owned(),
        "library.addTrackToPlaylist".to_owned(),
    );
    map.insert("toggleFavorite".to_owned(), "library.toggleFavorite".to_owned());
    map.insert(
        "batchEditMetadata".to_owned(),
        "library.batchEditMetadata".to_owned(),
    );
    map.insert(
        "scanFolder".to_owned(),
        "library.removeLibraryFolder".to_owned(),
    );
    map.insert(
        "removeLibraryFolder".to_owned(),
        "library.scanFolder".to_owned(),
    );
    map
}

pub struct LibraryConnector {
    handles: Arc<OmniRuntimeHandles>,
}

impl LibraryConnector {
    #[must_use]
    pub fn new(handles: Arc<OmniRuntimeHandles>) -> Self {
        Self { handles }
    }

    async fn resolve_playlist_cover_arg(
        &self,
        raw_cover: &str,
        allow_local_abs_path: bool,
    ) -> Result<String, NgcErrorInfo> {
        let trimmed = raw_cover.trim();
        if trimmed.is_empty() {
            return Ok(String::new());
        }
        if trimmed.starts_with("asset://localhost") {
            return Ok(trimmed.to_owned());
        }
        if trimmed.starts_with("http://") || trimmed.starts_with("https://") {
            let app_data_dir = self.handles.app_data_dir();
            let url_owned = trimmed.to_owned();
            return tokio::task::spawn_blocking(move || {
                crate::commands::playlist::download_and_save_playlist_cover_in_dir(
                    &app_data_dir,
                    &url_owned,
                )
            })
            .await
            .map_err(|e| ngc_internal(format!("join error: {e}")))?
            .map_err(|e| ngc_invalid(format!("invalid or unreachable coverUrl: {e}")));
        }
        if allow_local_abs_path && std::path::Path::new(trimmed).is_absolute() {
            return Ok(trimmed.to_owned());
        }
        Err(ngc_invalid(
            "coverUrl must be a valid https:// image URL or asset:// cover path",
        ))
    }

    fn hydrate_track_values(
        conn: &rusqlite::Connection,
        tracks: &[crate::db::Track],
        want_lyrics: bool,
        want_eq: bool,
    ) -> Result<Vec<Value>, String> {
        let ids: Vec<String> = tracks.iter().map(|t| t.id.clone()).collect();
        let lyrics_map = if want_lyrics && !ids.is_empty() {
            batch_track_lyrics(conn, &ids)?
        } else {
            HashMap::new()
        };
        let eq_map = if want_eq && !ids.is_empty() {
            batch_track_eq(conn, &ids)?
        } else {
            HashMap::new()
        };

        let mut out = Vec::with_capacity(tracks.len());
        for t in tracks {
            let mut val = serde_json::to_value(t).map_err(|e| e.to_string())?;
            if let Some(obj) = val.as_object_mut() {
                if want_lyrics {
                    obj.insert(
                        "lyrics".to_owned(),
                        lyrics_map
                            .get(&t.id)
                            .and_then(|l| serde_json::to_value(l).ok())
                            .unwrap_or(Value::Null),
                    );
                }
                if want_eq {
                    obj.insert(
                        "cachedEq".to_owned(),
                        eq_map
                            .get(&t.id)
                            .map(|b| json!(b))
                            .unwrap_or(Value::Null),
                    );
                }
            }
            out.push(val);
        }
        Ok(out)
    }

    fn hydrate_tracks_opt(
        &self,
        conn: &rusqlite::Connection,
        tracks: &[crate::db::Track],
        sel: Option<&Selection>,
    ) -> Result<Vec<Value>, String> {
        let want_lyrics = selection_has_field(sel, "lyrics");
        let want_eq = selection_has_field(sel, "cachedEq");
        Self::hydrate_track_values(conn, tracks, want_lyrics, want_eq)
    }

    fn record_undo_conn(
        conn: &rusqlite::Connection,
        action_kind: &str,
        description: &str,
        payload: Value,
    ) -> String {
        let sid = crate::db::get_latest_chat_session_id(conn)
            .ok()
            .flatten()
            .unwrap_or_default();
        match crate::db::push_undo_entry(conn, &sid, action_kind, description, &payload.to_string())
        {
            Ok(id) => format!("undo:{id}"),
            Err(_) => String::new(),
        }
    }

    fn maybe_run_undo_token(
        &self,
        args: &JsonMap<String, Value>,
    ) -> Result<Option<String>, NgcErrorInfo> {
        let Some(tok) = arg_str(args, &["compensationToken", "compensation_token"]) else {
            return Ok(None);
        };
        let Some(id_str) = tok.trim().strip_prefix("undo:") else {
            return Ok(None);
        };
        let entry_id = id_str
            .parse::<i64>()
            .map_err(|_| ngc_invalid(format!("invalid compensationToken: {tok}")))?;
        let app_ref = self.handles.app_handle.as_ref();
        let msg = self
            .handles
            .with_db_conn(|conn| {
                crate::agent::undo_entry_by_id_with_emitter(conn, entry_id, app_ref, |ev, val| {
                    self.handles.emit_event(ev, val);
                })
            })
            .map_err(ngc_from_domain_err)?;
        self.handles.emit_event("library-updated", Value::Null);
        self.handles
            .emit_event("metadata_fixed", json!("gap_compensate_undo"));
        Ok(Some(msg))
    }
}

fn build_placeholders(n: usize) -> String {
    (1..=n).map(|i| format!("?{i}")).collect::<Vec<_>>().join(", ")
}

fn batch_tracks_by_ids(
    conn: &rusqlite::Connection,
    ids: &[String],
) -> Result<Vec<crate::db::Track>, String> {
    if ids.is_empty() {
        return Ok(Vec::new());
    }
    let ph = build_placeholders(ids.len());
    let sql = format!(
        "SELECT t.id, t.title, t.duration, al.cover_url as cover_url, t.file_path,
                (SELECT GROUP_CONCAT(a2.name, ', ') FROM track_artists ta2 JOIN artists a2 ON ta2.artist_id = a2.id WHERE ta2.track_id = t.id) AS artist,
                al.title AS album, t.is_favorite, t.play_count, t.genre, t.source_type, t.video_id
         FROM tracks t
         JOIN albums al ON al.id = t.album_id
         JOIN artists a ON a.id = al.artist_id
         WHERE t.id IN ({ph})"
    );
    let mut stmt = conn.prepare(&sql).map_err(|e| e.to_string())?;
    let rows: Result<Vec<_>, _> = stmt
        .query_map(rusqlite::params_from_iter(ids.iter()), crate::db::track_row_mapper)
        .map_err(|e| e.to_string())?
        .collect();
    rows.map_err(|e| e.to_string())
}

fn batch_album_tracks(
    conn: &rusqlite::Connection,
    album_ids: &[String],
) -> Result<HashMap<String, Vec<crate::db::Track>>, String> {
    let mut map: HashMap<String, Vec<crate::db::Track>> = HashMap::new();
    if album_ids.is_empty() {
        return Ok(map);
    }
    let ph = build_placeholders(album_ids.len());
    let sql = format!(
        "SELECT t.album_id, t.id, t.title, t.duration, al.cover_url as cover_url, t.file_path,
                (SELECT GROUP_CONCAT(a2.name, ', ') FROM track_artists ta2 JOIN artists a2 ON ta2.artist_id = a2.id WHERE ta2.track_id = t.id) AS artist,
                al.title AS album, t.is_favorite, t.play_count, t.genre, t.source_type, t.video_id
         FROM tracks t
         JOIN albums al ON al.id = t.album_id
         WHERE t.album_id IN ({ph})
         ORDER BY t.file_path"
    );
    let mut stmt = conn.prepare(&sql).map_err(|e| e.to_string())?;
    let mut rows = stmt
        .query(rusqlite::params_from_iter(album_ids.iter()))
        .map_err(|e| e.to_string())?;
    while let Some(row) = rows.next().map_err(|e| e.to_string())? {
        let album_id: String = row.get(0).map_err(|e| e.to_string())?;
        let track = crate::db::Track {
            id: row.get(1).map_err(|e| e.to_string())?,
            title: row.get(2).map_err(|e| e.to_string())?,
            duration: row.get(3).map_err(|e| e.to_string())?,
            cover_url: row
                .get::<_, Option<String>>(4)
                .map_err(|e| e.to_string())?
                .unwrap_or_default(),
            file_path: row.get(5).map_err(|e| e.to_string())?,
            artist: row
                .get::<_, Option<String>>(6)
                .map_err(|e| e.to_string())?
                .unwrap_or_else(|| "Unknown Artist".to_string()),
            album: row
                .get::<_, Option<String>>(7)
                .map_err(|e| e.to_string())?
                .unwrap_or_else(|| "Unknown Album".to_string()),
            is_favorite: row.get(8).map_err(|e| e.to_string())?,
            play_count: row.get(9).map_err(|e| e.to_string())?,
            genre: row.get(10).map_err(|e| e.to_string())?,
            source_type: row.get(11).map_err(|e| e.to_string())?,
            video_id: row.get(12).map_err(|e| e.to_string())?,
            year: None,
        };
        map.entry(album_id).or_default().push(track);
    }
    Ok(map)
}

fn batch_artist_tracks(
    conn: &rusqlite::Connection,
    artist_ids: &[String],
) -> Result<HashMap<String, Vec<crate::db::Track>>, String> {
    let mut map: HashMap<String, Vec<crate::db::Track>> = HashMap::new();
    if artist_ids.is_empty() {
        return Ok(map);
    }
    let ph = build_placeholders(artist_ids.len());
    let sql = format!(
        "SELECT ta.artist_id, t.id, t.title, t.duration, al.cover_url as cover_url, t.file_path,
                (SELECT GROUP_CONCAT(a2.name, ', ') FROM track_artists ta2 JOIN artists a2 ON ta2.artist_id = a2.id WHERE ta2.track_id = t.id) AS artist,
                al.title AS album, t.is_favorite, t.play_count, t.genre, t.source_type, t.video_id
         FROM tracks t
         JOIN albums al ON al.id = t.album_id
         JOIN track_artists ta ON ta.track_id = t.id
         WHERE ta.artist_id IN ({ph})
         ORDER BY al.title, t.title"
    );
    let mut stmt = conn.prepare(&sql).map_err(|e| e.to_string())?;
    let mut rows = stmt
        .query(rusqlite::params_from_iter(artist_ids.iter()))
        .map_err(|e| e.to_string())?;
    while let Some(row) = rows.next().map_err(|e| e.to_string())? {
        let artist_id: String = row.get(0).map_err(|e| e.to_string())?;
        let track = crate::db::Track {
            id: row.get(1).map_err(|e| e.to_string())?,
            title: row.get(2).map_err(|e| e.to_string())?,
            duration: row.get(3).map_err(|e| e.to_string())?,
            cover_url: row
                .get::<_, Option<String>>(4)
                .map_err(|e| e.to_string())?
                .unwrap_or_default(),
            file_path: row.get(5).map_err(|e| e.to_string())?,
            artist: row
                .get::<_, Option<String>>(6)
                .map_err(|e| e.to_string())?
                .unwrap_or_else(|| "Unknown Artist".to_string()),
            album: row
                .get::<_, Option<String>>(7)
                .map_err(|e| e.to_string())?
                .unwrap_or_else(|| "Unknown Album".to_string()),
            is_favorite: row.get(8).map_err(|e| e.to_string())?,
            play_count: row.get(9).map_err(|e| e.to_string())?,
            genre: row.get(10).map_err(|e| e.to_string())?,
            source_type: row.get(11).map_err(|e| e.to_string())?,
            video_id: row.get(12).map_err(|e| e.to_string())?,
            year: None,
        };
        map.entry(artist_id).or_default().push(track);
    }
    Ok(map)
}

fn batch_playlist_tracks(
    conn: &rusqlite::Connection,
    playlist_ids: &[String],
) -> Result<HashMap<String, Vec<crate::db::Track>>, String> {
    let mut map: HashMap<String, Vec<crate::db::Track>> = HashMap::new();
    if playlist_ids.is_empty() {
        return Ok(map);
    }
    let ph = build_placeholders(playlist_ids.len());
    let sql = format!(
        "SELECT pt.playlist_id, t.id, t.title, t.duration, al.cover_url as cover_url, t.file_path,
                (SELECT GROUP_CONCAT(a2.name, ', ') FROM track_artists ta2 JOIN artists a2 ON ta2.artist_id = a2.id WHERE ta2.track_id = t.id) AS artist,
                al.title AS album, t.is_favorite, t.play_count, t.genre, t.source_type, t.video_id
         FROM playlist_tracks pt
         JOIN tracks t ON t.id = pt.track_id
         JOIN albums al ON al.id = t.album_id
         WHERE pt.playlist_id IN ({ph})
         ORDER BY pt.playlist_id, pt.position ASC"
    );
    let mut stmt = conn.prepare(&sql).map_err(|e| e.to_string())?;
    let mut rows = stmt
        .query(rusqlite::params_from_iter(playlist_ids.iter()))
        .map_err(|e| e.to_string())?;
    while let Some(row) = rows.next().map_err(|e| e.to_string())? {
        let playlist_id: String = row.get(0).map_err(|e| e.to_string())?;
        let track = crate::db::Track {
            id: row.get(1).map_err(|e| e.to_string())?,
            title: row.get(2).map_err(|e| e.to_string())?,
            duration: row.get(3).map_err(|e| e.to_string())?,
            cover_url: row
                .get::<_, Option<String>>(4)
                .map_err(|e| e.to_string())?
                .unwrap_or_default(),
            file_path: row.get(5).map_err(|e| e.to_string())?,
            artist: row
                .get::<_, Option<String>>(6)
                .map_err(|e| e.to_string())?
                .unwrap_or_else(|| "Unknown Artist".to_string()),
            album: row
                .get::<_, Option<String>>(7)
                .map_err(|e| e.to_string())?
                .unwrap_or_else(|| "Unknown Album".to_string()),
            is_favorite: row.get(8).map_err(|e| e.to_string())?,
            play_count: row.get(9).map_err(|e| e.to_string())?,
            genre: row.get(10).map_err(|e| e.to_string())?,
            source_type: row.get(11).map_err(|e| e.to_string())?,
            video_id: row.get(12).map_err(|e| e.to_string())?,
            year: None,
        };
        map.entry(playlist_id).or_default().push(track);
    }
    Ok(map)
}

fn batch_track_lyrics(
    conn: &rusqlite::Connection,
    track_ids: &[String],
) -> Result<HashMap<String, crate::db::TrackLyrics>, String> {
    let mut map = HashMap::new();
    if track_ids.is_empty() {
        return Ok(map);
    }
    let ph = build_placeholders(track_ids.len());
    let sql = format!(
        "SELECT track_id, title, artist, lrc_content, source, synced_at,
                matched_title, matched_artist, lrclib_id, COALESCE(matcher_version, 1)
         FROM track_lyrics WHERE track_id IN ({ph})"
    );
    let mut stmt = conn.prepare(&sql).map_err(|e| e.to_string())?;
    let mut rows = stmt
        .query(rusqlite::params_from_iter(track_ids.iter()))
        .map_err(|e| e.to_string())?;
    while let Some(row) = rows.next().map_err(|e| e.to_string())? {
        let tid: String = row.get(0).map_err(|e| e.to_string())?;
        map.insert(
            tid.clone(),
            crate::db::TrackLyrics {
                track_id: tid,
                title: row.get(1).map_err(|e| e.to_string())?,
                artist: row.get(2).map_err(|e| e.to_string())?,
                lrc_content: row.get(3).map_err(|e| e.to_string())?,
                source: row.get(4).map_err(|e| e.to_string())?,
                synced_at: row.get(5).map_err(|e| e.to_string())?,
                matched_title: row.get(6).map_err(|e| e.to_string())?,
                matched_artist: row.get(7).map_err(|e| e.to_string())?,
                lrclib_id: row.get(8).map_err(|e| e.to_string())?,
                matcher_version: row.get(9).map_err(|e| e.to_string())?,
            },
        );
    }
    Ok(map)
}

fn batch_track_eq(
    conn: &rusqlite::Connection,
    track_ids: &[String],
) -> Result<HashMap<String, Vec<f32>>, String> {
    let mut map = HashMap::new();
    if track_ids.is_empty() {
        return Ok(map);
    }
    let ph = build_placeholders(track_ids.len());
    let sql = format!("SELECT track_id, bands FROM track_eq_cache WHERE track_id IN ({ph})");
    let mut stmt = conn.prepare(&sql).map_err(|e| e.to_string())?;
    let mut rows = stmt
        .query(rusqlite::params_from_iter(track_ids.iter()))
        .map_err(|e| e.to_string())?;
    while let Some(row) = rows.next().map_err(|e| e.to_string())? {
        let tid: String = row.get(0).map_err(|e| e.to_string())?;
        let raw: String = row.get(1).map_err(|e| e.to_string())?;
        if let Ok(bands) = serde_json::from_str::<Vec<f32>>(&raw) {
            map.insert(tid, bands);
        }
    }
    Ok(map)
}

impl Connector for LibraryConnector {
    async fn describe(
        &self,
        _request: DescribeRequest,
        _scope: CallScope,
    ) -> NgcResult<DescribeResponse> {
        let operations = vec![
            op_desc("getTracks", ProtoOpKind::Query, SideEffectHint::SeNone, "List all music tracks or batch lookup by IDs.", vec![
                ex("list all songs tracks in library", "{ getTracks { id title artist album } }"),
                ex("lấy danh sách tất cả bài hát thư viện nhạc", "{ getTracks { id title artist } }"),
                ex("获取所有曲目音乐库", "{ getTracks { id title artist } }"),
            ], "", false, vec!["id"]),
            op_desc("searchTracks", ProtoOpKind::Query, SideEffectHint::SeNone, "Search local tracks by title, artist, or album.", vec![
                ex("search songs in library find track", "{ searchTracks(query: \"love\") { id title artist } }"),
                ex("tìm kiếm bài hát trong thư viện", "{ searchTracks(query: \"love\") { id title artist } }"),
                ex("搜索本地歌曲曲目", "{ searchTracks(query: \"love\") { id title artist } }"),
            ], "", false, vec!["id"]),
            op_desc("getTracksByGenre", ProtoOpKind::Query, SideEffectHint::SeNone, "Filter library tracks by musical genre.", vec![
                ex("get tracks by genre music", "{ getTracksByGenre(genre: \"Jazz\") { id title artist } }"),
                ex("lọc bài hát theo thể loại nhạc", "{ getTracksByGenre(genre: \"Jazz\") { id title artist } }"),
                ex("按流派筛选歌曲", "{ getTracksByGenre(genre: \"Jazz\") { id title artist } }"),
            ], "", false, vec!["id"]),
            op_desc("getGenres", ProtoOpKind::Query, SideEffectHint::SeNone, "List all distinct musical genres in the library.", vec![
                ex("list music genres categories", "{ getGenres }"),
                ex("danh sách thể loại nhạc", "{ getGenres }"),
                ex("获取音乐流派列表", "{ getGenres }"),
            ], "", false, vec![]),
            op_desc("getAlbums", ProtoOpKind::Query, SideEffectHint::SeNone, "List all albums in the library with optional batched tracks.", vec![
                ex("list all albums records", "{ getAlbums { id title artist_name } }"),
                ex("xem danh sách album nhạc", "{ getAlbums { id title artist_name } }"),
                ex("获取所有专辑列表", "{ getAlbums { id title artist_name } }"),
            ], "", false, vec!["id"]),
            op_desc("getAlbumTracks", ProtoOpKind::Query, SideEffectHint::SeNone, "Get all tracks belonging to a specific album.", vec![
                ex("get songs in album", "{ getAlbumTracks(albumId: \"a1\") { id title } }"),
                ex("lấy các bài hát trong album", "{ getAlbumTracks(albumId: \"a1\") { id title } }"),
                ex("获取专辑曲目", "{ getAlbumTracks(albumId: \"a1\") { id title } }"),
            ], "", false, vec!["id"]),
            op_desc("getArtists", ProtoOpKind::Query, SideEffectHint::SeNone, "List all artists with optional batched tracks.", vec![
                ex("list all artists musicians singers", "{ getArtists { id name } }"),
                ex("danh sách ca sĩ nghệ sĩ", "{ getArtists { id name } }"),
                ex("获取所有歌手艺术家", "{ getArtists { id name } }"),
            ], "", false, vec!["id"]),
            op_desc("getArtistTracks", ProtoOpKind::Query, SideEffectHint::SeNone, "Get all tracks performed by a specific artist.", vec![
                ex("get songs by artist", "{ getArtistTracks(artistId: \"ar1\") { id title } }"),
                ex("lấy bài hát của nghệ sĩ ca sĩ", "{ getArtistTracks(artistId: \"ar1\") { id title } }"),
                ex("获取歌手的曲目", "{ getArtistTracks(artistId: \"ar1\") { id title } }"),
            ], "", false, vec!["id"]),
            op_desc("getPlaylists", ProtoOpKind::Query, SideEffectHint::SeNone, "List or search user playlists by name/description (case-insensitive `query` filter) with optional batched tracks.", vec![
                ex("list all playlists", "{ getPlaylists { id name } }"),
                ex("search find playlist by name", "{ getPlaylists(query: \"chill\") { id name } }"),
                ex("tìm kiểm tra playlist danh sách phát theo tên", "{ getPlaylists(query: \"chill\") { id name } }"),
                ex("搜索查找播放列表歌单", "{ getPlaylists(query: \"chill\") { id name } }"),
            ], "", false, vec!["id"]),
            op_desc("getPlaylistTracks", ProtoOpKind::Query, SideEffectHint::SeNone, "Get ordered tracks inside a playlist.", vec![
                ex("get songs inside playlist", "{ getPlaylistTracks(playlistId: \"p1\") { id title } }"),
                ex("xem bài hát trong playlist danh sách phát", "{ getPlaylistTracks(playlistId: \"p1\") { id title } }"),
                ex("获取歌单里的歌曲", "{ getPlaylistTracks(playlistId: \"p1\") { id title } }"),
            ], "", false, vec!["id"]),
            op_desc("getFavoriteTracks", ProtoOpKind::Query, SideEffectHint::SeNone, "Get all liked favorite tracks.", vec![
                ex("get favorite liked songs", "{ getFavoriteTracks { id title artist } }"),
                ex("danh sách bài hát yêu thích đã tim", "{ getFavoriteTracks { id title artist } }"),
                ex("获取我喜欢的收藏歌曲", "{ getFavoriteTracks { id title artist } }"),
            ], "", false, vec!["id"]),
            op_desc("getPlaybackHistory", ProtoOpKind::Query, SideEffectHint::SeNone, "Get recently played track history.", vec![
                ex("get recent playback listening history", "{ getPlaybackHistory { id title artist } }"),
                ex("lịch sử nghe nhạc gần đây", "{ getPlaybackHistory { id title artist } }"),
                ex("获取最近播放历史记录", "{ getPlaybackHistory { id title artist } }"),
            ], "", false, vec!["id"]),
            op_desc("getDailyMix", ProtoOpKind::Query, SideEffectHint::SeNone, "Get AI curated daily mix recommendations.", vec![
                ex("get daily mix recommendations", "{ getDailyMix { id title artist } }"),
                ex("gợi ý nhạc daily mix hôm nay", "{ getDailyMix { id title artist } }"),
                ex("获取每日推荐混音", "{ getDailyMix { id title artist } }"),
            ], "", false, vec!["id"]),
            op_desc("getFocusSpace", ProtoOpKind::Query, SideEffectHint::SeNone, "Get Focus AI Space tracks for deep work.", vec![
                ex("get focus space concentration music", "{ getFocusSpace { id title artist } }"),
                ex("nhạc tập trung làm việc học bài focus", "{ getFocusSpace { id title artist } }"),
                ex("获取专注工作空间音乐", "{ getFocusSpace { id title artist } }"),
            ], "", false, vec!["id"]),
            op_desc("getWorkoutSpace", ProtoOpKind::Query, SideEffectHint::SeNone, "Get high-energy Workout AI Space tracks.", vec![
                ex("get workout gym energetic music", "{ getWorkoutSpace { id title artist } }"),
                ex("nhạc tập gym thể dục sôi động workout", "{ getWorkoutSpace { id title artist } }"),
                ex("获取健身运动活力音乐", "{ getWorkoutSpace { id title artist } }"),
            ], "", false, vec!["id"]),
            op_desc("getRelaxSpace", ProtoOpKind::Query, SideEffectHint::SeNone, "Get calm Relax AI Space tracks.", vec![
                ex("get relax chill calm music", "{ getRelaxSpace { id title artist } }"),
                ex("nhạc thư giãn nhẹ nhàng chill relax", "{ getRelaxSpace { id title artist } }"),
                ex("获取放松舒缓空间音乐", "{ getRelaxSpace { id title artist } }"),
            ], "", false, vec!["id"]),
            op_desc("getSimilarTrack", ProtoOpKind::Query, SideEffectHint::SeNone, "Find a similar local track for autoplay.", vec![
                ex("find similar song radio", "{ getSimilarTrack(trackId: \"t1\") { id title } }"),
                ex("tìm bài hát tương tự gợi ý tiếp theo", "{ getSimilarTrack(trackId: \"t1\") { id title } }"),
                ex("查找相似推荐歌曲", "{ getSimilarTrack(trackId: \"t1\") { id title } }"),
            ], "", false, vec!["id"]),
            op_desc("getLibraryFolders", ProtoOpKind::Query, SideEffectHint::SeNone, "List watched local music library folders.", vec![
                ex("list library music folders", "{ getLibraryFolders { id path } }"),
                ex("xem danh sách thư mục nhạc", "{ getLibraryFolders { id path } }"),
                ex("查看本地音乐文件夹列表", "{ getLibraryFolders { id path } }"),
            ], "", false, vec!["id"]),
            with_op_annotations(
                op_desc("globalSearch", ProtoOpKind::Query, SideEffectHint::SeNone, "Combined local library and YouTube search. Supported source values: all, library, local, youtube, both.", vec![
                    ex("global search local and youtube music", "{ globalSearch(query: \"chill\", source: \"all\") { local_tracks { id title } } }"),
                    ex("tìm kiếm toàn bộ thư viện và youtube", "{ globalSearch(query: \"chill\", source: \"all\") { local_tracks { id title } } }"),
                    ex("全局搜索本地与YouTube音乐", "{ globalSearch(query: \"chill\", source: \"all\") { local_tracks { id title } } }"),
                ], "", false, vec![]),
                &[("valid_values.source", "all,library,local,youtube,both")],
            ),
            op_desc("resolveStreamMatches", ProtoOpKind::Query, SideEffectHint::SeNone, "Desktop-only cached fingerprint match lookup from video IDs to local track IDs.", vec![
                ex("resolve youtube stream matches local files", "{ resolveStreamMatches(videoIds: [\"abc\"]) { matches { video_id track_id } } }"),
                ex("đối chiếu video stream với file nhạc cục bộ", "{ resolveStreamMatches(videoIds: [\"abc\"]) { matches { video_id track_id } } }"),
                ex("解析在线视频与本地曲目匹配", "{ resolveStreamMatches(videoIds: [\"abc\"]) { matches { video_id track_id } } }"),
            ], "", false, vec![]),
            op_desc("libraryUpdated", ProtoOpKind::Subscription, SideEffectHint::SeNone, "Stream real-time local library, playlist, favorites, and metadata update events.", vec![
                ex("subscribe to library updates", "subscription { libraryUpdated { event playlist_id track_id detail timestamp_ms } }"),
                ex("theo dõi cập nhật thư viện nhạc theo thời gian thực", "subscription { libraryUpdated { event playlist_id track_id detail timestamp_ms } }"),
                ex("订阅本地音乐库实时更新事件", "subscription { libraryUpdated { event playlist_id track_id detail timestamp_ms } }"),
            ], "", false, vec![]),
            op_desc("createPlaylist", ProtoOpKind::Mutation, SideEffectHint::SeReversible, "Create a new playlist with undo compensation.", vec![
                ex("create new playlist", "mutation { createPlaylist(name: \"Chill\") { id name } }"),
                ex("tạo playlist danh sách phát mới", "mutation { createPlaylist(name: \"Chill\") { id name } }"),
                ex("创建新播放列表歌单", "mutation { createPlaylist(name: \"Chill\") { id name } }"),
            ], "library.deletePlaylist", true, vec!["id"]),
            op_desc("updatePlaylist", ProtoOpKind::Mutation, SideEffectHint::SeReversible, "Update playlist name, description, or cover URL (omitted fields are preserved; returns Boolean!).", vec![
                ex("rename update playlist details", "mutation { updatePlaylist(id: \"p1\", name: \"Night\") }"),
                ex("update playlist cover artwork URL", "mutation { updatePlaylist(id: \"p1\", coverUrl: \"https://example.com/cover.jpg\") }"),
                ex("đổi tên cập nhật thông tin hoặc ảnh bìa playlist", "mutation { updatePlaylist(id: \"p1\", name: \"Night\") }"),
                ex("更新重命名播放列表或封面", "mutation { updatePlaylist(id: \"p1\", name: \"Night\") }"),
            ], "library.updatePlaylist", true, vec![]),
            op_desc("deletePlaylist", ProtoOpKind::Mutation, SideEffectHint::SeIrreversible, "Delete a playlist permanently or compensate creation.", vec![
                ex("delete remove playlist", "mutation { deletePlaylist(playlistId: \"p1\") }"),
                ex("xoá bỏ playlist danh sách phát", "mutation { deletePlaylist(playlistId: \"p1\") }"),
                ex("删除播放列表歌单", "mutation { deletePlaylist(playlistId: \"p1\") }"),
            ], "", true, vec![]),
            op_desc("addTrackToPlaylist", ProtoOpKind::Mutation, SideEffectHint::SeReversible, "Add a track to a playlist.", vec![
                ex("add song track to playlist", "mutation { addTrackToPlaylist(playlistId: \"p1\", trackId: \"t1\") }"),
                ex("thêm bài hát vào playlist", "mutation { addTrackToPlaylist(playlistId: \"p1\", trackId: \"t1\") }"),
                ex("添加歌曲到歌单", "mutation { addTrackToPlaylist(playlistId: \"p1\", trackId: \"t1\") }"),
            ], "library.removeTrackFromPlaylist", true, vec![]),
            op_desc("addTracksToPlaylist", ProtoOpKind::Mutation, SideEffectHint::SeReversible, "Add multiple tracks to a playlist in a single atomic transaction, deduplicating existing entries with one batch undo token.", vec![
                ex("add multiple tracks songs batch to playlist", "mutation { addTracksToPlaylist(playlistId: \"p1\", trackIds: [\"t1\", \"t2\"]) { ok playlist_id added_count skipped_count total_count } }"),
                ex("thêm nhiều bài hát hàng loạt vào playlist", "mutation { addTracksToPlaylist(playlistId: \"p1\", trackIds: [\"t1\", \"t2\"]) { ok added_count skipped_count total_count } }"),
                ex("批量添加多首歌曲到歌单", "mutation { addTracksToPlaylist(playlistId: \"p1\", trackIds: [\"t1\", \"t2\"]) { ok added_count skipped_count total_count } }"),
            ], "library.addTracksToPlaylist", true, vec![]),
            op_desc("removeTrackFromPlaylist", ProtoOpKind::Mutation, SideEffectHint::SeReversible, "Remove a track from a playlist by position.", vec![
                ex("remove track from playlist", "mutation { removeTrackFromPlaylist(playlistId: \"p1\", position: 0) }"),
                ex("xoá bài hát khỏi playlist", "mutation { removeTrackFromPlaylist(playlistId: \"p1\", position: 0) }"),
                ex("从播放列表移除歌曲", "mutation { removeTrackFromPlaylist(playlistId: \"p1\", position: 0) }"),
            ], "library.addTrackToPlaylist", true, vec![]),
            op_desc("toggleFavorite", ProtoOpKind::Mutation, SideEffectHint::SeReversible, "Toggle favorite heart status for a track.", vec![
                ex("like heart favorite toggle track", "mutation { toggleFavorite(trackId: \"t1\") }"),
                ex("thích bỏ thích thả tim bài hát yêu thích", "mutation { toggleFavorite(trackId: \"t1\") }"),
                ex("切换歌曲喜欢收藏状态", "mutation { toggleFavorite(trackId: \"t1\") }"),
            ], "library.toggleFavorite", true, vec![]),
            op_desc("incrementPlayCount", ProtoOpKind::Mutation, SideEffectHint::SeNone, "Increment play count counter for a track.", vec![
                ex("record play count", "mutation { incrementPlayCount(trackId: \"t1\") }"),
                ex("tăng lượt nghe bài hát", "mutation { incrementPlayCount(trackId: \"t1\") }"),
                ex("增加歌曲播放次数", "mutation { incrementPlayCount(trackId: \"t1\") }"),
            ], "", true, vec![]),
            op_desc("batchEditMetadata", ProtoOpKind::Mutation, SideEffectHint::SeReversible, "Batch edit artist, album, or genre ID3 tags via lofty with Cordis undo.", vec![
                ex("batch edit track metadata tags", "mutation { batchEditMetadata(trackIds: [\"t1\"], artist: \"New Artist\") }"),
                ex("sửa metadata hàng loạt nghệ sĩ album thể loại", "mutation { batchEditMetadata(trackIds: [\"t1\"], artist: \"New Artist\") }"),
                ex("批量编辑歌曲标签元数据", "mutation { batchEditMetadata(trackIds: [\"t1\"], artist: \"New Artist\") }"),
            ], "library.batchEditMetadata", true, vec![]),
            op_desc("saveTrackLyrics", ProtoOpKind::Mutation, SideEffectHint::SeNone, "Save or override LRC/plain lyrics for a track.", vec![
                ex("save track lyrics lrc", "mutation { saveTrackLyrics(trackId: \"t1\", lrcContent: \"[00:01.00]Hello\") }"),
                ex("lưu lời bài hát lyrics", "mutation { saveTrackLyrics(trackId: \"t1\", lrcContent: \"[00:01.00]Hello\") }"),
                ex("保存歌曲歌词", "mutation { saveTrackLyrics(trackId: \"t1\", lrcContent: \"[00:01.00]Hello\") }"),
            ], "", true, vec![]),
            op_desc("scanFolder", ProtoOpKind::Mutation, SideEffectHint::SeReversible, "Desktop-only scan of a local folder into the music library.", vec![
                ex("scan folder import music library", "mutation { scanFolder }"),
                ex("quét thư mục thêm nhạc vào thư viện", "mutation { scanFolder }"),
                ex("扫描本地文件夹导入音乐", "mutation { scanFolder }"),
            ], "library.removeLibraryFolder", true, vec![]),
            op_desc("importFiles", ProtoOpKind::Mutation, SideEffectHint::SeNone, "Desktop-only import audio files into the watched library folder.", vec![
                ex("import audio files into library", "mutation { importFiles(filePaths: [\"/tmp/a.mp3\"]) }"),
                ex("nhập file nhạc vào thư viện", "mutation { importFiles(filePaths: [\"/tmp/a.mp3\"]) }"),
                ex("导入本地音频文件到音乐库", "mutation { importFiles(filePaths: [\"/tmp/a.mp3\"]) }"),
            ], "", true, vec![]),
            op_desc("deleteTrack", ProtoOpKind::Mutation, SideEffectHint::SeIrreversible, "Desktop-only delete track file from disk and database.", vec![
                ex("delete track permanently from disk", "mutation { deleteTrack(filePath: \"/music/a.mp3\") }"),
                ex("xoá vĩnh viễn bài hát khỏi ổ đĩa", "mutation { deleteTrack(filePath: \"/music/a.mp3\") }"),
                ex("从磁盘永久删除歌曲文件", "mutation { deleteTrack(filePath: \"/music/a.mp3\") }"),
            ], "", true, vec![]),
            op_desc("fixMetadata", ProtoOpKind::Mutation, SideEffectHint::SeNone, "Desktop-only AI/MusicBrainz track tag repair and artwork fix.", vec![
                ex("fix repair audio metadata tags cover", "mutation { fixMetadata(trackId: \"t1\", filePath: \"/music/a.mp3\", title: \"T\", artist: \"A\") }"),
                ex("sửa thông tin thẻ nhạc tự động bìa đĩa", "mutation { fixMetadata(trackId: \"t1\", filePath: \"/music/a.mp3\", title: \"T\", artist: \"A\") }"),
                ex("自动修复歌曲标签与封面", "mutation { fixMetadata(trackId: \"t1\", filePath: \"/music/a.mp3\", title: \"T\", artist: \"A\") }"),
            ], "", true, vec![]),
            op_desc("removeLibraryFolder", ProtoOpKind::Mutation, SideEffectHint::SeReversible, "Desktop-only remove watched folder from library configuration.", vec![
                ex("remove library watched folder", "mutation { removeLibraryFolder(folderId: \"f1\") }"),
                ex("gỡ bỏ thư mục nhạc đã theo dõi", "mutation { removeLibraryFolder(folderId: \"f1\") }"),
                ex("移除监听的本地音乐文件夹", "mutation { removeLibraryFolder(folderId: \"f1\") }"),
            ], "library.scanFolder", true, vec![]),
        ];

        Ok(DescribeResponse {
            not_modified: false,
            description: Some(gap_proto::ngc::v1::ConnectorDescription {
                connector_id: "omni-music-library".to_owned(),
                connector_version: "0.1.0".to_owned(),
                ngc_version: "gap/0.1".to_owned(),
                protocol: Protocol::Sql as i32,
                spec_hash: "library-v1".to_owned(),
                capabilities: Some(Capabilities {
                    foreach_batch: true,
                    dry_run: true,
                    idempotency: true,
                    subscribe: true,
                    ..Capabilities::default()
                }),
                limits: Some(default_limits()),
                schema_sdl: crate::connectors::inject_compensate_directives(SDL, &operations),
                operations,
                meta: Some(MetaSummary {
                    node_categories: vec![
                        "Track".to_owned(),
                        "Album".to_owned(),
                        "Artist".to_owned(),
                        "Playlist".to_owned(),
                    ],
                    edge_predicates: vec![
                        "Album->tracks".to_owned(),
                        "Artist->tracks".to_owned(),
                        "Playlist->tracks".to_owned(),
                        "Track->lyrics".to_owned(),
                    ],
                    synopsis_hint: "Local music catalog, playlists, spaces, and audio tags".to_owned(),
                }),
                auth: None,
            }),
        })
    }

    async fn query(
        &self,
        request: QueryRequest,
        _scope: CallScope,
    ) -> NgcResult<BoxStream<QueryResponse>> {
        let mut args = prost_struct_to_map(request.arguments.as_ref());
        let caller = caller_meta_and_sanitize(&mut args)?;
        let op = strip_branch(&request.operation, "library");
        let sel = request.selection.as_ref();

        match op {
            "getTracks" => {
                if !request.foreach.is_empty() {
                    let mut requested_keys = Vec::with_capacity(request.foreach.len());
                    for vs in &request.foreach {
                        let m = prost_struct_to_map(vs.values.as_ref());
                        let key = arg_str(&m, &["id", "trackId", "track_id"]).unwrap_or_default();
                        requested_keys.push((vs.index, key));
                    }
                    let unique_ids: Vec<String> = requested_keys
                        .iter()
                        .map(|(_, k)| k.clone())
                        .filter(|k| !k.is_empty())
                        .collect();
                    let hydrated = self
                        .handles
                        .with_db_reader(|conn| {
                            let tracks = batch_tracks_by_ids(conn, &unique_ids)?;
                            self.hydrate_tracks_opt(conn, &tracks, sel)
                        })
                        .map_err(ngc_internal)?;
                    let by_id: HashMap<String, Value> = hydrated
                        .into_iter()
                        .filter_map(|v| {
                            let id = v.get("id").and_then(Value::as_str).map(str::to_owned)?;
                            Some((id, v))
                        })
                        .collect();
                    let chunks = requested_keys
                        .into_iter()
                        .map(|(idx, k)| {
                            let rows = by_id.get(&k).cloned().into_iter().collect();
                            (idx, rows)
                        })
                        .collect();
                    return ok_foreach_stream(chunks);
                }

                let explicit_ids = arg_string_vec(&args, &["ids"]).or_else(|| {
                    arg_str(&args, &["id", "trackId", "track_id"]).map(|s| vec![s])
                });
                let rows = self
                    .handles
                    .with_db_reader(|conn| {
                        let tracks = match explicit_ids {
                            Some(ref ids) => batch_tracks_by_ids(conn, ids)?,
                            None => crate::db::get_all_tracks(conn).map_err(|e| e.to_string())?,
                        };
                        self.hydrate_tracks_opt(conn, &tracks, sel)
                    })
                    .map_err(ngc_internal)?;
                ok_object_stream(rows)
            }
            "searchTracks" => {
                let query = arg_str(&args, &["query", "q"]).unwrap_or_default();
                let rows = self
                    .handles
                    .with_db_reader(|conn| {
                        let tracks = crate::db::search_tracks(conn, &query).map_err(|e| e.to_string())?;
                        self.hydrate_tracks_opt(conn, &tracks, sel)
                    })
                    .map_err(ngc_internal)?;
                ok_object_stream(rows)
            }
            "getTracksByGenre" => {
                let genre = req_str(&args, &["genre"])?;
                let rows = self
                    .handles
                    .with_db_reader(|conn| {
                        let tracks = crate::db::get_tracks_by_genre(conn, &genre)
                            .map_err(|e| e.to_string())?;
                        self.hydrate_tracks_opt(conn, &tracks, sel)
                    })
                    .map_err(ngc_internal)?;
                ok_object_stream(rows)
            }
            "getGenres" => {
                let genres = self
                    .handles
                    .with_db_reader(|conn| crate::db::get_genres(conn).map_err(|e| e.to_string()))
                    .map_err(ngc_internal)?;
                ok_scalar_list_stream(genres.into_iter().map(Value::String).collect())
            }
            "getAlbums" => {
                let want_tracks = selection_has_field(sel, "tracks");
                let want_lyrics = selection_has_field(sel, "lyrics");
                let want_eq = selection_has_field(sel, "cachedEq");
                let rows = self
                    .handles
                    .with_db_reader(|conn| {
                        let albums = crate::db::get_albums(conn).map_err(|e| e.to_string())?;
                        let mut grouped = if want_tracks {
                            let ids: Vec<String> = albums.iter().map(|a| a.id.clone()).collect();
                            batch_album_tracks(conn, &ids)?
                        } else {
                            HashMap::new()
                        };
                        let mut out = Vec::with_capacity(albums.len());
                        for a in albums {
                            let mut val = serde_json::to_value(&a).map_err(|e| e.to_string())?;
                            if want_tracks {
                                let ts = grouped.remove(&a.id).unwrap_or_default();
                                let hydrated =
                                    Self::hydrate_track_values(conn, &ts, want_lyrics, want_eq)?;
                                if let Some(obj) = val.as_object_mut() {
                                    obj.insert("tracks".to_owned(), Value::Array(hydrated));
                                }
                            }
                            out.push(val);
                        }
                        Ok(out)
                    })
                    .map_err(ngc_internal)?;
                ok_object_stream(rows)
            }
            "getAlbumTracks" => {
                let album_id = req_str(&args, &["albumId", "album_id"])?;
                let rows = self
                    .handles
                    .with_db_reader(|conn| {
                        let tracks = crate::db::get_album_tracks(conn, &album_id)
                            .map_err(|e| e.to_string())?;
                        self.hydrate_tracks_opt(conn, &tracks, sel)
                    })
                    .map_err(ngc_internal)?;
                ok_object_stream(rows)
            }
            "getArtists" => {
                let want_tracks = selection_has_field(sel, "tracks");
                let want_lyrics = selection_has_field(sel, "lyrics");
                let want_eq = selection_has_field(sel, "cachedEq");
                let rows = self
                    .handles
                    .with_db_reader(|conn| {
                        let artists = crate::db::get_artists(conn).map_err(|e| e.to_string())?;
                        let mut grouped = if want_tracks {
                            let ids: Vec<String> = artists.iter().map(|a| a.id.clone()).collect();
                            batch_artist_tracks(conn, &ids)?
                        } else {
                            HashMap::new()
                        };
                        let mut out = Vec::with_capacity(artists.len());
                        for ar in artists {
                            let mut val = serde_json::to_value(&ar).map_err(|e| e.to_string())?;
                            if want_tracks {
                                let ts = grouped.remove(&ar.id).unwrap_or_default();
                                let hydrated =
                                    Self::hydrate_track_values(conn, &ts, want_lyrics, want_eq)?;
                                if let Some(obj) = val.as_object_mut() {
                                    obj.insert("tracks".to_owned(), Value::Array(hydrated));
                                }
                            }
                            out.push(val);
                        }
                        Ok(out)
                    })
                    .map_err(ngc_internal)?;
                ok_object_stream(rows)
            }
            "getArtistTracks" => {
                let artist_id = req_str(&args, &["artistId", "artist_id"])?;
                let rows = self
                    .handles
                    .with_db_reader(|conn| {
                        let tracks = crate::db::get_artist_tracks(conn, &artist_id)
                            .map_err(|e| e.to_string())?;
                        self.hydrate_tracks_opt(conn, &tracks, sel)
                    })
                    .map_err(ngc_internal)?;
                ok_object_stream(rows)
            }
            "getPlaylists" => {
                let query_filter = arg_str(&args, &["query"])
                    .map(|s| s.trim().to_lowercase())
                    .filter(|s| !s.is_empty());
                let want_tracks = selection_has_field(sel, "tracks");
                let want_lyrics = selection_has_field(sel, "lyrics");
                let want_eq = selection_has_field(sel, "cachedEq");
                let rows = self
                    .handles
                    .with_db_reader(|conn| {
                        let mut playlists =
                            crate::db::get_playlists(conn).map_err(|e| e.to_string())?;
                        if let Some(ref q) = query_filter {
                            playlists.retain(|p| {
                                p.name.to_lowercase().contains(q)
                                    || p.description
                                        .as_deref()
                                        .unwrap_or("")
                                        .to_lowercase()
                                        .contains(q)
                            });
                        }
                        let mut grouped = if want_tracks {
                            let ids: Vec<String> = playlists.iter().map(|p| p.id.clone()).collect();
                            batch_playlist_tracks(conn, &ids)?
                        } else {
                            HashMap::new()
                        };
                        let mut out = Vec::with_capacity(playlists.len());
                        for pl in playlists {
                            let mut val = serde_json::to_value(&pl).map_err(|e| e.to_string())?;
                            if want_tracks {
                                let ts = grouped.remove(&pl.id).unwrap_or_default();
                                let hydrated =
                                    Self::hydrate_track_values(conn, &ts, want_lyrics, want_eq)?;
                                if let Some(obj) = val.as_object_mut() {
                                    obj.insert("tracks".to_owned(), Value::Array(hydrated));
                                }
                            }
                            out.push(val);
                        }
                        Ok(out)
                    })
                    .map_err(ngc_internal)?;
                ok_object_stream(rows)
            }
            "getPlaylistTracks" => {
                let playlist_id = req_str(&args, &["playlistId", "playlist_id"])?;
                let rows = self
                    .handles
                    .with_db_reader(|conn| {
                        let tracks = crate::db::get_playlist_tracks(conn, &playlist_id)
                            .map_err(|e| e.to_string())?;
                        self.hydrate_tracks_opt(conn, &tracks, sel)
                    })
                    .map_err(ngc_internal)?;
                ok_object_stream(rows)
            }
            "getFavoriteTracks" => {
                let rows = self
                    .handles
                    .with_db_reader(|conn| {
                        let tracks =
                            crate::db::get_favorite_tracks(conn).map_err(|e| e.to_string())?;
                        self.hydrate_tracks_opt(conn, &tracks, sel)
                    })
                    .map_err(ngc_internal)?;
                ok_object_stream(rows)
            }
            "getPlaybackHistory" => {
                let rows = self
                    .handles
                    .with_db_reader(|conn| {
                        let tracks =
                            crate::db::get_playback_history(conn).map_err(|e| e.to_string())?;
                        self.hydrate_tracks_opt(conn, &tracks, sel)
                    })
                    .map_err(ngc_internal)?;
                ok_object_stream(rows)
            }
            "getDailyMix" => {
                let rows = self
                    .handles
                    .with_db_reader(|conn| {
                        let tracks = crate::db::get_daily_mix(conn).map_err(|e| e.to_string())?;
                        self.hydrate_tracks_opt(conn, &tracks, sel)
                    })
                    .map_err(ngc_internal)?;
                ok_object_stream(rows)
            }
            "getFocusSpace" => {
                let rows = self
                    .handles
                    .with_db_reader(|conn| {
                        let tracks = crate::db::get_focus_space(conn).map_err(|e| e.to_string())?;
                        self.hydrate_tracks_opt(conn, &tracks, sel)
                    })
                    .map_err(ngc_internal)?;
                ok_object_stream(rows)
            }
            "getWorkoutSpace" => {
                let rows = self
                    .handles
                    .with_db_reader(|conn| {
                        let tracks =
                            crate::db::get_workout_space(conn).map_err(|e| e.to_string())?;
                        self.hydrate_tracks_opt(conn, &tracks, sel)
                    })
                    .map_err(ngc_internal)?;
                ok_object_stream(rows)
            }
            "getRelaxSpace" => {
                let rows = self
                    .handles
                    .with_db_reader(|conn| {
                        let tracks = crate::db::get_relax_space(conn).map_err(|e| e.to_string())?;
                        self.hydrate_tracks_opt(conn, &tracks, sel)
                    })
                    .map_err(ngc_internal)?;
                ok_object_stream(rows)
            }
            "getSimilarTrack" => {
                let track_id = req_str(&args, &["trackId", "track_id"])?;
                let row = self
                    .handles
                    .with_db_reader(|conn| {
                        let track_opt = crate::db::get_similar_track(conn, &track_id)
                            .map_err(|e| e.to_string())?;
                        match track_opt {
                            Some(t) => Ok(self
                                .hydrate_tracks_opt(conn, &[t], sel)?
                                .into_iter()
                                .next()),
                            None => Ok(None),
                        }
                    })
                    .map_err(ngc_internal)?;
                ok_single_object_stream(row)
            }
            "getLibraryFolders" => {
                let folders = self
                    .handles
                    .with_db_reader(|conn| {
                        crate::db::get_library_folders(conn).map_err(|e| e.to_string())
                    })
                    .map_err(ngc_internal)?;
                let rows = folders
                    .into_iter()
                    .map(|(id, path)| json!({ "id": id, "path": path }))
                    .collect();
                ok_object_stream(rows)
            }
            "globalSearch" => {
                let query = arg_str(&args, &["query", "q"]).unwrap_or_default();
                let source = arg_str(&args, &["source"]).unwrap_or_else(|| "all".to_owned());
                let yt_limit = arg_u32(&args, &["ytLimit", "yt_limit"]);

                let want_local = matches!(source.as_str(), "all" | "local" | "library" | "both");
                let want_yt = matches!(source.as_str(), "all" | "youtube" | "both");

                let local_tracks = if want_local && !query.trim().is_empty() {
                    self.handles
                        .with_db_reader(|conn| {
                            crate::db::search_tracks(conn, &query).map_err(|e| e.to_string())
                        })
                        .map_err(ngc_internal)?
                } else {
                    Vec::new()
                };

                let (yt_tracks, yt_collections) = if want_yt && !query.trim().is_empty() {
                    let q_clone = query.clone();
                    let (yt_res, cols) = tokio::task::spawn_blocking(move || {
                        crate::downloader::search_youtube_classified(q_clone, yt_limit)
                    })
                    .await
                    .unwrap_or_else(|_| Ok((Vec::new(), Vec::new())))
                    .unwrap_or_default();
                    let tracks: Vec<crate::db::Track> = yt_res
                        .iter()
                        .map(|r| {
                            crate::streamer::stream_track_to_db_track(
                                &crate::streamer::search_result_to_stream(r),
                            )
                        })
                        .collect();
                    let persist_youtube = !caller.is_guest
                        && (caller.permission == "write" || caller.permission == "playback");
                    if persist_youtube && !tracks.is_empty() {
                        let _ = self.handles.with_db_conn(|conn| {
                            crate::streamer::persist_mix_tracks(conn, &tracks);
                            Ok(())
                        });
                    }
                    (tracks, cols)
                } else {
                    (Vec::new(), Vec::new())
                };

                let val = json!({
                    "local_tracks": local_tracks,
                    "youtube_tracks": yt_tracks,
                    "youtube_collections": yt_collections,
                });
                ok_single_object_stream(Some(val))
            }
            "resolveStreamMatches" => {
                if !caller.is_desktop_ipc {
                    return Err(ngc_forbidden("resolveStreamMatches is desktop-only"));
                }
                let video_ids = arg_string_vec(&args, &["videoIds", "video_ids"]).unwrap_or_default();
                let pairs: BTreeMap<String, String> = if video_ids.is_empty() {
                    BTreeMap::new()
                } else {
                    self.handles
                        .with_db_reader(|conn| {
                            crate::db::get_stream_matches(conn, &video_ids)
                                .map_err(|e| e.to_string())
                        })
                        .map_err(ngc_internal)?
                        .into_iter()
                        .collect()
                };
                let matches: Vec<Value> = pairs
                    .into_iter()
                    .map(|(video_id, track_id)| {
                        json!({
                            "video_id": video_id,
                            "track_id": track_id,
                        })
                    })
                    .collect();
                ok_single_object_stream(Some(json!({ "matches": matches })))
            }
            other => Err(ngc_invalid(format!("unknown library query: {other}"))),
        }
    }

    async fn mutate(
        &self,
        request: MutateRequest,
        _scope: CallScope,
    ) -> NgcResult<MutateResponse> {
        let mut args = prost_struct_to_map(request.arguments.as_ref());
        let caller = caller_meta_and_sanitize(&mut args)?;
        let op = strip_branch(&request.operation, "library");

        if request.dry_run {
            return mutate_dry_run_ok(json!({
                "dryRun": true,
                "branch": "library",
                "operation": op,
                "arguments": args,
            }));
        }

        match op {
            "createPlaylist" => {
                let name = req_str(&args, &["name"])?;
                let description = arg_str(&args, &["description"]);
                let raw_cover_url = arg_str(&args, &["coverUrl", "cover_url"]).unwrap_or_default();
                let cover_url = if raw_cover_url.trim().is_empty() {
                    String::new()
                } else {
                    self.resolve_playlist_cover_arg(&raw_cover_url, false).await?
                };
                let now = std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .unwrap_or_default()
                    .as_secs() as i64;
                let playlist = crate::db::Playlist {
                    id: uuid::Uuid::new_v4().to_string(),
                    name: name.clone(),
                    description,
                    cover_url,
                    created_at: now,
                };
                let (created, undo_tok) = self
                    .handles
                    .with_db_conn(|conn| {
                        crate::db::insert_playlist(conn, &playlist).map_err(|e| e.to_string())?;
                        let tok = Self::record_undo_conn(
                            conn,
                            "playlist_create",
                            &format!("Tạo playlist '{}'", playlist.name),
                            json!({ "playlist_id": playlist.id }),
                        );
                        Ok((playlist.clone(), tok))
                    })
                    .map_err(ngc_from_domain_err)?;

                self.handles
                    .emit_event("playlist-updated", json!(created.id));
                self.handles.emit_event("playlists_changed", Value::Null);
                let val = serde_json::to_value(&created).map_err(|e| ngc_internal(e.to_string()))?;
                mutate_ok(val, undo_tok)
            }
            "updatePlaylist" => {
                if self.maybe_run_undo_token(&args)?.is_some() {
                    return mutate_ok(Value::Bool(true), "");
                }
                let id = req_str(&args, &["id", "playlistId", "playlist_id"])?;
                let has_name_arg = args.contains_key("name");
                let has_desc_arg = args.contains_key("description");
                let has_cover_arg =
                    args.contains_key("coverUrl") || args.contains_key("cover_url");
                if !has_name_arg && !has_desc_arg && !has_cover_arg {
                    return Err(ngc_invalid(
                        "updatePlaylist requires at least one of name, description, or coverUrl",
                    ));
                }
                let provided_name = arg_str(&args, &["name"])
                    .map(|s| s.trim().to_owned())
                    .filter(|s| !s.is_empty());
                let provided_desc = arg_str(&args, &["description"]);
                let raw_cover_url = arg_str(&args, &["coverUrl", "cover_url"]).unwrap_or_default();
                let resolved_cover = if has_cover_arg {
                    Some(self.resolve_playlist_cover_arg(&raw_cover_url, false).await?)
                } else {
                    None
                };

                let undo_tok = self
                    .handles
                    .with_db_conn(|conn| {
                        let prev = crate::db::get_playlists(conn)
                            .map_err(|e| e.to_string())?
                            .into_iter()
                            .find(|p| p.id == id)
                            .ok_or_else(|| format!("playlist `{id}` not found"))?;
                        let effective_name = provided_name
                            .clone()
                            .unwrap_or_else(|| prev.name.clone());
                        let effective_desc = if has_desc_arg {
                            provided_desc.clone()
                        } else {
                            prev.description.clone()
                        };
                        let effective_cover = resolved_cover
                            .clone()
                            .unwrap_or_else(|| prev.cover_url.clone());
                        let tok = Self::record_undo_conn(
                            conn,
                            "playlist_update",
                            &format!("Cập nhật playlist '{}'", prev.name),
                            json!({
                                "playlist_id": prev.id,
                                "name": prev.name,
                                "description": prev.description,
                                "cover_url": prev.cover_url,
                            }),
                        );
                        crate::db::update_playlist(
                            conn,
                            &id,
                            &effective_name,
                            effective_desc.as_deref(),
                            &effective_cover,
                        )
                        .map_err(|e| e.to_string())?;
                        Ok(tok)
                    })
                    .map_err(ngc_from_domain_err)?;
                self.handles.emit_event("playlist-updated", json!(id));
                self.handles.emit_event("playlists_changed", Value::Null);
                mutate_ok(Value::Bool(true), undo_tok)
            }
            "deletePlaylist" => {
                if self.maybe_run_undo_token(&args)?.is_some() {
                    return mutate_ok(Value::Bool(true), "");
                }
                let playlist_id = req_str(&args, &["playlistId", "playlist_id", "id"])?;
                self.handles
                    .with_db_conn(|conn| {
                        crate::db::delete_playlist(conn, &playlist_id).map_err(|e| e.to_string())
                    })
                    .map_err(ngc_from_domain_err)?;
                self.handles
                    .emit_event("playlist-updated", json!(playlist_id));
                self.handles.emit_event("playlists_changed", Value::Null);
                mutate_ok(Value::Bool(true), "")
            }
            "addTrackToPlaylist" => {
                if self.maybe_run_undo_token(&args)?.is_some() {
                    return mutate_ok(Value::Bool(true), "");
                }
                let playlist_id = req_str(&args, &["playlistId", "playlist_id"])?;
                let track_id = req_str(&args, &["trackId", "track_id"])?;
                let undo_tok = self
                    .handles
                    .with_db_conn(|conn| {
                        crate::db::add_track_to_playlist(conn, &playlist_id, &track_id)
                            .map_err(|e| e.to_string())?;
                        Ok(Self::record_undo_conn(
                            conn,
                            "playlist_add_track",
                            "Thêm bài hát vào playlist",
                            json!({
                                "playlist_id": playlist_id,
                                "added_track_ids": [track_id],
                            }),
                        ))
                    })
                    .map_err(ngc_from_domain_err)?;
                self.handles
                    .emit_event("playlist-updated", json!(playlist_id));
                self.handles.emit_event("playlists_changed", Value::Null);
                mutate_ok(Value::Bool(true), undo_tok)
            }
            "addTracksToPlaylist" => {
                if self.maybe_run_undo_token(&args)?.is_some() {
                    let pid = arg_str(&args, &["playlistId", "playlist_id"]).unwrap_or_default();
                    return mutate_ok(
                        json!({
                            "ok": true,
                            "playlist_id": pid,
                            "added_count": 0,
                            "skipped_count": 0,
                            "total_count": 0
                        }),
                        "",
                    );
                }
                let playlist_id = req_str(&args, &["playlistId", "playlist_id"])?;
                let raw_ids =
                    arg_string_vec(&args, &["trackIds", "track_ids"]).unwrap_or_default();
                let mut deduped = Vec::new();
                let mut seen = std::collections::HashSet::new();
                for raw in raw_ids {
                    let trimmed = raw.trim();
                    if !trimmed.is_empty() && seen.insert(trimmed.to_owned()) {
                        deduped.push(trimmed.to_owned());
                    }
                }
                if deduped.is_empty() {
                    return Err(ngc_invalid("trackIds must not be empty"));
                }
                if request.dry_run {
                    return mutate_dry_run_ok(json!({
                        "wouldAdd": deduped.len(),
                        "playlist_id": playlist_id
                    }));
                }
                let (added_count, skipped_count, total_count, undo_tok) = self
                    .handles
                    .with_db_conn(|conn| {
                        let tx = conn.unchecked_transaction().map_err(|e| e.to_string())?;
                        let mut added_ids = Vec::new();
                        let mut skipped = 0usize;
                        for tid in &deduped {
                            let inserted = crate::db::add_track_to_playlist_checked(
                                &tx,
                                &playlist_id,
                                tid,
                            )
                            .map_err(|e| e.to_string())?;
                            if inserted {
                                added_ids.push(tid.clone());
                            } else {
                                skipped += 1;
                            }
                        }
                        let total: i64 = tx
                            .query_row(
                                "SELECT COUNT(*) FROM playlist_tracks WHERE playlist_id = ?1",
                                rusqlite::params![playlist_id],
                                |row| row.get(0),
                            )
                            .map_err(|e| e.to_string())?;
                        let tok = if added_ids.is_empty() {
                            String::new()
                        } else {
                            Self::record_undo_conn(
                                &tx,
                                "playlist_add_track",
                                "Thêm nhiều bài hát vào playlist",
                                json!({
                                    "playlist_id": playlist_id,
                                    "added_track_ids": added_ids,
                                }),
                            )
                        };
                        tx.commit().map_err(|e| e.to_string())?;
                        Ok((added_ids.len(), skipped, total.max(0) as usize, tok))
                    })
                    .map_err(ngc_from_domain_err)?;
                if added_count > 0 {
                    self.handles
                        .emit_event("playlist-updated", json!(playlist_id));
                    self.handles.emit_event("playlists_changed", Value::Null);
                }
                mutate_ok(
                    json!({
                        "ok": true,
                        "playlist_id": playlist_id,
                        "added_count": added_count,
                        "skipped_count": skipped_count,
                        "total_count": total_count
                    }),
                    undo_tok,
                )
            }
            "removeTrackFromPlaylist" => {
                if self.maybe_run_undo_token(&args)?.is_some() {
                    return mutate_ok(Value::Bool(true), "");
                }
                let playlist_id = req_str(&args, &["playlistId", "playlist_id"])?;
                let position = arg_u32(&args, &["position"])
                    .ok_or_else(|| ngc_invalid("missing required integer argument: position"))?;
                let undo_tok = self
                    .handles
                    .with_db_conn(|conn| {
                        let current = crate::db::get_playlist_tracks(conn, &playlist_id)
                            .map_err(|e| e.to_string())?;
                        let removed_id = current.get(position as usize).map(|t| t.id.clone());
                        crate::db::remove_track_from_playlist(conn, &playlist_id, position)
                            .map_err(|e| e.to_string())?;
                        let tok = if let Some(tid) = removed_id {
                            Self::record_undo_conn(
                                conn,
                                "playlist_remove_track",
                                "Xoá bài hát khỏi playlist",
                                json!({
                                    "playlist_id": playlist_id,
                                    "track_id": tid,
                                    "position": position,
                                }),
                            )
                        } else {
                            String::new()
                        };
                        Ok(tok)
                    })
                    .map_err(ngc_from_domain_err)?;
                self.handles
                    .emit_event("playlist-updated", json!(playlist_id));
                self.handles.emit_event("playlists_changed", Value::Null);
                mutate_ok(Value::Bool(true), undo_tok)
            }
            "toggleFavorite" => {
                if self.maybe_run_undo_token(&args)?.is_some() {
                    return mutate_ok(Value::Bool(true), "");
                }
                let track_id = req_str(&args, &["trackId", "track_id"])?;
                let (is_fav, undo_tok) = self
                    .handles
                    .with_db_conn(|conn| {
                        let Some(_) = crate::db::get_track_by_id(conn, &track_id)
                            .map_err(|e| e.to_string())?
                        else {
                            return Err(format!("track not found: {track_id}"));
                        };
                        crate::db::toggle_favorite(conn, &track_id).map_err(|e| e.to_string())?;
                        let updated_fav = crate::db::get_track_by_id(conn, &track_id)
                            .map_err(|e| e.to_string())?
                            .map(|t| t.is_favorite)
                            .unwrap_or(false);
                        let tok = Self::record_undo_conn(
                            conn,
                            "toggle_favorite",
                            "Đổi trạng thái yêu thích",
                            json!({ "track_id": track_id }),
                        );
                        Ok((updated_fav, tok))
                    })
                    .map_err(ngc_from_domain_err)?;
                self.handles.emit_event("favorites-updated", json!(track_id));
                self.handles.emit_event(
                    "agent-favorite-toggled",
                    json!({ "track_id": track_id, "is_favorite": is_fav }),
                );
                self.handles
                    .emit_event("metadata_fixed", json!("favorite_toggled"));
                mutate_ok(Value::Bool(true), undo_tok)
            }
            "incrementPlayCount" => {
                let track_id = req_str(&args, &["trackId", "track_id"])?;
                self.handles
                    .with_db_conn(|conn| {
                        crate::db::increment_play_count(conn, &track_id).map_err(|e| e.to_string())
                    })
                    .map_err(ngc_from_domain_err)?;
                mutate_ok(Value::Bool(true), "")
            }
            "batchEditMetadata" => {
                if self.maybe_run_undo_token(&args)?.is_some() {
                    return mutate_ok(Value::Bool(true), "");
                }
                let track_ids = arg_string_vec(&args, &["trackIds", "track_ids"])
                    .filter(|v| !v.is_empty())
                    .ok_or_else(|| ngc_invalid("trackIds / track_ids is required"))?;
                let artist = arg_str(&args, &["artist"]);
                let album = arg_str(&args, &["album"]);
                let genre = arg_str(&args, &["genre"]);

                let undo_tok = self
                    .handles
                    .with_db_conn(|conn| {
                        let prior = batch_tracks_by_ids(conn, &track_ids)?;
                        let prior_json: Vec<Value> = prior
                            .iter()
                            .map(|t| {
                                json!({
                                    "track_id": t.id,
                                    "title": t.title,
                                    "artist": t.artist,
                                    "album": t.album,
                                    "genre": t.genre,
                                    "year": t.year,
                                })
                            })
                            .collect();
                        let tok = Self::record_undo_conn(
                            conn,
                            "batch_update_metadata",
                            "Chỉnh sửa metadata hàng loạt",
                            json!({ "tracks": prior_json }),
                        );
                        crate::scanner::batch_edit_metadata(
                            conn,
                            track_ids,
                            artist,
                            album,
                            genre,
                        )?;
                        Ok(tok)
                    })
                    .map_err(ngc_from_domain_err)?;

                self.handles
                    .emit_event("metadata_fixed", json!("batch_metadata_updated"));
                mutate_ok(Value::Bool(true), undo_tok)
            }
            "saveTrackLyrics" => {
                let track_id = req_str(&args, &["trackId", "track_id"])?;
                let clear = arg_bool(&args, &["clear"]).unwrap_or(false);
                if clear {
                    self.handles
                        .with_db_conn(|conn| {
                            crate::db::delete_track_lyrics(conn, track_id.trim())
                                .map_err(|e| e.to_string())
                        })
                        .map_err(ngc_from_domain_err)?;
                    self.handles.emit_event(
                        "lyrics-updated",
                        json!({ "track_id": track_id.trim(), "deleted": true }),
                    );
                    return mutate_ok(Value::Bool(true), "");
                }
                let title = arg_str(&args, &["title"]);
                let artist = arg_str(&args, &["artist"]);
                let lrc_content = req_str(&args, &["lrcContent", "lrc_content"])?;
                let source = arg_str(&args, &["source"]);
                let matched_title = arg_str(&args, &["matchedTitle", "matched_title"]);
                let matched_artist = arg_str(&args, &["matchedArtist", "matched_artist"]);
                let lrclib_id = args
                    .get("lrclibId")
                    .or_else(|| args.get("lrclib_id"))
                    .and_then(|v| v.as_i64().or_else(|| v.as_f64().map(|f| f as i64)));
                self.handles
                    .with_db_conn(|conn| {
                        crate::lyrics::save_track_lyrics_with_meta_with_conn(
                            conn,
                            &track_id,
                            title.as_deref(),
                            artist.as_deref(),
                            &lrc_content,
                            source.as_deref(),
                            matched_title.as_deref(),
                            matched_artist.as_deref(),
                            lrclib_id,
                            |ev, payload| {
                                self.handles.emit_event(ev, payload);
                            },
                        )
                    })
                    .map_err(ngc_from_domain_err)?;
                mutate_ok(Value::Bool(true), "")
            }
            "scanFolder" => {
                if !caller.is_desktop_ipc {
                    return Err(ngc_forbidden("scanFolder is desktop-only"));
                }
                if let Some(path_str) = arg_str(&args, &["path", "folderPath", "folder_path"]) {
                    let dir_path = PathBuf::from(&path_str);
                    if !dir_path.is_dir() {
                        return Err(ngc_invalid(format!("Directory does not exist: {path_str}")));
                    }
                    let dir_clone = dir_path.clone();
                    let tracks = tokio::task::spawn_blocking(move || {
                        crate::scanner::scan_library_path(&dir_clone)
                    })
                    .await
                    .map_err(|e| ngc_internal(format!("scan thread failed: {e}")))?
                    .map_err(ngc_from_domain_err)?;
                    let count = tracks.len() as u32;
                    let comp_tok = self
                        .handles
                        .with_db_conn(|conn| {
                            for t in &tracks {
                                let _ = crate::db::insert_track(conn, t);
                            }
                            let folder_id = crate::db::stable_id(&format!("folder|{path_str}"));
                            let already_present = crate::db::get_library_folders(conn)
                                .unwrap_or_default()
                                .into_iter()
                                .any(|(fid, p)| fid == folder_id || p == path_str);
                            let _ = crate::db::add_library_folder(conn, &path_str);
                            Ok(if already_present {
                                "folder:existing".to_owned()
                            } else {
                                format!("folder:{folder_id}")
                            })
                        })
                        .map_err(ngc_internal)?;
                    crate::invalidate_allowed_roots_cache();
                    self.handles.with_watcher(|w| {
                        if let Ok(mut paths) = w.watched_paths.lock() {
                            if !paths.contains(&dir_path) {
                                paths.push(dir_path.clone());
                            }
                        }
                    });
                    if let Some(ref app) = self.handles.app_handle {
                        let new_paths = self
                            .handles
                            .with_watcher(|w| w.watched_paths.lock().ok().map(|p| p.clone()))
                            .unwrap_or_default();
                        if let Ok(watcher) = crate::scanner::start_library_watcher(
                            app.clone(),
                            new_paths,
                            self.handles.db_path(),
                        ) {
                            self.handles.with_watcher(|w| {
                                if let Ok(mut guard) = w.watcher.lock() {
                                    *guard = Some(watcher);
                                }
                            });
                        }
                    }
                    self.handles
                        .emit_event("library-folders-changed", json!({ "action": "add" }));
                    self.handles.emit_event(
                        "library-updated",
                        json!({ "reason": "folder_scanned", "count": count }),
                    );
                    return mutate_ok(json!(count), comp_tok);
                }

                let Some(ref app) = self.handles.app_handle else {
                    return Err(ngc_invalid(
                        "scanFolder without explicit path requires desktop GUI folder picker",
                    ));
                };
                let db_state = app
                    .try_state::<crate::db::DbState>()
                    .ok_or_else(|| ngc_internal("DbState unavailable"))?;
                let config = app
                    .try_state::<crate::DbConfig>()
                    .ok_or_else(|| ngc_internal("DbConfig unavailable"))?;
                let watcher_state = app
                    .try_state::<crate::WatcherState>()
                    .ok_or_else(|| ngc_internal("WatcherState unavailable"))?;
                let count = crate::commands::library::scan_folder(
                    app.clone(),
                    db_state,
                    config,
                    watcher_state,
                )
                .await
                .map_err(ngc_from_domain_err)?;
                if count > 0 {
                    self.handles
                        .emit_event("library-folders-changed", json!({ "action": "add" }));
                    self.handles.emit_event(
                        "library-updated",
                        json!({ "reason": "folder_scanned", "count": count }),
                    );
                }
                mutate_ok(json!(count), "")
            }
            "importFiles" => {
                if !caller.is_desktop_ipc {
                    return Err(ngc_forbidden("importFiles is desktop-only"));
                }
                let file_paths = arg_string_vec(&args, &["filePaths", "file_paths"])
                    .unwrap_or_default();
                let count = self
                    .handles
                    .with_watcher(|watcher_state| {
                        let dest_dir_guard =
                            watcher_state.watched_paths.lock().map_err(|e| e.to_string())?;
                        let Some(dest_dir) = dest_dir_guard.first() else {
                            return Err("No library folder configured. Please scan a library folder first. (Vui lòng chọn thư mục thư viện trước để có thể thêm nhạc.)".to_owned());
                        };
                        let mut imported = 0u32;
                        for path_str in file_paths {
                            let path = std::path::Path::new(&path_str);
                            let ext_ok = path
                                .extension()
                                .map(|e| {
                                    crate::scanner::AUDIO_EXTENSIONS
                                        .contains(&e.to_string_lossy().to_lowercase().as_str())
                                })
                                .unwrap_or(false);
                            if !ext_ok {
                                continue;
                            }
                            let Some(file_name) = path.file_name() else {
                                continue;
                            };
                            let mut target_path = dest_dir.join(file_name);
                            if target_path.exists() {
                                let stem = path
                                    .file_stem()
                                    .map(|s| s.to_string_lossy().to_string())
                                    .unwrap_or_else(|| "track".to_string());
                                let ext = path
                                    .extension()
                                    .map(|e| e.to_string_lossy().to_string())
                                    .unwrap_or_default();
                                for n in 1..1000 {
                                    let candidate =
                                        dest_dir.join(format!("{} ({}).{}", stem, n, ext));
                                    if !candidate.exists() {
                                        target_path = candidate;
                                        break;
                                    }
                                }
                            }
                            if std::fs::copy(path, &target_path).is_ok() {
                                imported += 1;
                            }
                        }
                        Ok(imported)
                    })
                    .map_err(ngc_from_domain_err)?;
                if count > 0 {
                    self.handles.emit_event(
                        "library-updated",
                        json!({ "reason": "files_imported", "count": count }),
                    );
                }
                mutate_ok(json!(count), "")
            }
            "deleteTrack" => {
                if !caller.is_desktop_ipc {
                    return Err(ngc_forbidden("deleteTrack is desktop-only"));
                }
                let raw_path = arg_str(&args, &["filePath", "file_path"]);
                let raw_id = arg_str(&args, &["id", "trackId", "track_id"]);
                let resolved_file_path = if let Some(fp) = raw_path {
                    fp
                } else if let Some(tid) = raw_id {
                    self.handles
                        .with_db_reader(|conn| {
                            crate::db::get_track_by_id(conn, &tid)
                                .map_err(|e| e.to_string())?
                                .map(|t| t.file_path)
                                .ok_or_else(|| format!("Track '{}' not found", tid))
                        })
                        .map_err(ngc_from_domain_err)?
                } else {
                    return Err(ngc_invalid("deleteTrack requires filePath or id"));
                };

                // Confine deletion strictly to configured library folders (H1 path confinement)
                // AND verify DB track membership so untracked files in app_data_dir/temp_dir
                // (e.g. library.db, server_token) can never be deleted.
                let canonical = if let Some(ref app) = self.handles.app_handle {
                    crate::omni_resolve_path(app, &resolved_file_path)
                } else {
                    let folders: Vec<PathBuf> = self
                        .handles
                        .with_db_reader(|conn| {
                            Ok(crate::db::get_library_folders(conn)
                                .unwrap_or_default()
                                .into_iter()
                                .map(|(_, p)| PathBuf::from(p))
                                .collect())
                        })
                        .unwrap_or_default();
                    crate::resolve_path_within_roots(&resolved_file_path, &folders)
                };

                let canonical_str = canonical
                    .as_ref()
                    .map(|p| p.to_string_lossy().into_owned())
                    .unwrap_or_else(|| resolved_file_path.clone());
                let registered: i64 = self
                    .handles
                    .with_db_reader(|conn| {
                        conn.query_row(
                            "SELECT COUNT(*) FROM tracks WHERE file_path = ?1 OR file_path = ?2",
                            rusqlite::params![&resolved_file_path, &canonical_str],
                            |row| row.get(0),
                        )
                        .map_err(|e| e.to_string())
                    })
                    .map_err(ngc_internal)?;
                if registered <= 0 {
                    return Err(ngc_forbidden(
                        "403: Track file is not registered in library",
                    ));
                }

                if let Some(safe_path) = canonical {
                    match std::fs::remove_file(&safe_path) {
                        Ok(_) => {}
                        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
                        Err(e) => return Err(ngc_internal(format!("Failed to delete file: {e}"))),
                    }
                } else if !resolved_file_path.starts_with("yt:") {
                    return Err(ngc_forbidden(format!(
                        "403: Path outside allowed library roots: {resolved_file_path}"
                    )));
                }

                self.handles
                    .with_db_conn(|conn| {
                        let _ = crate::db::delete_track_by_path(conn, &resolved_file_path);
                        if canonical_str != resolved_file_path {
                            let _ = crate::db::delete_track_by_path(conn, &canonical_str);
                        }
                        Ok(())
                    })
                    .map_err(ngc_internal)?;
                self.handles
                    .emit_event("metadata_fixed", json!("track_deleted"));
                mutate_ok(Value::Bool(true), "")
            }
            "fixMetadata" => {
                if !caller.is_desktop_ipc {
                    return Err(ngc_forbidden("fixMetadata is desktop-only"));
                }
                let Some(ref app) = self.handles.app_handle else {
                    return Err(ngc_invalid("fixMetadata requires desktop AppHandle"));
                };
                let track_id = req_str(&args, &["trackId", "track_id"])?;
                let file_path = req_str(&args, &["filePath", "file_path"])?;
                let title = req_str(&args, &["title"])?;
                let artist = req_str(&args, &["artist"])?;
                let agent_model = arg_str(&args, &["agentModel", "agent_model"]).unwrap_or_default();
                let api_key = arg_str(&args, &["apiKey", "api_key"]).unwrap_or_default();
                let api_base_url = arg_str(&args, &["apiBaseUrl", "api_base_url"]);
                let agent_session_id = arg_str(&args, &["agentSessionId", "agent_session_id"]);
                let watcher_state = app
                    .try_state::<crate::WatcherState>()
                    .ok_or_else(|| ngc_internal("WatcherState unavailable"))?;
                let db_config = app
                    .try_state::<crate::DbConfig>()
                    .ok_or_else(|| ngc_internal("DbConfig unavailable"))?;
                let msg = crate::downloader::fix_metadata(
                    app.clone(),
                    track_id,
                    file_path,
                    title,
                    artist,
                    agent_model,
                    api_key,
                    api_base_url,
                    watcher_state,
                    db_config,
                    agent_session_id,
                )
                .map_err(ngc_from_domain_err)?;
                mutate_ok(Value::String(msg), "")
            }
            "removeLibraryFolder" => {
                if !caller.is_desktop_ipc {
                    return Err(ngc_forbidden("removeLibraryFolder is desktop-only"));
                }
                if let Some(tok) = arg_str(&args, &["compensationToken", "compensation_token"]) {
                    if tok == "folder:existing" {
                        return mutate_ok(Value::Bool(true), "");
                    }
                }
                let folder_id = arg_str(&args, &["folderId", "folder_id", "id"])
                    .or_else(|| {
                        arg_str(&args, &["compensationToken", "compensation_token"])
                            .and_then(|t| t.strip_prefix("folder:").map(str::to_owned))
                    })
                    .or_else(|| {
                        args.get("originalArguments")
                            .and_then(Value::as_object)
                            .and_then(|orig| arg_str(orig, &["path", "folderPath", "folder_path"]))
                            .map(|p| crate::db::stable_id(&format!("folder|{p}")))
                    })
                    .ok_or_else(|| ngc_invalid("folderId / folder_id / id is required"))?;
                let new_paths: Vec<PathBuf> = self
                    .handles
                    .with_db_conn(|conn| {
                        let _ = crate::db::remove_library_folder(conn, &folder_id);
                        crate::invalidate_allowed_roots_cache();
                        Ok(crate::db::get_library_folders(conn)
                            .unwrap_or_default()
                            .into_iter()
                            .map(|(_, path)| PathBuf::from(path))
                            .collect())
                    })
                    .map_err(ngc_internal)?;

                self.handles.with_watcher(|watcher_state| {
                    if let Ok(mut paths) = watcher_state.watched_paths.lock() {
                        *paths = new_paths.clone();
                    }
                    let new_watcher = if !new_paths.is_empty() {
                        self.handles.app_handle.as_ref().and_then(|app| {
                            crate::scanner::start_library_watcher(
                                app.clone(),
                                new_paths,
                                self.handles.db_path(),
                            )
                            .ok()
                        })
                    } else {
                        None
                    };
                    if let Ok(mut guard) = watcher_state.watcher.lock() {
                        *guard = new_watcher;
                    }
                });
                self.handles
                    .emit_event("library-folders-changed", json!({ "action": "remove" }));
                self.handles
                    .emit_event("library-updated", json!({ "reason": "folder_removed" }));
                mutate_ok(Value::Bool(true), "")
            }
            other => Err(ngc_invalid(format!("unknown library mutation: {other}"))),
        }
    }

    async fn subscribe(
        &self,
        request: SubscribeRequest,
        scope: CallScope,
    ) -> NgcResult<BoxStream<Event>> {
        let mut args = prost_struct_to_map(request.arguments.as_ref());
        let _caller = caller_meta_and_sanitize(&mut args)?;
        let op = strip_branch(&request.operation, "library");
        if op != "libraryUpdated" {
            return Err(ngc_invalid(format!("unknown library subscription: {op}")));
        }
        let rx = self.handles.subscribe_events();
        Ok(broadcast_events_stream(rx, scope.cancel, |ev_name, payload| {
            if crate::is_host_local_event(ev_name)
                || !matches!(
                    ev_name,
                    "library-updated"
                        | "playlists_changed"
                        | "playlist-updated"
                        | "favorites-updated"
                        | "metadata_fixed"
                        | "audio-library-updated"
                        | "library-folders-changed"
                        | "custom_presets_changed"
                        | "agent-favorite-toggled"
                        | "apply-lyrics"
                        | "lyrics-updated"
                        | "fingerprint-progress"
                        | "shazam-state"
                )
            {
                return None;
            }
            let playlist_id = if ev_name == "playlist-updated" {
                payload.as_str().map(str::to_owned).or_else(|| {
                    payload
                        .get("playlistId")
                        .or_else(|| payload.get("playlist_id"))
                        .and_then(Value::as_str)
                        .map(str::to_owned)
                })
            } else {
                None
            };
            let track_id = if matches!(
                ev_name,
                "favorites-updated" | "agent-favorite-toggled" | "apply-lyrics" | "lyrics-updated"
            ) {
                payload.as_str().map(str::to_owned).or_else(|| {
                    payload
                        .get("trackId")
                        .or_else(|| payload.get("track_id"))
                        .and_then(Value::as_str)
                        .map(str::to_owned)
                })
            } else {
                None
            };
            let detail = match &payload {
                Value::Null => None,
                Value::String(s) => Some(s.clone()),
                other => Some(other.to_string()),
            };
            Some(json!({
                "event": ev_name,
                "playlist_id": playlist_id,
                "track_id": track_id,
                "detail": detail,
                "timestamp_ms": now_unix_ms() as f64,
            }))
        }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use futures_util::StreamExt as _;
    use std::time::Duration;

    #[tokio::test]
    async fn library_subscribe_forwards_audio_library_and_ui_updates() {
        let dir = tempfile::TempDir::new().unwrap();
        let handles = OmniRuntimeHandles::for_test(dir.path()).unwrap();
        let conn = LibraryConnector::new(Arc::clone(&handles));
        let scope = CallScope::for_test(tokio::time::Instant::now() + Duration::from_secs(5));
        let cancel = scope.cancel.clone();
        let mut stream = conn
            .subscribe(
                SubscribeRequest {
                    operation: "library.libraryUpdated".to_owned(),
                    ..Default::default()
                },
                scope,
            )
            .await
            .unwrap();

        handles.emit_event("audio-position", json!([1.0, true]));
        handles.emit_event("audio-library-updated", Value::Null);
        handles.emit_event("agent-favorite-toggled", json!({ "track_id": "t-99" }));

        let ev1 = tokio::time::timeout(Duration::from_secs(2), stream.next())
            .await
            .unwrap()
            .unwrap()
            .unwrap();
        let m1 = prost_struct_to_map(ev1.payload.as_ref());
        assert_eq!(m1.get("event").and_then(Value::as_str), Some("audio-library-updated"));

        let ev2 = tokio::time::timeout(Duration::from_secs(2), stream.next())
            .await
            .unwrap()
            .unwrap()
            .unwrap();
        let m2 = prost_struct_to_map(ev2.payload.as_ref());
        assert_eq!(m2.get("event").and_then(Value::as_str), Some("agent-favorite-toggled"));
        assert_eq!(m2.get("track_id").and_then(Value::as_str), Some("t-99"));
        cancel.cancel();
    }
}
