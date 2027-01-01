#![allow(dead_code)]
use rusqlite::{params, Connection, OpenFlags, OptionalExtension, Result, Row};
use serde::{Deserialize, Serialize};
use std::path::Path;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Mutex;

/// Duration for which SQLite WAL checkpointing is deferred during bulk inserts.
const CACHE_SIZE_PAGES: i32 = -20000; // ~20 MB
const WAL_AUTOCHECKPOINT_THRESHOLD: i32 = 1000;

/// Flat track view exposed to the frontend. Kept backward-compatible with the
/// previous single-table schema so Tauri commands and the metadata scanner can
/// continue using the same struct shape.
#[derive(Serialize, Clone, Debug)]
pub struct Track {
    pub id: String,
    pub title: String,
    pub artist: String,
    pub album: String,
    pub duration: u32,
    pub cover_url: String,
    pub file_path: String, // local path OR "yt:{video_id}" for streams
    pub is_favorite: bool,
    pub play_count: u32,
    pub genre: Option<String>,
    pub source_type: SourceType,  // NEW
    pub video_id: Option<String>, // NEW: for stream tracks
    pub year: Option<u32>,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(rename_all = "lowercase")]
pub enum SourceType {
    File,
    Stream,
}

impl SourceType {
    pub fn as_str(&self) -> &'static str {
        match self {
            SourceType::File => "file",
            SourceType::Stream => "stream",
        }
    }
}

impl std::str::FromStr for SourceType {
    type Err = String;
    fn from_str(s: &str) -> std::result::Result<Self, Self::Err> {
        match s {
            "file" => Ok(SourceType::File),
            "stream" => Ok(SourceType::Stream),
            _ => Err(format!("unknown source_type: {}", s)),
        }
    }
}

impl rusqlite::types::FromSql for SourceType {
    fn column_result(value: rusqlite::types::ValueRef<'_>) -> rusqlite::types::FromSqlResult<Self> {
        let s = value.as_str()?;
        s.parse::<SourceType>().map_err(|e| {
            rusqlite::types::FromSqlError::Other(Box::new(std::io::Error::new(
                std::io::ErrorKind::InvalidData,
                e,
            )))
        })
    }
}

impl rusqlite::types::ToSql for SourceType {
    fn to_sql(&self) -> rusqlite::Result<rusqlite::types::ToSqlOutput<'_>> {
        Ok(rusqlite::types::ToSqlOutput::Borrowed(
            rusqlite::types::ValueRef::Text(self.as_str().as_bytes()),
        ))
    }
}

/// Normalized artist entity.
#[derive(Serialize, Clone, Debug)]
pub struct Artist {
    pub id: String,
    pub name: String,
    pub cover_url: Option<String>,
}

/// Normalized album entity, linked to an artist.
#[derive(Serialize, Clone, Debug)]
pub struct Album {
    pub id: String,
    pub title: String,
    pub artist_id: String,
    pub artist_name: String,
    pub year: Option<u32>,
    pub cover_url: String,
}

/// User-defined playlist.
#[derive(Serialize, Clone, Debug)]
pub struct Playlist {
    pub id: String,
    pub name: String,
    pub description: Option<String>,
    pub cover_url: String,
    pub created_at: i64,
}

/// Membership of a track within a playlist, ordered by `position`.
#[derive(Serialize, Clone, Debug)]
pub struct PlaylistTrack {
    pub playlist_id: String,
    pub track_id: String,
    pub position: u32,
}

#[derive(Serialize, Clone, Debug)]
pub struct ChatSession {
    pub id: String,
    pub title: Option<String>,
    pub updated_at: i64,
}

#[derive(Serialize, Clone, Debug)]
pub struct ChatMessageRec {
    pub id: String,
    pub session_id: String,
    pub role: String,
    pub content: String,
    pub created_at: i64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub metadata_json: Option<String>,
}

#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct TrajectoryEventRec {
    pub id: i64,
    pub session_id: String,
    pub turn_id: String,
    pub seq: u32,
    pub event_type: String,
    pub payload_json: String,
    pub created_at: i64,
}

#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct UndoLogEntry {
    pub id: i64,
    pub session_id: String,
    pub action_kind: String,
    pub description: String,
    pub undo_payload_json: String,
    pub undone: bool,
    pub created_at: i64,
}

#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct EqPreset {
    pub id: String,
    pub name: String,
    pub gains: Vec<f32>,
    pub is_custom: bool,
}

#[derive(Serialize, Clone, Debug)]
pub struct AgentMemory {
    pub id: String,
    pub r#type: String,
    pub content: String,
    pub created_at: i64,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct TrackLyrics {
    pub track_id: String,
    pub title: Option<String>,
    pub artist: Option<String>,
    pub lrc_content: String,
    pub source: String,
    pub synced_at: i64,
    pub matched_title: Option<String>,
    pub matched_artist: Option<String>,
    pub lrclib_id: Option<i64>,
    pub matcher_version: i64,
}

pub const DEFAULT_READ_POOL_SIZE: usize = 4;

/// A thread-safe pool of read-only SQLite WAL connections.
pub struct ReadOnlyPool {
    connections: Vec<Mutex<Connection>>,
    next_idx: AtomicUsize,
}

impl ReadOnlyPool {
    pub fn empty() -> Self {
        Self {
            connections: Vec::new(),
            next_idx: AtomicUsize::new(0),
        }
    }

    pub fn new(path: &Path, size: usize) -> Result<Self> {
        let mut connections = Vec::with_capacity(size);
        for _ in 0..size {
            let conn = open_read_connection(path)?;
            connections.push(Mutex::new(conn));
        }
        Ok(Self {
            connections,
            next_idx: AtomicUsize::new(0),
        })
    }

    pub fn len(&self) -> usize {
        self.connections.len()
    }

    pub fn is_empty(&self) -> bool {
        self.connections.is_empty()
    }

    pub fn acquire(&self) -> Result<std::sync::MutexGuard<'_, Connection>, crate::error::AppError> {
        if self.connections.is_empty() {
            return Err(crate::error::AppError::Generic("Read pool is empty".to_string()));
        }

        let len = self.connections.len();
        let start = self.next_idx.load(Ordering::Relaxed);

        // Opportunistic try_lock scan
        for i in 0..len {
            let idx = (start + i) % len;
            if let Ok(guard) = self.connections[idx].try_lock() {
                self.next_idx.store((idx + 1) % len, Ordering::Relaxed);
                return Ok(guard);
            }
        }

        // All busy: round-robin block
        let idx = self.next_idx.fetch_add(1, Ordering::Relaxed) % len;
        self.connections[idx]
            .lock()
            .map_err(crate::error::lock_err)
    }
}

/// Open a read-only SQLite connection configured for concurrent WAL queries.
pub fn open_read_connection(path: &Path) -> Result<Connection> {
    let flags = OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_URI;
    let conn = Connection::open_with_flags(path, flags)?;
    conn.execute_batch(&format!(
        "PRAGMA query_only = ON;
         PRAGMA busy_timeout = 5000;
         PRAGMA foreign_keys = ON;
         PRAGMA synchronous = NORMAL;
         PRAGMA temp_store = MEMORY;
         PRAGMA cache_size = {};",
        CACHE_SIZE_PAGES
    ))?;
    Ok(conn)
}

/// Application-managed database handle containing a primary writer connection
/// and a pool of concurrent read-only WAL connections.
pub struct DbState {
    pub conn: Mutex<Connection>,
    pub readers: ReadOnlyPool,
}

impl DbState {
    pub fn new(conn: Connection, readers: ReadOnlyPool) -> Self {
        Self {
            conn: Mutex::new(conn),
            readers,
        }
    }

    pub fn single(conn: Connection) -> Self {
        Self {
            conn: Mutex::new(conn),
            readers: ReadOnlyPool::empty(),
        }
    }

    pub fn open(path: &Path, read_pool_size: usize) -> Result<Self> {
        let conn = open_db(path)?;
        let readers = ReadOnlyPool::new(path, read_pool_size)?;
        Ok(Self {
            conn: Mutex::new(conn),
            readers,
        })
    }

    pub fn reader(&self) -> Result<std::sync::MutexGuard<'_, Connection>, crate::error::AppError> {
        if self.readers.is_empty() {
            self.conn.lock().map_err(crate::error::lock_err)
        } else {
            self.readers.acquire()
        }
    }

    pub fn writer(&self) -> Result<std::sync::MutexGuard<'_, Connection>, crate::error::AppError> {
        self.conn.lock().map_err(crate::error::lock_err)
    }
}

/// Open (or create) the SQLite library at `path` and run migrations.
pub fn open_db(path: &Path) -> Result<Connection> {
    let conn = Connection::open(path)?;
    optimize_connection(&conn)?;
    init_db(&conn)?;
    Ok(conn)
}

/// Tweak SQLite pragmas for a read-heavy local media library with bursts of
/// scanner writes.
fn optimize_connection(conn: &Connection) -> Result<()> {
    conn.execute_batch(&format!(
        "PRAGMA journal_mode = WAL;
         PRAGMA busy_timeout = 5000;
         PRAGMA foreign_keys = ON;
         PRAGMA synchronous = NORMAL;
         PRAGMA temp_store = MEMORY;
         PRAGMA cache_size = {};
         PRAGMA wal_autocheckpoint = {};",
        CACHE_SIZE_PAGES, WAL_AUTOCHECKPOINT_THRESHOLD
    ))?;
    Ok(())
}

/// Create the normalized schema, supporting indexes, FTS5 virtual table, and
/// triggers that keep the FTS index in sync with the normalized tracks table.
pub fn init_db(conn: &Connection) -> Result<()> {
    conn.execute_batch(
        "CREATE TABLE IF NOT EXISTS artists (
            id TEXT PRIMARY KEY,
            name TEXT NOT NULL UNIQUE
        );

        CREATE TABLE IF NOT EXISTS albums (
            id TEXT PRIMARY KEY,
            title TEXT NOT NULL,
            artist_id TEXT NOT NULL,
            year INTEGER,
            cover_url TEXT NOT NULL DEFAULT '',
            FOREIGN KEY (artist_id) REFERENCES artists(id) ON DELETE CASCADE,
            UNIQUE(title, artist_id)
        );

        CREATE INDEX IF NOT EXISTS idx_albums_artist ON albums(artist_id);

        CREATE TABLE IF NOT EXISTS tracks (
            id TEXT PRIMARY KEY,
            title TEXT NOT NULL,
            album_id TEXT NOT NULL,
            duration INTEGER NOT NULL,
            file_path TEXT NOT NULL,
            cover_url TEXT NOT NULL DEFAULT '',
            genre TEXT,
            source_type TEXT NOT NULL DEFAULT 'file',
            video_id TEXT,
            fingerprint TEXT,
            fingerprint_status TEXT NOT NULL DEFAULT 'pending',
            FOREIGN KEY (album_id) REFERENCES albums(id) ON DELETE CASCADE
        );

        CREATE INDEX IF NOT EXISTS idx_tracks_album ON tracks(album_id);
        CREATE INDEX IF NOT EXISTS idx_tracks_file_path ON tracks(file_path);
        CREATE INDEX IF NOT EXISTS idx_tracks_fingerprint ON tracks(fingerprint);

        CREATE TABLE IF NOT EXISTS track_sources (
            track_id TEXT NOT NULL,
            file_path TEXT NOT NULL UNIQUE,
            PRIMARY KEY (track_id, file_path),
            FOREIGN KEY (track_id) REFERENCES tracks(id) ON DELETE CASCADE
        );

        CREATE TABLE IF NOT EXISTS track_artists (
            track_id TEXT NOT NULL,
            artist_id TEXT NOT NULL,
            PRIMARY KEY (track_id, artist_id),
            FOREIGN KEY (track_id) REFERENCES tracks(id) ON DELETE CASCADE,
            FOREIGN KEY (artist_id) REFERENCES artists(id) ON DELETE CASCADE
        );

        CREATE INDEX IF NOT EXISTS idx_track_artists_artist ON track_artists(artist_id);

        CREATE TABLE IF NOT EXISTS playlists (
            id TEXT PRIMARY KEY,
            name TEXT NOT NULL,
            description TEXT,
            cover_url TEXT NOT NULL DEFAULT '',
            created_at INTEGER NOT NULL DEFAULT (strftime('%s', 'now'))
        );

        CREATE TABLE IF NOT EXISTS playlist_tracks (
            playlist_id TEXT NOT NULL,
            track_id TEXT NOT NULL,
            position INTEGER NOT NULL,
            PRIMARY KEY (playlist_id, track_id),
            FOREIGN KEY (playlist_id) REFERENCES playlists(id) ON DELETE CASCADE,
            FOREIGN KEY (track_id) REFERENCES tracks(id) ON DELETE CASCADE,
            UNIQUE(playlist_id, position)
        );

        CREATE INDEX IF NOT EXISTS idx_playlist_tracks_playlist ON playlist_tracks(playlist_id);
        CREATE INDEX IF NOT EXISTS idx_playlist_tracks_track ON playlist_tracks(track_id);
        
        CREATE TABLE IF NOT EXISTS playback_history (
            id INTEGER PRIMARY KEY AUTOINCREMENT,
            track_id TEXT NOT NULL,
            played_at INTEGER NOT NULL,
            FOREIGN KEY (track_id) REFERENCES tracks(id) ON DELETE CASCADE
        );
        CREATE INDEX IF NOT EXISTS idx_playback_history_time ON playback_history(played_at DESC);
        
        CREATE TABLE IF NOT EXISTS library_folders (
            id TEXT PRIMARY KEY,
            path TEXT NOT NULL UNIQUE
        );
        
        -- FTS5 virtual table for lightning-fast track/artist/album/genre search.
        CREATE VIRTUAL TABLE IF NOT EXISTS tracks_fts USING fts5(
            title, artist, album, genre,
            content_rowid='rowid',
            tokenize='porter unicode61 remove_diacritics 1'
        );
        
        -- Keep FTS index in sync when tracks are inserted, updated, or deleted.
        CREATE TRIGGER IF NOT EXISTS tracks_ai_fts AFTER INSERT ON tracks
        BEGIN
            INSERT INTO tracks_fts(rowid, title, artist, album, genre)
            SELECT NEW.rowid, NEW.title, a.name, al.title, NEW.genre
            FROM artists a
            JOIN albums al ON al.id = NEW.album_id AND al.artist_id = a.id;
        END;

        CREATE TRIGGER IF NOT EXISTS tracks_ad_fts AFTER DELETE ON tracks
        BEGIN
            DELETE FROM tracks_fts WHERE rowid = OLD.rowid;
        END;

        CREATE TRIGGER IF NOT EXISTS tracks_au_fts AFTER UPDATE OF title, album_id, genre ON tracks
        BEGIN
            DELETE FROM tracks_fts WHERE rowid = OLD.rowid;
            
            INSERT INTO tracks_fts(rowid, title, artist, album, genre)
            SELECT NEW.rowid, NEW.title, a.name, al.title, NEW.genre
            FROM artists a
            JOIN albums al ON al.id = NEW.album_id AND al.artist_id = a.id;
        END;",
    )?;

    let _ = conn.execute(
        "ALTER TABLE tracks ADD COLUMN is_favorite INTEGER NOT NULL DEFAULT 0",
        [],
    );
    let _ = conn.execute(
        "ALTER TABLE tracks ADD COLUMN play_count INTEGER NOT NULL DEFAULT 0",
        [],
    );
    let _ = conn.execute("ALTER TABLE tracks ADD COLUMN genre TEXT", []);
    let _ = conn.execute(
        "ALTER TABLE playlists ADD COLUMN cover_url TEXT NOT NULL DEFAULT ''",
        [],
    );
    let _ = conn.execute(
        "ALTER TABLE tracks ADD COLUMN source_type TEXT NOT NULL DEFAULT 'file'",
        [],
    );
    let _ = conn.execute("ALTER TABLE tracks ADD COLUMN video_id TEXT", []);
    let _ = conn.execute(
        "ALTER TABLE tracks ADD COLUMN in_library INTEGER NOT NULL DEFAULT 0",
        [],
    );
    let _ = conn.execute(
        "UPDATE tracks SET in_library = 1 WHERE source_type != 'stream' AND in_library = 0",
        [],
    );

    // Older databases had a 3-column `tracks_fts`. Migrating a virtual table
    // means dropping and recreating it, but doing that unconditionally meant
    // re-indexing the ENTIRE library on every single launch. Only rebuild when
    // the existing index does not already have the expected columns.
    let fts_columns: Vec<String> = conn
        .prepare("PRAGMA table_info(tracks_fts)")
        .and_then(|mut stmt| {
            stmt.query_map([], |row| row.get::<_, String>(1))?
                .collect::<Result<Vec<String>>>()
        })
        .unwrap_or_default();
    let fts_is_current = fts_columns
        == ["title", "artist", "album", "genre"]
            .map(String::from)
            .to_vec();

    if !fts_is_current {
        log::info!("Rebuilding tracks_fts index (schema migration)");
        let _ = conn.execute_batch(
            "
        DROP TRIGGER IF EXISTS tracks_ai_fts;
        DROP TRIGGER IF EXISTS tracks_ad_fts;
        DROP TRIGGER IF EXISTS tracks_au_fts;
        DROP TABLE IF EXISTS tracks_fts;
        
        CREATE VIRTUAL TABLE tracks_fts USING fts5(
            title, artist, album, genre,
            content_rowid='rowid',
            tokenize='porter unicode61 remove_diacritics 1'
        );
        
        CREATE TRIGGER tracks_ai_fts AFTER INSERT ON tracks
        BEGIN
            INSERT INTO tracks_fts(rowid, title, artist, album, genre)
            SELECT NEW.rowid, NEW.title, a.name, al.title, NEW.genre
            FROM artists a
            JOIN albums al ON al.id = NEW.album_id AND al.artist_id = a.id;
        END;

        CREATE TRIGGER tracks_ad_fts AFTER DELETE ON tracks
        BEGIN
            DELETE FROM tracks_fts WHERE rowid = OLD.rowid;
        END;

        CREATE TRIGGER tracks_au_fts AFTER UPDATE OF title, album_id, genre ON tracks
        BEGIN
            DELETE FROM tracks_fts WHERE rowid = OLD.rowid;
            
            INSERT INTO tracks_fts(rowid, title, artist, album, genre)
            SELECT NEW.rowid, NEW.title, a.name, al.title, NEW.genre
            FROM artists a
            JOIN albums al ON al.id = NEW.album_id AND al.artist_id = a.id;
        END;
        
        INSERT INTO tracks_fts(rowid, title, artist, album, genre)
        SELECT t.rowid, t.title, a.name, al.title, t.genre
        FROM tracks t
        JOIN albums al ON al.id = t.album_id
        JOIN artists a ON a.id = al.artist_id;
    ",
        );
    }

    // Self-heal corrupt non-video/zero-duration stream rows and stale unengaged search placeholders
    // (must run after playlist_tracks / room_queue / playback_history tables exist).
    let _ = cleanup_corrupt_and_unengaged_streams(conn);

    // Vectorless RAG & Context Memory Migrations
    let _ = conn.execute_batch(
        "
        CREATE TABLE IF NOT EXISTS chat_sessions (
            id TEXT PRIMARY KEY,
            title TEXT,
            updated_at INTEGER NOT NULL DEFAULT (strftime('%s', 'now')),
            owner_device_id TEXT NOT NULL DEFAULT 'desktop'
        );

        CREATE TABLE IF NOT EXISTS chat_messages (
            id TEXT PRIMARY KEY,
            session_id TEXT NOT NULL,
            role TEXT NOT NULL,
            content TEXT NOT NULL,
            created_at INTEGER NOT NULL DEFAULT (strftime('%s', 'now')),
            FOREIGN KEY (session_id) REFERENCES chat_sessions(id) ON DELETE CASCADE
        );

        CREATE INDEX IF NOT EXISTS idx_chat_messages_session ON chat_messages(session_id);

        CREATE TABLE IF NOT EXISTS paired_devices (
            id TEXT PRIMARY KEY,
            name TEXT NOT NULL,
            token_hash TEXT NOT NULL,
            permission_level TEXT NOT NULL DEFAULT 'read',
            created_at INTEGER NOT NULL DEFAULT (strftime('%s', 'now')),
            last_seen_at INTEGER
        );

        CREATE INDEX IF NOT EXISTS idx_paired_devices_token_hash ON paired_devices(token_hash);

        DROP VIEW IF EXISTS devices;
        CREATE VIEW devices AS
        SELECT id, name, name AS device_name, token_hash, permission_level, created_at, last_seen_at
        FROM paired_devices;

        CREATE TABLE IF NOT EXISTS agent_memory (
            id TEXT PRIMARY KEY,
            type TEXT NOT NULL,
            content TEXT NOT NULL,
            created_at INTEGER NOT NULL DEFAULT (strftime('%s', 'now'))
        );

        CREATE VIRTUAL TABLE IF NOT EXISTS agent_memory_fts USING fts5(
            content,
            content_rowid='rowid',
            tokenize='porter unicode61 remove_diacritics 1'
        );

        CREATE TRIGGER IF NOT EXISTS agent_memory_ai_fts AFTER INSERT ON agent_memory
        BEGIN
            INSERT INTO agent_memory_fts(rowid, content) VALUES (NEW.rowid, NEW.content);
        END;

        -- Confirmed YouTube-stream -> local-file matches. Previously this lived
        -- only in a process-local HashMap, so every restart re-ran the ~20s
        -- fingerprint analysis for tracks already known to exist offline.
        CREATE TABLE IF NOT EXISTS stream_matches (
            video_id TEXT PRIMARY KEY,
            track_id TEXT NOT NULL,
            offset_seconds REAL NOT NULL DEFAULT 0,
            created_at INTEGER NOT NULL DEFAULT (strftime('%s', 'now')),
            FOREIGN KEY (track_id) REFERENCES tracks(id) ON DELETE CASCADE
        );

        CREATE TABLE IF NOT EXISTS eq_presets (
            id TEXT PRIMARY KEY,
            name TEXT NOT NULL,
            gains TEXT NOT NULL, -- JSON array of 10 floats
            is_custom INTEGER NOT NULL DEFAULT 1
        );

        CREATE TABLE IF NOT EXISTS track_eq_cache (
            track_id TEXT PRIMARY KEY,
            bands TEXT NOT NULL,
            created_at INTEGER NOT NULL DEFAULT (strftime('%s', 'now'))
        );
        CREATE INDEX IF NOT EXISTS idx_track_eq_cache_created ON track_eq_cache(created_at DESC);
        CREATE TRIGGER IF NOT EXISTS agent_memory_ad_fts AFTER DELETE ON agent_memory
        BEGIN
            DELETE FROM agent_memory_fts WHERE rowid = OLD.rowid;
        END;

        CREATE TRIGGER IF NOT EXISTS agent_memory_au_fts AFTER UPDATE OF content ON agent_memory
        BEGIN
            DELETE FROM agent_memory_fts WHERE rowid = OLD.rowid;
            INSERT INTO agent_memory_fts(rowid, content) VALUES (NEW.rowid, NEW.content);
        END;

        -- DeepSeek-Harness style append-only trajectory event log per session turn
        CREATE TABLE IF NOT EXISTS agent_trajectory_events (
            id INTEGER PRIMARY KEY AUTOINCREMENT,
            session_id TEXT NOT NULL,
            turn_id TEXT NOT NULL,
            seq INTEGER NOT NULL,
            event_type TEXT NOT NULL,
            payload_json TEXT NOT NULL,
            created_at INTEGER NOT NULL DEFAULT (strftime('%s', 'now'))
        );
        CREATE INDEX IF NOT EXISTS idx_trajectory_session ON agent_trajectory_events(session_id, id ASC);

        -- Cordis / DeepSeek-Harness style reversible action undo log
        CREATE TABLE IF NOT EXISTS agent_undo_log (
            id INTEGER PRIMARY KEY AUTOINCREMENT,
            session_id TEXT NOT NULL DEFAULT '',
            action_kind TEXT NOT NULL,
            description TEXT NOT NULL,
            undo_payload_json TEXT NOT NULL,
            undone INTEGER NOT NULL DEFAULT 0,
            created_at INTEGER NOT NULL DEFAULT (strftime('%s', 'now'))
        );
        CREATE INDEX IF NOT EXISTS idx_undo_log_active ON agent_undo_log(undone, id DESC);

        CREATE TABLE IF NOT EXISTS track_lyrics (
            track_id TEXT PRIMARY KEY,
            title TEXT,
            artist TEXT,
            lrc_content TEXT NOT NULL,
            source TEXT NOT NULL,
            synced_at INTEGER NOT NULL,
            matched_title TEXT,
            matched_artist TEXT,
            lrclib_id INTEGER,
            matcher_version INTEGER NOT NULL DEFAULT 1
        );
        CREATE INDEX IF NOT EXISTS idx_track_lyrics_title_artist ON track_lyrics(title, artist);

        CREATE TABLE IF NOT EXISTS rooms (
            id TEXT PRIMARY KEY,
            name TEXT NOT NULL,
            description TEXT DEFAULT '',
            visibility TEXT NOT NULL DEFAULT 'public',
            password_hash TEXT,
            owner_device_id TEXT NOT NULL,
            owner_name TEXT NOT NULL DEFAULT '',
            cover_url TEXT NOT NULL DEFAULT '',
            max_members INTEGER NOT NULL DEFAULT 0,
            playback_mode TEXT NOT NULL DEFAULT 'sync',
            created_at INTEGER NOT NULL DEFAULT (strftime('%s', 'now')),
            is_pinned INTEGER NOT NULL DEFAULT 0,
            repeat_mode TEXT NOT NULL DEFAULT 'off',
            sync_volume INTEGER NOT NULL DEFAULT 0,
            auto_play_queue INTEGER NOT NULL DEFAULT 0,
            request_policy TEXT NOT NULL DEFAULT 'approval',
            creator_device_id TEXT NOT NULL DEFAULT '',
            creator_secret_hash TEXT,
            linked_playlist_id TEXT
        );

        CREATE TABLE IF NOT EXISTS room_queue (
            room_id TEXT NOT NULL,
            track_id TEXT NOT NULL,
            position INTEGER NOT NULL,
            added_by TEXT NOT NULL DEFAULT '',
            added_at INTEGER NOT NULL DEFAULT (strftime('%s', 'now')),
            requester_name TEXT NOT NULL DEFAULT '',
            note TEXT NOT NULL DEFAULT '',
            PRIMARY KEY (room_id, position),
            FOREIGN KEY (room_id) REFERENCES rooms(id) ON DELETE CASCADE,
            FOREIGN KEY (track_id) REFERENCES tracks(id) ON DELETE CASCADE
        );
        CREATE INDEX IF NOT EXISTS idx_room_queue_room ON room_queue(room_id);

        CREATE TABLE IF NOT EXISTS room_requests (
            id TEXT PRIMARY KEY,
            room_id TEXT NOT NULL,
            track_id TEXT NOT NULL,
            requested_by TEXT NOT NULL,
            requester_name TEXT NOT NULL DEFAULT '',
            note TEXT NOT NULL DEFAULT '',
            upvotes_json TEXT NOT NULL DEFAULT '[]',
            created_at INTEGER NOT NULL DEFAULT (strftime('%s', 'now')),
            FOREIGN KEY (room_id) REFERENCES rooms(id) ON DELETE CASCADE,
            FOREIGN KEY (track_id) REFERENCES tracks(id) ON DELETE CASCADE
        );
        CREATE INDEX IF NOT EXISTS idx_room_requests_room ON room_requests(room_id);
        ",
    );

    let _ = conn.execute(
        "ALTER TABLE chat_messages ADD COLUMN metadata_json TEXT",
        [],
    );
    let _ = conn.execute(
        "ALTER TABLE chat_sessions ADD COLUMN owner_device_id TEXT NOT NULL DEFAULT 'desktop'",
        [],
    );
    let _ = conn.execute(
        "CREATE INDEX IF NOT EXISTS idx_chat_sessions_owner ON chat_sessions(owner_device_id, updated_at DESC)",
        [],
    );
    let _ = conn.execute(
        "ALTER TABLE rooms ADD COLUMN is_pinned INTEGER NOT NULL DEFAULT 0",
        [],
    );
    let _ = conn.execute("ALTER TABLE track_lyrics ADD COLUMN matched_title TEXT", []);
    let _ = conn.execute("ALTER TABLE track_lyrics ADD COLUMN matched_artist TEXT", []);
    let _ = conn.execute("ALTER TABLE track_lyrics ADD COLUMN lrclib_id INTEGER", []);
    let _ = conn.execute(
        "ALTER TABLE track_lyrics ADD COLUMN matcher_version INTEGER NOT NULL DEFAULT 1",
        [],
    );
    let _ = conn.execute(
        "ALTER TABLE rooms ADD COLUMN repeat_mode TEXT NOT NULL DEFAULT 'off'",
        [],
    );
    let _ = conn.execute(
        "ALTER TABLE rooms ADD COLUMN sync_volume INTEGER NOT NULL DEFAULT 0",
        [],
    );
    let _ = conn.execute(
        "ALTER TABLE rooms ADD COLUMN auto_play_queue INTEGER NOT NULL DEFAULT 0",
        [],
    );
    let _ = conn.execute(
        "ALTER TABLE rooms ADD COLUMN request_policy TEXT NOT NULL DEFAULT 'approval'",
        [],
    );
    let _ = conn.execute(
        "ALTER TABLE rooms ADD COLUMN creator_device_id TEXT NOT NULL DEFAULT ''",
        [],
    );
    let _ = conn.execute(
        "ALTER TABLE rooms ADD COLUMN creator_secret_hash TEXT",
        [],
    );
    let _ = conn.execute(
        "ALTER TABLE rooms ADD COLUMN linked_playlist_id TEXT",
        [],
    );
    let _ = conn.execute(
        "ALTER TABLE room_queue ADD COLUMN requester_name TEXT NOT NULL DEFAULT ''",
        [],
    );
    let _ = conn.execute(
        "ALTER TABLE room_queue ADD COLUMN note TEXT NOT NULL DEFAULT ''",
        [],
    );

    Ok(())
}
/// Insert or replace a track while maintaining normalized artist/album rows.
///
/// The scanner still passes a flat `Track`, so this function maps the
/// denormalized fields into `artists` → `albums` → `tracks` and updates FTS5
/// via triggers.
pub fn insert_track(conn: &Connection, track: &Track) -> Result<()> {
    let tx = conn.unchecked_transaction()?;

    // Parse multiple artists (e.g. "DJ Snake ft. Justin Bieber")
    let separators = [", ", " & ", " ft. ", " feat. ", " and "];
    let mut parsed_artists = vec![track.artist.as_str()];
    for sep in separators.iter() {
        let mut new_parsed = Vec::new();
        for artist_str in parsed_artists {
            // Case-insensitive split would be better, but standard split is exact match.
            // For now, exact match with common separators is usually enough for well-formatted metadata.
            new_parsed.extend(artist_str.split(sep));
        }
        parsed_artists = new_parsed;
    }

    let mut final_artists = Vec::new();
    for a in parsed_artists {
        let trimmed = a.trim();
        if !trimmed.is_empty() && !final_artists.contains(&trimmed) {
            final_artists.push(trimmed);
        }
    }

    if final_artists.is_empty() {
        // `track.artist` is empty/whitespace here, which would create a
        // nameless artist row that every untagged file then collides on.
        final_artists.push("Unknown Artist");
    }

    let primary_artist_name = final_artists[0];

    // 1. Ensure artists exist and collect IDs.
    let mut artist_ids = Vec::new();
    for artist_name in &final_artists {
        let artist_id = stable_id(artist_name);
        tx.execute(
            "INSERT OR IGNORE INTO artists (id, name) VALUES (?1, ?2)",
            params![&artist_id, artist_name],
        )?;
        artist_ids.push(artist_id);
    }

    // 2. Ensure album exists (using primary artist).
    let primary_artist_id = &artist_ids[0];
    let album_id = stable_id(&format!("{}|{}", primary_artist_name, track.album));
    tx.execute(
        "INSERT INTO albums (id, title, artist_id, cover_url, year)
         VALUES (?1, ?2, ?3, ?4, ?5)
         ON CONFLICT(title, artist_id) DO UPDATE SET
             year = COALESCE(excluded.year, albums.year),
             cover_url = CASE WHEN albums.cover_url = '' THEN excluded.cover_url ELSE albums.cover_url END",
        params![&album_id, &track.album, primary_artist_id, &track.cover_url, &track.year],
    )?;

    if let Some(y) = track.year {
        tx.execute(
            "UPDATE albums SET year = ?1 WHERE id = ?2",
            params![y, &album_id],
        )?;
    }

    // 3. Resolve actual track_id via track_sources to handle multi-source duplicates
    let mut actual_track_id = track.id.clone();
    let mut existing_track_id: Option<String> = tx
        .query_row(
            "SELECT track_id FROM track_sources WHERE file_path = ?1",
            params![&track.file_path],
            |row| row.get(0),
        )
        .optional()?;

    if existing_track_id.is_none() {
        // Fallback: check by exact title and album_id (which includes primary artist).
        // This prevents duplicates between YouTube streams (yt:id) and local downloaded files.
        existing_track_id = tx
            .query_row(
                "SELECT id FROM tracks WHERE title = ?1 AND album_id = ?2 COLLATE NOCASE",
                params![&track.title, &album_id],
                |row| row.get(0),
            )
            .optional()?;
    }

    let initial_in_library: i32 = if track.source_type == SourceType::File { 1 } else { 0 };
    if let Some(existing_id) = existing_track_id {
        actual_track_id = existing_id;
        // Update existing track metadata.
        // If the new track is a 'file', it takes precedence over a 'stream' source type.
        // Never downgrade `in_library` from 1 back to 0 when refreshing metadata.
        tx.execute(
            "UPDATE tracks SET
                title = ?1,
                album_id = ?2,
                duration = CASE WHEN duration = 0 THEN ?3 ELSE duration END,
                cover_url = CASE WHEN ?4 != '' THEN ?4 ELSE cover_url END,
                genre = CASE WHEN ?5 != '' THEN ?5 ELSE genre END,
                source_type = CASE WHEN ?6 = 'file' THEN 'file' ELSE source_type END,
                video_id = COALESCE(?7, video_id),
                file_path = CASE WHEN ?6 = 'file' THEN ?9 ELSE file_path END,
                in_library = CASE WHEN in_library = 1 OR ?10 = 1 THEN 1 ELSE 0 END
             WHERE id = ?8",
            params![
                &track.title,
                &album_id,
                track.duration,
                &track.cover_url,
                &track.genre,
                &track.source_type.as_str(),
                &track.video_id,
                &actual_track_id,
                &track.file_path,
                initial_in_library
            ],
        )?;
    } else {
        // Insert new track
        tx.execute(
            "INSERT INTO tracks (id, title, album_id, duration, file_path, cover_url, genre, source_type, video_id, fingerprint_status, in_library)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, 'pending', ?10)",
            params![
                &actual_track_id,
                &track.title,
                &album_id,
                track.duration,
                &track.file_path,
                &track.cover_url,
                &track.genre,
                &track.source_type,
                &track.video_id,
                initial_in_library
            ],
        )?;
    }

    // 4. Ensure track_sources is populated
    tx.execute(
        "INSERT OR IGNORE INTO track_sources (track_id, file_path) VALUES (?1, ?2)",
        params![&actual_track_id, &track.file_path],
    )?;

    // 5. Update track_artists links using the resolved id.
    tx.execute(
        "DELETE FROM track_artists WHERE track_id = ?1",
        params![&actual_track_id],
    )?;
    for artist_id in artist_ids {
        tx.execute(
            "INSERT INTO track_artists (track_id, artist_id) VALUES (?1, ?2)",
            params![&actual_track_id, &artist_id],
        )?;
    }

    tx.commit()?;
    Ok(())
}

/// Update just the genre for a specific track.
pub fn update_track_genre(conn: &Connection, track_id: &str, genre: &str) -> Result<()> {
    conn.execute(
        "UPDATE tracks SET genre = ?1 WHERE id = ?2",
        params![genre, track_id],
    )?;
    Ok(())
}

const VISIBLE_LIBRARY_TRACK_SQL: &str = "(t.source_type != 'stream' OR (
    t.video_id IS NOT NULL
    AND t.duration > 0
    AND t.video_id NOT LIKE 'RD%'
    AND t.video_id NOT LIKE 'PL%'
    AND t.video_id NOT LIKE 'OLAK5uy_%'
    AND t.video_id NOT LIKE 'UC%'
    AND (
        t.in_library = 1
        OR t.play_count > 0
        OR t.is_favorite != 0
        OR EXISTS (SELECT 1 FROM playlist_tracks pt WHERE pt.track_id = t.id)
        OR EXISTS (SELECT 1 FROM room_queue rq WHERE rq.track_id = t.id)
    )
))";

/// Mark a track as explicitly added/engaged so it stays visible in Library and AI Spaces.
pub fn mark_track_in_library(conn: &Connection, track_id: &str) -> Result<()> {
    conn.execute(
        "UPDATE tracks SET in_library = 1 WHERE id = ?1",
        params![track_id],
    )?;
    Ok(())
}

/// Remove corrupt non-video/zero-duration stream rows (`RD...`, `PL...`, `OLAK5uy_...`, `UC...`)
/// and unengaged background search/mix placeholders, then prune orphaned albums/artists.
pub fn cleanup_corrupt_and_unengaged_streams(conn: &Connection) -> Result<usize> {
    let corrupt = conn.execute(
        "DELETE FROM tracks
         WHERE source_type = 'stream'
           AND (
             video_id IS NULL
             OR LENGTH(video_id) != 11
             OR video_id LIKE 'RD%'
             OR video_id LIKE 'PL%'
             OR video_id LIKE 'OLAK5uy_%'
             OR video_id LIKE 'UC%'
             OR duration <= 0
           )
           AND is_favorite = 0
           AND NOT EXISTS (SELECT 1 FROM playlist_tracks pt WHERE pt.track_id = tracks.id)
           AND NOT EXISTS (SELECT 1 FROM room_queue rq WHERE rq.track_id = tracks.id)",
        [],
    )?;
    let stale = conn.execute(
        "DELETE FROM tracks
         WHERE source_type = 'stream'
           AND in_library = 0
           AND play_count = 0
           AND is_favorite = 0
           AND NOT EXISTS (SELECT 1 FROM playlist_tracks pt WHERE pt.track_id = tracks.id)
           AND NOT EXISTS (SELECT 1 FROM room_queue rq WHERE rq.track_id = tracks.id)
           AND NOT EXISTS (SELECT 1 FROM playback_history ph WHERE ph.track_id = tracks.id)",
        [],
    )?;
    let total = corrupt + stale;
    if total > 0 {
        let _ = clean_orphans(conn);
        log::info!(
            "Cleaned {total} YouTube stream rows ({corrupt} corrupt/non-video, {stale} unengaged search placeholders)"
        );
    }
    Ok(total)
}

/// Return every library track as the flat `Track` struct the frontend expects.
///
/// Unengaged `stream` rows inserted solely as FK placeholders (e.g. background
/// search or `youtube_mix` autoplay candidates with `in_library = 0`, `play_count = 0`,
/// `is_favorite = 0`, and no playlist/room membership) as well as corrupt non-video IDs
/// are excluded from Library, Daily Mix, AI Spaces, and search results.
pub fn get_all_tracks(conn: &Connection) -> Result<Vec<Track>> {
    let sql = format!(
        "SELECT t.id, t.title, t.duration, al.cover_url as cover_url, t.file_path,
                (SELECT GROUP_CONCAT(a2.name, ', ') FROM track_artists ta2 JOIN artists a2 ON ta2.artist_id = a2.id WHERE ta2.track_id = t.id) AS artist, al.title AS album, t.is_favorite, t.play_count, t.genre,
                t.source_type, t.video_id
         FROM tracks t
         JOIN albums al ON al.id = t.album_id
         JOIN artists a ON a.id = al.artist_id
         WHERE {VISIBLE_LIBRARY_TRACK_SQL}
         ORDER BY a.name, al.title, t.title"
    );
    let mut stmt = conn.prepare(&sql)?;
    let result: Result<Vec<_>, _> = stmt.query_map([], track_row_mapper)?.collect();
    result
}

/// Return tracks matching a genre (case-insensitive), falling back to title/artist matches if genre tags are missing.
pub fn get_tracks_by_genre(conn: &Connection, genre: &str) -> rusqlite::Result<Vec<Track>> {
    let pattern = format!("%{}%", genre);
    let sql = format!(
        "SELECT t.id, t.title, t.duration, al.cover_url as cover_url, t.file_path,
                (SELECT GROUP_CONCAT(a2.name, ', ') FROM track_artists ta2 JOIN artists a2 ON ta2.artist_id = a2.id WHERE ta2.track_id = t.id) AS artist, al.title AS album, t.is_favorite, t.play_count, t.genre,
                t.source_type, t.video_id
         FROM tracks t
         JOIN albums al ON al.id = t.album_id
         JOIN artists a ON a.id = al.artist_id
         WHERE {VISIBLE_LIBRARY_TRACK_SQL}
           AND (t.genre LIKE ?1 COLLATE NOCASE
            OR t.title LIKE ?1 COLLATE NOCASE
            OR a.name LIKE ?1 COLLATE NOCASE
            OR al.title LIKE ?1 COLLATE NOCASE)
         ORDER BY
            CASE WHEN t.genre LIKE ?1 COLLATE NOCASE THEN 1 ELSE 2 END,
            t.play_count DESC,
            t.title COLLATE NOCASE
         LIMIT 200"
    );
    let mut stmt = conn.prepare(&sql)?;
    let result: Result<Vec<_>, _> = stmt
        .query_map(params![pattern], track_row_mapper)?
        .collect();
    result
}

/// Search tracks across title, artist, and album using the FTS5 index.
///
/// The query is escaped to prevent syntax errors from user input. An empty
/// query returns all tracks.
pub fn search_tracks(conn: &Connection, query: &str) -> Result<Vec<Track>> {
    let trimmed = query.trim();
    if trimmed.is_empty() {
        return get_all_tracks(conn);
    }

    // Try FTS5 first with prefix matching for better results
    let escaped = fts5_escape(trimmed);
    // Also create a prefix query: each word gets a * suffix for prefix matching
    let prefix_query: String = trimmed
        .split_whitespace()
        .map(|w| {
            let ew = w.replace('"', "\"\"");
            format!("\"{}\"*", ew)
        })
        .collect::<Vec<_>>()
        .join(" ");

    // Try exact phrase match first
    let sql1 = format!(
        "SELECT t.id, t.title, t.duration, al.cover_url as cover_url, t.file_path,
                (SELECT GROUP_CONCAT(a2.name, ', ') FROM track_artists ta2 JOIN artists a2 ON ta2.artist_id = a2.id WHERE ta2.track_id = t.id) AS artist, al.title AS album, t.is_favorite, t.play_count, t.genre,
                t.source_type, t.video_id
         FROM tracks_fts fts
         JOIN tracks t ON t.rowid = fts.rowid
         JOIN albums al ON al.id = t.album_id
         JOIN artists a ON a.id = al.artist_id
         WHERE tracks_fts MATCH ?1 AND {VISIBLE_LIBRARY_TRACK_SQL}
         ORDER BY rank"
    );
    let mut stmt = conn.prepare(&sql1)?;
    let result: Result<Vec<_>, _> = stmt
        .query_map(params![escaped], track_row_mapper)?
        .collect();
    let tracks = result?;

    if !tracks.is_empty() {
        return Ok(tracks);
    }

    // Try prefix match
    let sql2 = format!(
        "SELECT t.id, t.title, t.duration, al.cover_url as cover_url, t.file_path,
                (SELECT GROUP_CONCAT(a2.name, ', ') FROM track_artists ta2 JOIN artists a2 ON ta2.artist_id = a2.id WHERE ta2.track_id = t.id) AS artist, al.title AS album, t.is_favorite, t.play_count, t.genre,
                t.source_type, t.video_id
         FROM tracks_fts fts
         JOIN tracks t ON t.rowid = fts.rowid
         JOIN albums al ON al.id = t.album_id
         JOIN artists a ON a.id = al.artist_id
         WHERE tracks_fts MATCH ?1 AND {VISIBLE_LIBRARY_TRACK_SQL}
         ORDER BY rank"
    );
    let mut stmt2 = conn.prepare(&sql2)?;
    let result2: Result<Vec<_>, _> = stmt2
        .query_map(params![prefix_query], track_row_mapper)?
        .collect();
    let tracks2 = result2?;

    if !tracks2.is_empty() {
        return Ok(tracks2);
    }

    // Ultimate fallback: LIKE search on title, artist, album, genre
    let like_pattern = format!("%{}%", trimmed);
    let sql3 = format!(
        "SELECT t.id, t.title, t.duration, al.cover_url as cover_url, t.file_path,
                (SELECT GROUP_CONCAT(a2.name, ', ') FROM track_artists ta2 JOIN artists a2 ON ta2.artist_id = a2.id WHERE ta2.track_id = t.id) AS artist, al.title AS album, t.is_favorite, t.play_count, t.genre,
                t.source_type, t.video_id
         FROM tracks t
         JOIN albums al ON al.id = t.album_id
         JOIN artists a ON a.id = al.artist_id
         WHERE {VISIBLE_LIBRARY_TRACK_SQL}
           AND (t.title LIKE ?1
            OR a.name LIKE ?1
            OR al.title LIKE ?1
            OR t.genre LIKE ?1
            OR t.id IN (
                SELECT ta.track_id
                FROM track_artists ta
                JOIN artists ar2 ON ar2.id = ta.artist_id
                WHERE ar2.name LIKE ?1
            ))
         ORDER BY t.title COLLATE NOCASE
         LIMIT 200"
    );
    let mut stmt3 = conn.prepare(&sql3)?;
    let result3: Result<Vec<_>, _> = stmt3
        .query_map(params![like_pattern], track_row_mapper)?
        .collect();
    result3
}

/// Return all artists, ordered by name.
pub fn get_artists(conn: &Connection) -> Result<Vec<Artist>> {
    let mut stmt = conn.prepare(
        "SELECT a.id, a.name, 
         (SELECT al.cover_url FROM albums al WHERE al.artist_id = a.id AND al.cover_url != '' LIMIT 1) as cover_url
         FROM artists a ORDER BY a.name COLLATE NOCASE",
    )?;
    let result: Result<Vec<_>, _> = stmt
        .query_map([], |row| {
            Ok(Artist {
                id: row.get(0)?,
                name: row.get(1)?,
                cover_url: row.get(2).unwrap_or(None),
            })
        })?
        .collect();
    result
}

/// Return all albums with their artist names, ordered by title.
pub fn get_albums(conn: &Connection) -> Result<Vec<Album>> {
    let mut stmt = conn.prepare(
        "SELECT al.id, al.title, al.artist_id, al.year, al.cover_url,
                a.name AS artist_name
         FROM albums al
         JOIN artists a ON a.id = al.artist_id
         ORDER BY al.title COLLATE NOCASE",
    )?;
    let result: Result<Vec<_>, _> = stmt
        .query_map([], |row| {
            Ok(Album {
                id: row.get(0)?,
                title: row.get(1)?,
                artist_id: row.get(2)?,
                year: row.get(3)?,
                cover_url: row.get(4)?,
                artist_name: row.get(5)?,
            })
        })?
        .collect();
    result
}

/// Playlist helpers.
///
/// Create a new playlist.
pub fn insert_playlist(conn: &Connection, playlist: &Playlist) -> Result<()> {
    conn.execute(
        "INSERT OR REPLACE INTO playlists (id, name, description, cover_url, created_at)
         VALUES (?1, ?2, ?3, ?4, ?5)",
        params![
            &playlist.id,
            &playlist.name,
            &playlist.description,
            &playlist.cover_url,
            playlist.created_at
        ],
    )?;
    Ok(())
}

/// Return all playlists.
pub fn get_playlists(conn: &Connection) -> Result<Vec<Playlist>> {
    let mut stmt = conn.prepare(
        "SELECT id, name, description, cover_url, created_at FROM playlists ORDER BY created_at DESC",
    )?;
    let result: Result<Vec<_>, _> = stmt
        .query_map([], |row| {
            Ok(Playlist {
                id: row.get(0)?,
                name: row.get(1)?,
                description: row.get(2)?,
                cover_url: row.get(3)?,
                created_at: row.get(4)?,
            })
        })?
        .collect();
    result
}

/// Add a track to a playlist at the next available position.
/// Returns Ok(true) if the track was newly added, or Ok(false) if it already existed in the playlist.
pub fn add_track_to_playlist_checked(
    conn: &Connection,
    playlist_id: &str,
    track_id: &str,
) -> Result<bool> {
    let next_pos: u32 = conn.query_row(
        "SELECT COALESCE(MAX(position), 0) + 1 FROM playlist_tracks WHERE playlist_id = ?1",
        params![playlist_id],
        |row| row.get(0),
    )?;
    let rows = conn.execute(
        "INSERT OR IGNORE INTO playlist_tracks (playlist_id, track_id, position)
         VALUES (?1, ?2, ?3)",
        params![playlist_id, track_id, next_pos],
    )?;
    if rows > 0 {
        let _ = mark_track_in_library(conn, track_id);
    }
    Ok(rows > 0)
}

/// Add a track to a playlist at the next available position.
pub fn add_track_to_playlist(conn: &Connection, playlist_id: &str, track_id: &str) -> Result<()> {
    add_track_to_playlist_checked(conn, playlist_id, track_id).map(|_| ())
}

/// Return tracks in a playlist, ordered by position.
pub fn get_playlist_tracks(conn: &Connection, playlist_id: &str) -> Result<Vec<Track>> {
    let mut stmt = conn.prepare(
        "SELECT t.id, t.title, t.duration, al.cover_url as cover_url, t.file_path,
                (SELECT GROUP_CONCAT(a2.name, ', ') FROM track_artists ta2 JOIN artists a2 ON ta2.artist_id = a2.id WHERE ta2.track_id = t.id) AS artist, al.title AS album, t.is_favorite, t.play_count, t.genre,
                t.source_type, t.video_id
         FROM playlist_tracks pt
         JOIN tracks t ON t.id = pt.track_id
         JOIN albums al ON al.id = t.album_id
         JOIN artists a ON a.id = al.artist_id
         WHERE pt.playlist_id = ?1
         ORDER BY pt.position",
    )?;
    let result: Result<Vec<_>, _> = stmt
        .query_map(params![playlist_id], track_row_mapper)?
        .collect();
    result
}

/// Remove the track at `index` (0-based, in display order) from a playlist.
///
/// `playlist_tracks.position` starts at 1 and becomes sparse after removals
/// (e.g. 1, 3, 4), so treating a caller's list index as a raw position value
/// deleted the wrong track — or nothing at all. Resolve the ordinal instead.
pub fn remove_track_from_playlist(conn: &Connection, playlist_id: &str, index: u32) -> Result<()> {
    conn.execute(
        "DELETE FROM playlist_tracks
         WHERE playlist_id = ?1 AND track_id = (
             SELECT track_id FROM playlist_tracks
             WHERE playlist_id = ?1
             ORDER BY position
             LIMIT 1 OFFSET ?2
         )",
        params![playlist_id, index],
    )?;
    Ok(())
}

/// Return the track and its database position at `index` (0-based, ordered by position).
pub fn get_playlist_track_at_index(
    conn: &Connection,
    playlist_id: &str,
    index: u32,
) -> Result<Option<(Track, u32)>> {
    let mut stmt = conn.prepare(
        "SELECT t.id, t.title, t.duration, al.cover_url as cover_url, t.file_path,
                (SELECT GROUP_CONCAT(a2.name, ', ') FROM track_artists ta2 JOIN artists a2 ON ta2.artist_id = a2.id WHERE ta2.track_id = t.id) AS artist,
                al.title AS album, t.is_favorite, t.play_count, t.genre,
                t.source_type, t.video_id, pt.position
         FROM playlist_tracks pt
         JOIN tracks t ON t.id = pt.track_id
         JOIN albums al ON al.id = t.album_id
         JOIN artists a ON a.id = al.artist_id
         WHERE pt.playlist_id = ?1
         ORDER BY pt.position
         LIMIT 1 OFFSET ?2",
    )?;
    let mut rows = stmt.query(params![playlist_id, index])?;
    if let Some(row) = rows.next()? {
        let track = track_row_mapper(row)?;
        let pos: u32 = row.get(12)?;
        Ok(Some((track, pos)))
    } else {
        Ok(None)
    }
}

/// Insert or restore a track in a playlist at a specific position,
/// shifting subsequent tracks safely to avoid unique constraint collisions.
pub fn insert_track_into_playlist_at_position(
    conn: &Connection,
    playlist_id: &str,
    track_id: &str,
    target_position: u32,
) -> Result<()> {
    // Delete any pre-existing entry for this track in the playlist to avoid PK conflict
    conn.execute(
        "DELETE FROM playlist_tracks WHERE playlist_id = ?1 AND track_id = ?2",
        params![playlist_id, track_id],
    )?;

    // Shift positions >= target_position using temporary negative offset
    // to avoid UNIQUE(playlist_id, position) collisions
    conn.execute(
        "UPDATE playlist_tracks
         SET position = -(position + 1)
         WHERE playlist_id = ?1 AND position >= ?2",
        params![playlist_id, target_position],
    )?;
    conn.execute(
        "UPDATE playlist_tracks
         SET position = -position
         WHERE playlist_id = ?1 AND position < 0",
        params![playlist_id],
    )?;

    // Insert restored track into the exact position vacated
    conn.execute(
        "INSERT INTO playlist_tracks (playlist_id, track_id, position)
         VALUES (?1, ?2, ?3)",
        params![playlist_id, track_id, target_position],
    )?;
    Ok(())
}

/// Delete an entire playlist.
pub fn delete_playlist(conn: &Connection, playlist_id: &str) -> Result<()> {
    conn.execute("DELETE FROM playlists WHERE id = ?1", params![playlist_id])?;
    Ok(())
}

/// Update a playlist's name and description.
pub fn update_playlist(
    conn: &Connection,
    playlist_id: &str,
    name: &str,
    description: Option<&str>,
    cover_url: &str,
) -> Result<()> {
    conn.execute(
        "UPDATE playlists SET name = ?1, description = ?2, cover_url = ?3 WHERE id = ?4",
        params![name, description, cover_url, playlist_id],
    )?;
    Ok(())
}

/// Return tracks for a specific album, ordered by file path (proxy for track number).
pub fn get_album_tracks(conn: &Connection, album_id: &str) -> Result<Vec<Track>> {
    let mut stmt = conn.prepare(
        "SELECT t.id, t.title, t.duration, al.cover_url as cover_url, t.file_path,
                (SELECT GROUP_CONCAT(a2.name, ', ') FROM track_artists ta2 JOIN artists a2 ON ta2.artist_id = a2.id WHERE ta2.track_id = t.id) AS artist, al.title AS album, t.is_favorite, t.play_count, t.genre,
                t.source_type, t.video_id
         FROM tracks t
         JOIN albums al ON al.id = t.album_id
         JOIN artists a ON a.id = al.artist_id
         WHERE t.album_id = ?1
         ORDER BY t.file_path",
    )?;
    let result: Result<Vec<_>, _> = stmt
        .query_map(params![album_id], track_row_mapper)?
        .collect();
    result
}

/// Return tracks for a specific artist, ordered by album then title.
pub fn get_artist_tracks(conn: &Connection, artist_id: &str) -> Result<Vec<Track>> {
    let mut stmt = conn.prepare(
        "SELECT t.id, t.title, t.duration, al.cover_url as cover_url, t.file_path,
                (SELECT GROUP_CONCAT(a2.name, ', ') FROM track_artists ta2 JOIN artists a2 ON ta2.artist_id = a2.id WHERE ta2.track_id = t.id) AS artist, al.title AS album, t.is_favorite, t.play_count, t.genre,
                t.source_type, t.video_id
         FROM tracks t
         JOIN albums al ON al.id = t.album_id
         JOIN track_artists ta ON ta.track_id = t.id
         WHERE ta.artist_id = ?1
         ORDER BY al.title, t.title",
    )?;
    let result: Result<Vec<_>, _> = stmt
        .query_map(params![artist_id], track_row_mapper)?
        .collect();
    result
}
/// Return the track ID for a given file path, if it exists.
pub fn get_track_id_by_path(conn: &Connection, file_path: &str) -> Result<Option<String>> {
    let mut stmt = conn.prepare("SELECT id FROM tracks WHERE file_path = ?1")?;
    stmt.query_row(params![file_path], |row| row.get(0))
        .optional()
}

/// Delete the track (and, via cascading FKs, its playlist memberships) for
/// the given file path. Returns `true` if a row was removed.
pub fn delete_track_by_path(conn: &Connection, file_path: &str) -> Result<bool> {
    // Escape LIKE metacharacters so a path containing '%' or '_' cannot match
    // (and therefore delete) unrelated tracks.
    let escaped = file_path
        .replace('\\', "\\\\")
        .replace('%', "\\%")
        .replace('_', "\\_");
    let deleted = conn.execute(
        "DELETE FROM tracks WHERE file_path = ?1 OR file_path LIKE ?2 ESCAPE '\\'",
        params![file_path, format!("{}/%", escaped)],
    )?;
    let _ = clean_orphans(conn);
    Ok(deleted > 0)
}

/// Clean up albums and artists that have no associated tracks left.
pub fn clean_orphans(conn: &Connection) -> Result<()> {
    conn.execute(
        "DELETE FROM albums WHERE id NOT IN (SELECT album_id FROM tracks)",
        [],
    )?;
    conn.execute(
        "DELETE FROM artists WHERE id NOT IN (SELECT artist_id FROM albums) AND id NOT IN (SELECT artist_id FROM track_artists)",
        [],
    )?;
    Ok(())
}

/// Check all tracks in the DB and delete those whose files no longer exist on disk.
/// Returns the number of tracks removed.
pub fn clean_missing_tracks(conn: &Connection) -> Result<u32> {
    let mut stmt = conn.prepare("SELECT id, file_path FROM tracks WHERE source_type = 'file'")?;
    let mut missing_ids = Vec::new();

    let rows = stmt.query_map([], |row| {
        Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
    })?;

    for (id, path) in rows.flatten() {
        if !std::path::Path::new(&path).exists() {
            missing_ids.push(id);
        }
    }

    let mut count = 0;
    for id in missing_ids {
        let deleted = conn.execute("DELETE FROM tracks WHERE id = ?1", params![id])?;
        count += deleted as u32;
    }
    let _ = clean_orphans(conn);

    Ok(count)
}

/// Toggle the favorite status of a track.
pub fn toggle_favorite(conn: &Connection, track_id: &str) -> Result<()> {
    conn.execute(
        "UPDATE tracks
         SET is_favorite = NOT is_favorite,
             in_library = CASE WHEN NOT is_favorite THEN 1 ELSE in_library END
         WHERE id = ?1",
        params![track_id],
    )?;
    Ok(())
}

/// Increment the play count of a track.
pub fn increment_play_count(conn: &Connection, track_id: &str) -> Result<()> {
    conn.execute(
        "UPDATE tracks SET play_count = play_count + 1, in_library = 1 WHERE id = ?1",
        params![track_id],
    )?;
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_secs() as i64;
    conn.execute(
        "INSERT INTO playback_history (track_id, played_at) VALUES (?1, ?2)",
        params![track_id, now],
    )?;
    Ok(())
}

/// Return all favorite tracks.
pub fn get_favorite_tracks(conn: &Connection) -> Result<Vec<Track>> {
    let mut stmt = conn.prepare(
        "SELECT t.id, t.title, t.duration, al.cover_url as cover_url, t.file_path,
                (SELECT GROUP_CONCAT(a2.name, ', ') FROM track_artists ta2 JOIN artists a2 ON ta2.artist_id = a2.id WHERE ta2.track_id = t.id) AS artist, al.title AS album, t.is_favorite, t.play_count, t.genre,
                t.source_type, t.video_id
         FROM tracks t
         JOIN albums al ON al.id = t.album_id
         JOIN artists a ON a.id = al.artist_id
         WHERE t.is_favorite = 1
         ORDER BY a.name, al.title, t.title",
    )?;
    let result: Result<Vec<_>, _> = stmt.query_map([], track_row_mapper)?.collect();
    result
}

/// Return tracks for Daily Mix (random mix of favorites, top played, and engaged library tracks).
pub fn get_daily_mix(conn: &Connection) -> Result<Vec<Track>> {
    let sql = format!(
        "SELECT t.id, t.title, t.duration, al.cover_url as cover_url, t.file_path,
                (SELECT GROUP_CONCAT(a2.name, ', ') FROM track_artists ta2 JOIN artists a2 ON ta2.artist_id = a2.id WHERE ta2.track_id = t.id) AS artist, al.title AS album, t.is_favorite, t.play_count, t.genre,
                t.source_type, t.video_id
         FROM tracks t
         JOIN albums al ON al.id = t.album_id
         JOIN artists a ON a.id = al.artist_id
         WHERE {VISIBLE_LIBRARY_TRACK_SQL}
         ORDER BY
            (t.is_favorite * 10) + t.play_count + (RANDOM() % 20) DESC
         LIMIT 20"
    );
    let mut stmt = conn.prepare(&sql)?;
    let result: Result<Vec<_>, _> = stmt.query_map([], track_row_mapper)?.collect();
    result
}

/// Helper to fetch candidate tracks and rank them using a System-1 rubric selector.
fn rank_tracks_for_space<F>(conn: &Connection, scorer: F) -> Result<Vec<Track>>
where
    F: Fn(& crate::system_one::TrackSystemOneProfile) -> f64,
{
    let sql = format!(
        "SELECT t.id, t.title, t.duration, al.cover_url as cover_url, t.file_path,
                (SELECT GROUP_CONCAT(a2.name, ', ') FROM track_artists ta2 JOIN artists a2 ON ta2.artist_id = a2.id WHERE ta2.track_id = t.id) AS artist, al.title AS album, t.is_favorite, t.play_count, t.genre,
                t.source_type, t.video_id
         FROM tracks t
         JOIN albums al ON al.id = t.album_id
         JOIN artists a ON a.id = al.artist_id
         WHERE {VISIBLE_LIBRARY_TRACK_SQL}
         ORDER BY RANDOM()
         LIMIT 200"
    );
    let mut stmt = conn.prepare(&sql)?;
    let candidates: Vec<Track> = stmt
        .query_map([], track_row_mapper)?
        .filter_map(Result::ok)
        .collect();

    let mut scored: Vec<(f64, Track)> = candidates
        .into_iter()
        .enumerate()
        .map(|(idx, t)| {
            let profile = crate::system_one::evaluate_track_profile(
                &t.title,
                &t.artist,
                &t.album,
                t.genre.as_deref().unwrap_or(""),
                None,
                t.duration as f64,
                None,
            );
            // Small tie-breaking jitter from the SQL RANDOM() order so repeated opens stay fresh
            // while strictly preserving rubric tiers.
            let jitter = ((200usize.saturating_sub(idx)) as f64) * 0.0005;
            let fav_bonus = if t.is_favorite { 0.08 } else { 0.0 };
            (scorer(&profile) + fav_bonus + jitter, t)
        })
        .collect();

    scored.sort_by(|a, b| b.0.partial_cmp(&a.0).unwrap_or(std::cmp::Ordering::Equal));
    Ok(scored.into_iter().take(20).map(|(_, t)| t).collect())
}

/// Return tracks for Focus Space ranked by System-1 `focus_fit` expected score.
pub fn get_focus_space(conn: &Connection) -> Result<Vec<Track>> {
    rank_tracks_for_space(conn, |p| p.focus_fit)
}

/// Return tracks for Workout Space ranked by System-1 `workout_energy` expected score.
pub fn get_workout_space(conn: &Connection) -> Result<Vec<Track>> {
    rank_tracks_for_space(conn, |p| p.workout_energy)
}

/// Return tracks for Relax Space ranked by System-1 `relax_calmness` expected score.
pub fn get_relax_space(conn: &Connection) -> Result<Vec<Track>> {
    rank_tracks_for_space(conn, |p| p.relax_calmness)
}

/// Return recently played tracks.
pub fn get_playback_history(conn: &Connection) -> Result<Vec<Track>> {
    let mut stmt = conn.prepare(
        "SELECT t.id, t.title, t.duration, al.cover_url as cover_url, t.file_path,
                (SELECT GROUP_CONCAT(a2.name, ', ') FROM track_artists ta2 JOIN artists a2 ON ta2.artist_id = a2.id WHERE ta2.track_id = t.id) AS artist, al.title AS album, t.is_favorite, t.play_count, t.genre,
                t.source_type, t.video_id
         FROM playback_history ph
         JOIN tracks t ON t.id = ph.track_id
         JOIN albums al ON al.id = t.album_id
         JOIN artists a ON a.id = al.artist_id
         GROUP BY t.id
         ORDER BY MAX(ph.played_at) DESC
         LIMIT 50",
    )?;
    let result: Result<Vec<_>, _> = stmt.query_map([], track_row_mapper)?.collect();
    result
}

/// Look up a single track by its id.
pub fn get_track_by_id(conn: &Connection, track_id: &str) -> Result<Option<Track>> {
    let mut stmt = conn.prepare(
        "SELECT t.id, t.title, t.duration, al.cover_url as cover_url, t.file_path,
                (SELECT GROUP_CONCAT(a2.name, ', ') FROM track_artists ta2 JOIN artists a2 ON ta2.artist_id = a2.id WHERE ta2.track_id = t.id) AS artist, al.title AS album, t.is_favorite, t.play_count, t.genre,
                t.source_type, t.video_id
         FROM tracks t
         JOIN albums al ON al.id = t.album_id
         JOIN artists a ON a.id = al.artist_id
         WHERE t.id = ?1
         LIMIT 1",
    )?;
    let mut rows = stmt.query_map(params![track_id], track_row_mapper)?;
    if let Some(Ok(track)) = rows.next() {
        Ok(Some(track))
    } else {
        Ok(None)
    }
}

/// Return a track similar to the given track_id based on genre, or fallback to random.
pub fn get_similar_track(conn: &Connection, track_id: &str) -> Result<Option<Track>> {
    let sql = format!(
        "SELECT t.id, t.title, t.duration, al.cover_url as cover_url, t.file_path,
                (SELECT GROUP_CONCAT(a2.name, ', ') FROM track_artists ta2 JOIN artists a2 ON ta2.artist_id = a2.id WHERE ta2.track_id = t.id) AS artist, al.title AS album, t.is_favorite, t.play_count, t.genre,
                t.source_type, t.video_id
         FROM tracks t
         JOIN albums al ON al.id = t.album_id
         JOIN artists a ON a.id = al.artist_id
         WHERE t.id != ?1 AND t.genre = (SELECT genre FROM tracks WHERE id = ?1) AND t.genre IS NOT NULL AND {VISIBLE_LIBRARY_TRACK_SQL}
         ORDER BY RANDOM()
         LIMIT 1"
    );
    let mut stmt = conn.prepare(&sql)?;
    let mut rows = stmt.query_map(params![track_id], track_row_mapper)?;
    if let Some(Ok(track)) = rows.next() {
        return Ok(Some(track));
    }

    // Fallback: random visible library track
    let fallback_sql = format!(
        "SELECT t.id, t.title, t.duration, al.cover_url as cover_url, t.file_path,
                (SELECT GROUP_CONCAT(a2.name, ', ') FROM track_artists ta2 JOIN artists a2 ON ta2.artist_id = a2.id WHERE ta2.track_id = t.id) AS artist, al.title AS album, t.is_favorite, t.play_count, t.genre,
                t.source_type, t.video_id
         FROM tracks t
         JOIN albums al ON al.id = t.album_id
         JOIN artists a ON a.id = al.artist_id
         WHERE t.id != ?1 AND {VISIBLE_LIBRARY_TRACK_SQL}
         ORDER BY RANDOM()
         LIMIT 1"
    );
    let mut fallback_stmt = conn.prepare(&fallback_sql)?;
    let mut fallback_rows = fallback_stmt.query_map(params![track_id], track_row_mapper)?;
    if let Some(Ok(track)) = fallback_rows.next() {
        return Ok(Some(track));
    }

    Ok(None)
}

/// Library Folders helpers
pub fn add_library_folder(conn: &Connection, path: &str) -> Result<()> {
    let id = stable_id(&format!("folder|{}", path));
    conn.execute(
        "INSERT OR IGNORE INTO library_folders (id, path) VALUES (?1, ?2)",
        params![&id, path],
    )?;
    Ok(())
}

pub fn remove_library_folder(conn: &Connection, id: &str) -> Result<()> {
    conn.execute("DELETE FROM library_folders WHERE id = ?1", params![id])?;
    Ok(())
}

pub fn get_library_folders(conn: &Connection) -> Result<Vec<(String, String)>> {
    let mut stmt = conn.prepare("SELECT id, path FROM library_folders ORDER BY path")?;
    let folders: Result<Vec<_>, _> = stmt
        .query_map([], |row| Ok((row.get(0)?, row.get(1)?)))?
        .collect();
    folders
}

// ---------------------------------------------------------------------------
// Chat & Context Memory helpers
// ---------------------------------------------------------------------------

pub fn create_chat_session(conn: &Connection, session_id: &str) -> Result<()> {
    create_chat_session_scoped(conn, session_id, "desktop")
}

pub fn create_chat_session_scoped(
    conn: &Connection,
    session_id: &str,
    owner_device_id: &str,
) -> Result<()> {
    let trimmed = session_id.trim();
    if trimmed.is_empty() {
        return Ok(());
    }
    let owner = if owner_device_id.trim().is_empty() {
        "desktop"
    } else {
        owner_device_id.trim()
    };
    conn.execute(
        "INSERT OR IGNORE INTO chat_sessions (id, title, owner_device_id) VALUES (?1, 'New Session', ?2)",
        params![trimmed, owner],
    )?;
    conn.execute(
        "UPDATE chat_sessions SET updated_at = strftime('%s', 'now') WHERE id = ?1",
        params![trimmed],
    )?;
    Ok(())
}

pub const A2A_DEFAULT_SESSION_ID: &str = "omni-a2a-default-session";

pub fn get_latest_chat_session_id(conn: &Connection) -> Result<Option<String>> {
    get_latest_chat_session_id_for_owner(conn, "desktop")
}

pub fn get_latest_chat_session_id_for_owner(
    conn: &Connection,
    owner_device_id: &str,
) -> Result<Option<String>> {
    let owner = if owner_device_id.trim().is_empty() {
        "desktop"
    } else {
        owner_device_id.trim()
    };
    let with_messages: Option<String> = conn
        .query_row(
            "SELECT id FROM chat_sessions
             WHERE owner_device_id = ?1
               AND id != ''
               AND id != 'omni-a2a-default-session'
               AND id NOT LIKE 'omni-a2a-%'
               AND EXISTS (SELECT 1 FROM chat_messages cm WHERE cm.session_id = chat_sessions.id)
             ORDER BY updated_at DESC, rowid DESC
             LIMIT 1",
            params![owner],
            |row| row.get(0),
        )
        .optional()?;
    if with_messages.is_some() {
        return Ok(with_messages);
    }
    conn.query_row(
        "SELECT id FROM chat_sessions
         WHERE owner_device_id = ?1
           AND id != ''
           AND id != 'omni-a2a-default-session'
           AND id NOT LIKE 'omni-a2a-%'
         ORDER BY updated_at DESC, rowid DESC
         LIMIT 1",
        params![owner],
        |row| row.get(0),
    )
    .optional()
}

pub fn update_chat_session_title_if_default(
    conn: &Connection,
    session_id: &str,
    prompt: &str,
) -> Result<()> {
    let sid = session_id.trim();
    if sid.is_empty() {
        return Ok(());
    }
    let normalized: String = prompt.split_whitespace().collect::<Vec<_>>().join(" ");
    if normalized.is_empty() || normalized.starts_with("[SYSTEM_EVENT]") {
        return Ok(());
    }
    let char_count = normalized.chars().count();
    let title = if char_count > 48 {
        let prefix: String = normalized.chars().take(48).collect();
        format!("{}…", prefix.trim_end())
    } else {
        normalized
    };
    conn.execute(
        "UPDATE chat_sessions
         SET title = ?2
         WHERE id = ?1 AND (title IS NULL OR title = '' OR title = 'New Session')",
        params![sid, title],
    )?;
    Ok(())
}

pub fn list_chat_sessions(conn: &Connection, limit: u32) -> Result<Vec<ChatSession>> {
    list_chat_sessions_for_owner(conn, "desktop", limit)
}

pub fn list_chat_sessions_for_owner(
    conn: &Connection,
    owner_device_id: &str,
    limit: u32,
) -> Result<Vec<ChatSession>> {
    let capped = limit.clamp(1, 200);
    let owner = if owner_device_id.trim().is_empty() {
        "desktop"
    } else {
        owner_device_id.trim()
    };
    let mut stmt = conn.prepare(
        "SELECT id, title, updated_at
         FROM chat_sessions
         WHERE owner_device_id = ?1
           AND id != ''
           AND id != 'omni-a2a-default-session'
           AND id NOT LIKE 'omni-a2a-%'
           AND EXISTS (SELECT 1 FROM chat_messages cm WHERE cm.session_id = chat_sessions.id)
         ORDER BY updated_at DESC, rowid DESC
         LIMIT ?2",
    )?;
    let rows: Result<Vec<_>, _> = stmt
        .query_map(params![owner, capped], |row| {
            Ok(ChatSession {
                id: row.get(0)?,
                title: row.get(1)?,
                updated_at: row.get(2)?,
            })
        })?
        .collect();
    rows
}

pub fn resolve_chat_caller_device<'a>(
    device_id: Option<&'a str>,
    caller_permission: Option<&str>,
) -> Result<&'a str, String> {
    match caller_permission {
        None => Ok("desktop"),
        Some("write") => Ok(device_id
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or("desktop")),
        Some(_) => {
            let dev = device_id.map(str::trim).unwrap_or("");
            if dev.is_empty() || dev == "desktop" {
                Err("403: Forbidden - Valid non-desktop device_id is required".to_string())
            } else {
                Ok(dev)
            }
        }
    }
}

pub fn resolve_list_chat_owner<'a>(
    device_id: Option<&'a str>,
    caller_permission: Option<&str>,
) -> Result<Option<&'a str>, String> {
    match caller_permission {
        None => Ok(Some("desktop")),
        Some("write") => Ok(Some(
            device_id
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .unwrap_or("desktop"),
        )),
        Some(_) => {
            let caller_dev = device_id.map(str::trim).unwrap_or("");
            if caller_dev == "desktop" {
                return Err(
                    "403: Forbidden - Valid non-desktop device_id is required".to_string()
                );
            }
            if caller_dev.is_empty() {
                return Ok(None);
            }
            Ok(Some(caller_dev))
        }
    }
}

pub fn verify_chat_session_ownership(
    conn: &Connection,
    session_id: &str,
    caller_device_id: &str,
    caller_permission: Option<&str>,
) -> Result<(), String> {
    if caller_permission.is_none() || caller_permission == Some("write") {
        return Ok(());
    }
    let trimmed_dev = caller_device_id.trim();
    if trimmed_dev.is_empty() || trimmed_dev == "desktop" {
        return Err(
            "403: Forbidden - Reserved or empty device_id cannot be used by guest clients"
                .to_string(),
        );
    }
    let owner: Option<String> = conn
        .query_row(
            "SELECT owner_device_id FROM chat_sessions WHERE id = ?1",
            params![session_id],
            |row| row.get(0),
        )
        .optional()
        .map_err(|e| e.to_string())?;

    if let Some(owner_id) = owner {
        if owner_id != trimmed_dev {
            return Err(
                "403: Forbidden - Access to chat session owned by another device is denied"
                    .to_string(),
            );
        }
    }
    Ok(())
}

pub fn delete_chat_session(conn: &Connection, session_id: &str) -> Result<()> {
    let sid = session_id.trim();
    if sid.is_empty() {
        return Ok(());
    }
    conn.execute(
        "DELETE FROM agent_trajectory_events WHERE session_id = ?1",
        params![sid],
    )?;
    conn.execute(
        "DELETE FROM chat_messages WHERE session_id = ?1",
        params![sid],
    )?;
    conn.execute("DELETE FROM chat_sessions WHERE id = ?1", params![sid])?;
    Ok(())
}

pub fn save_chat_message(
    conn: &Connection,
    session_id: &str,
    role: &str,
    content: &str,
) -> Result<()> {
    save_chat_message_with_metadata(conn, session_id, role, content, None)
}

pub fn save_chat_message_with_metadata(
    conn: &Connection,
    session_id: &str,
    role: &str,
    content: &str,
    metadata_json: Option<&str>,
) -> Result<()> {
    save_chat_message_scoped(conn, session_id, role, content, metadata_json, "desktop")
}

pub fn save_chat_message_scoped(
    conn: &Connection,
    session_id: &str,
    role: &str,
    content: &str,
    metadata_json: Option<&str>,
    owner_device_id: &str,
) -> Result<()> {
    let sid = session_id.trim();
    if sid.is_empty() {
        return Ok(());
    }
    let owner = if owner_device_id.trim().is_empty() {
        "desktop"
    } else {
        owner_device_id.trim()
    };
    conn.execute(
        "INSERT OR IGNORE INTO chat_sessions (id, title, owner_device_id) VALUES (?1, 'New Session', ?2)",
        params![sid, owner],
    )?;
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let id = stable_id(&format!("msg|{}|{}|{}", sid, role, nanos));
    conn.execute(
        "INSERT INTO chat_messages (id, session_id, role, content, metadata_json) VALUES (?1, ?2, ?3, ?4, ?5)",
        params![&id, sid, role, content, metadata_json],
    )?;
    conn.execute(
        "UPDATE chat_sessions SET updated_at = strftime('%s', 'now') WHERE id = ?1",
        params![sid],
    )?;
    Ok(())
}

pub fn get_chat_history(
    conn: &Connection,
    session_id: &str,
    limit: u32,
) -> Result<Vec<ChatMessageRec>> {
    let mut stmt = conn.prepare(
        "SELECT id, session_id, role, content, created_at, metadata_json
         FROM (
             SELECT id, session_id, role, content, created_at, metadata_json, rowid AS rid
             FROM chat_messages
             WHERE session_id = ?1
             ORDER BY created_at DESC, rowid DESC
             LIMIT ?2
         )
         ORDER BY created_at ASC, rid ASC",
    )?;
    let history: Result<Vec<_>, _> = stmt
        .query_map(params![session_id, limit], |row| {
            Ok(ChatMessageRec {
                id: row.get(0)?,
                session_id: row.get(1)?,
                role: row.get(2)?,
                content: row.get(3)?,
                created_at: row.get(4)?,
                metadata_json: row.get::<_, Option<String>>(5).unwrap_or(None),
            })
        })?
        .collect();
    history
}

pub fn append_trajectory_event(
    conn: &Connection,
    session_id: &str,
    turn_id: &str,
    seq: u32,
    event_type: &str,
    payload_json: &str,
) -> Result<i64> {
    conn.execute(
        "INSERT INTO agent_trajectory_events (session_id, turn_id, seq, event_type, payload_json)
         VALUES (?1, ?2, ?3, ?4, ?5)",
        params![session_id, turn_id, seq, event_type, payload_json],
    )?;
    Ok(conn.last_insert_rowid())
}

pub fn get_session_trajectory_events(
    conn: &Connection,
    session_id: &str,
    limit: u32,
) -> Result<Vec<TrajectoryEventRec>> {
    let mut stmt = conn.prepare(
        "SELECT id, session_id, turn_id, seq, event_type, payload_json, created_at
         FROM (
             SELECT id, session_id, turn_id, seq, event_type, payload_json, created_at
             FROM agent_trajectory_events
             WHERE session_id = ?1
             ORDER BY id DESC
             LIMIT ?2
         )
         ORDER BY id ASC",
    )?;
    let events: Result<Vec<_>, _> = stmt
        .query_map(params![session_id, limit], |row| {
            Ok(TrajectoryEventRec {
                id: row.get(0)?,
                session_id: row.get(1)?,
                turn_id: row.get(2)?,
                seq: row.get(3)?,
                event_type: row.get(4)?,
                payload_json: row.get(5)?,
                created_at: row.get(6)?,
            })
        })?
        .collect();
    events
}

pub fn push_undo_entry(
    conn: &Connection,
    session_id: &str,
    action_kind: &str,
    description: &str,
    undo_payload_json: &str,
) -> Result<i64> {
    conn.execute(
        "INSERT INTO agent_undo_log (session_id, action_kind, description, undo_payload_json, undone)
         VALUES (?1, ?2, ?3, ?4, 0)",
        params![session_id, action_kind, description, undo_payload_json],
    )?;
    Ok(conn.last_insert_rowid())
}

pub fn peek_latest_undo_entry(conn: &Connection) -> Result<Option<UndoLogEntry>> {
    let entry: Option<UndoLogEntry> = conn
        .query_row(
            "SELECT id, session_id, action_kind, description, undo_payload_json, undone, created_at
             FROM agent_undo_log
             WHERE undone = 0
             ORDER BY id DESC
             LIMIT 1",
            [],
            |row| {
                Ok(UndoLogEntry {
                    id: row.get(0)?,
                    session_id: row.get(1)?,
                    action_kind: row.get(2)?,
                    description: row.get(3)?,
                    undo_payload_json: row.get(4)?,
                    undone: row.get::<_, i64>(5)? != 0,
                    created_at: row.get(6)?,
                })
            },
        )
        .optional()?;
    Ok(entry)
}

pub fn get_undo_entry_by_id(conn: &Connection, id: i64) -> Result<Option<UndoLogEntry>> {
    let entry: Option<UndoLogEntry> = conn
        .query_row(
            "SELECT id, session_id, action_kind, description, undo_payload_json, undone, created_at
             FROM agent_undo_log
             WHERE id = ?1 AND undone = 0
             LIMIT 1",
            params![id],
            |row| {
                Ok(UndoLogEntry {
                    id: row.get(0)?,
                    session_id: row.get(1)?,
                    action_kind: row.get(2)?,
                    description: row.get(3)?,
                    undo_payload_json: row.get(4)?,
                    undone: row.get::<_, i64>(5)? != 0,
                    created_at: row.get(6)?,
                })
            },
        )
        .optional()?;
    Ok(entry)
}

pub fn mark_undo_entry_completed(conn: &Connection, id: i64) -> Result<()> {
    conn.execute(
        "UPDATE agent_undo_log SET undone = 1 WHERE id = ?1",
        params![id],
    )?;
    Ok(())
}

pub fn pop_latest_undo_entry(conn: &Connection) -> Result<Option<UndoLogEntry>> {
    let entry = peek_latest_undo_entry(conn)?;
    if let Some(ref e) = entry {
        mark_undo_entry_completed(conn, e.id)?;
    }
    Ok(entry)
}

pub fn list_recent_undo_entries(conn: &Connection, limit: u32) -> Result<Vec<UndoLogEntry>> {
    let mut stmt = conn.prepare(
        "SELECT id, session_id, action_kind, description, undo_payload_json, undone, created_at
         FROM agent_undo_log
         ORDER BY id DESC
         LIMIT ?1",
    )?;
    let rows: Result<Vec<_>, _> = stmt
        .query_map(params![limit], |row| {
            Ok(UndoLogEntry {
                id: row.get(0)?,
                session_id: row.get(1)?,
                action_kind: row.get(2)?,
                description: row.get(3)?,
                undo_payload_json: row.get(4)?,
                undone: row.get::<_, i64>(5)? != 0,
                created_at: row.get(6)?,
            })
        })?
        .collect();
    rows
}

pub fn delete_old_chat_messages(conn: &Connection, session_id: &str, keep_last: u32) -> Result<()> {
    conn.execute(
        "DELETE FROM chat_messages WHERE session_id = ?1 AND id NOT IN (
            SELECT id FROM chat_messages
            WHERE session_id = ?1
            ORDER BY created_at DESC, rowid DESC
            LIMIT ?2
        )",
        params![session_id, keep_last],
    )?;

    // Ensure sliding-window pruning never leaves an orphan assistant ("agent")
    // reply at the very start of the retained conversation history.
    if keep_last > 1 {
        let remaining_count: i64 = conn
            .query_row(
                "SELECT COUNT(*) FROM chat_messages WHERE session_id = ?1",
                params![session_id],
                |row| row.get(0),
            )
            .unwrap_or(0);
        if remaining_count > 1 {
            let oldest: Option<(String, String)> = conn
                .query_row(
                    "SELECT id, role FROM chat_messages
                     WHERE session_id = ?1
                     ORDER BY created_at ASC, rowid ASC
                     LIMIT 1",
                    params![session_id],
                    |row| Ok((row.get(0)?, row.get(1)?)),
                )
                .optional()?;
            if let Some((oldest_id, oldest_role)) = oldest {
                if oldest_role == "agent" {
                    conn.execute(
                        "DELETE FROM chat_messages WHERE id = ?1",
                        params![oldest_id],
                    )?;
                }
            }
        }
    }
    Ok(())
}

#[derive(Serialize, Clone, Debug)]
pub struct PairedDevice {
    pub id: String,
    pub name: String,
    pub token_hash: String,
    pub permission_level: String,
    pub created_at: i64,
    pub last_seen_at: Option<i64>,
}

pub fn add_paired_device(
    conn: &Connection,
    id: &str,
    name: &str,
    token_hash: &str,
    permission_level: &str,
) -> Result<()> {
    conn.execute(
        "INSERT INTO paired_devices (id, name, token_hash, permission_level) VALUES (?1, ?2, ?3, ?4)",
        params![id, name, token_hash, permission_level],
    )?;
    Ok(())
}

pub fn get_paired_device_by_token_hash(
    conn: &Connection,
    token_hash: &str,
) -> Result<Option<PairedDevice>> {
    let mut stmt = conn.prepare(
        "SELECT id, name, token_hash, permission_level, created_at, last_seen_at
         FROM paired_devices WHERE token_hash = ?1 LIMIT 1",
    )?;
    let mut rows = stmt.query_map(params![token_hash], |row| {
        Ok(PairedDevice {
            id: row.get(0)?,
            name: row.get(1)?,
            token_hash: row.get(2)?,
            permission_level: row.get(3)?,
            created_at: row.get(4)?,
            last_seen_at: row.get(5)?,
        })
    })?;
    rows.next().transpose()
}

pub fn list_paired_devices(conn: &Connection) -> Result<Vec<PairedDevice>> {
    let mut stmt = conn.prepare(
        "SELECT id, name, token_hash, permission_level, created_at, last_seen_at
         FROM paired_devices ORDER BY created_at DESC",
    )?;
    let devices: Result<Vec<_>, _> = stmt
        .query_map([], |row| {
            Ok(PairedDevice {
                id: row.get(0)?,
                name: row.get(1)?,
                token_hash: row.get(2)?,
                permission_level: row.get(3)?,
                created_at: row.get(4)?,
                last_seen_at: row.get(5)?,
            })
        })?
        .collect();
    devices
}

pub fn delete_paired_device(conn: &Connection, id: &str) -> Result<()> {
    conn.execute("DELETE FROM paired_devices WHERE id = ?1", params![id])?;
    Ok(())
}

pub fn touch_paired_device(conn: &Connection, id: &str) -> Result<()> {
    conn.execute(
        "UPDATE paired_devices SET last_seen_at = strftime('%s', 'now') WHERE id = ?1",
        params![id],
    )?;
    Ok(())
}

pub fn add_agent_memory(conn: &Connection, memory_type: &str, content: &str) -> Result<()> {
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let id = stable_id(&format!("mem|{}", nanos));
    conn.execute(
        "INSERT INTO agent_memory (id, type, content) VALUES (?1, ?2, ?3)",
        params![&id, memory_type, content],
    )?;
    Ok(())
}

pub fn search_agent_memory(conn: &Connection, query: &str, limit: u32) -> Result<Vec<String>> {
    let clean_query = query
        .chars()
        .map(|c| if c.is_alphanumeric() { c } else { ' ' })
        .collect::<String>();
    let tokens: Vec<&str> = clean_query.split_whitespace().collect();
    if tokens.is_empty() {
        return Ok(Vec::new());
    }

    // Quote each sanitized token so FTS5 boolean keywords ("and", "or", "not", "near")
    // are matched literally and never trigger FTS5 syntax errors.
    let fts_query = tokens
        .iter()
        .map(|w| format!("\"{}\"", w))
        .collect::<Vec<_>>()
        .join(" OR ");

    let mut stmt = conn.prepare(
        "SELECT content FROM agent_memory_fts 
         WHERE agent_memory_fts MATCH ?1 
         ORDER BY bm25(agent_memory_fts) 
         LIMIT ?2",
    )?;
    let results: Result<Vec<String>, _> = stmt
        .query_map(params![fts_query, limit], |row| row.get(0))?
        .collect();
    results
}
pub fn get_all_agent_memories(conn: &Connection) -> Result<Vec<AgentMemory>> {
    let mut stmt = conn.prepare(
        "SELECT id, type, content, created_at FROM agent_memory ORDER BY created_at DESC",
    )?;
    let results: Result<Vec<AgentMemory>, _> = stmt
        .query_map([], |row| {
            Ok(AgentMemory {
                id: row.get(0)?,
                r#type: row.get(1)?,
                content: row.get(2)?,
                created_at: row.get(3)?,
            })
        })?
        .collect();
    results
}

pub fn delete_agent_memory(conn: &Connection, id: &str) -> Result<()> {
    conn.execute("DELETE FROM agent_memory WHERE id = ?1", params![id])?;
    Ok(())
}

pub fn clear_agent_memories(conn: &Connection) -> Result<()> {
    conn.execute("DELETE FROM agent_memory", [])?;
    Ok(())
}

pub fn get_consolidatable_memory(conn: &Connection) -> Result<Vec<(String, String)>> {
    let mut stmt =
        conn.prepare("SELECT id, content FROM agent_memory WHERE type IN ('fact', 'summary')")?;
    let results: Result<Vec<(String, String)>, _> = stmt
        .query_map([], |row| Ok((row.get(0)?, row.get(1)?)))?
        .collect();
    results
}

pub fn replace_consolidated_memory(
    conn: &Connection,
    ids_to_delete: &[String],
    new_content: &str,
) -> Result<()> {
    for id in ids_to_delete {
        conn.execute("DELETE FROM agent_memory WHERE id = ?1", params![id])?;
    }
    if !new_content.is_empty() {
        add_agent_memory(conn, "summary", new_content)?;
    }
    Ok(())
}

/// Optimistically commits consolidated memories into SQLite.
///
/// Ensures all candidate records still exist and their contents have not been
/// modified or deleted while awaiting the LLM response.
///
/// Returns:
/// - `Ok(true)` if validation passed and the transaction was committed cleanly.
/// - `Ok(false)` if any candidate record was deleted or modified (transaction rolled back safely).
/// - `Err(...)` if a database I/O error occurred.
pub fn replace_consolidated_memory_optimistic(
    conn: &Connection,
    candidates: &[(String, String)],
    new_content: &str,
) -> Result<bool> {
    if candidates.is_empty() {
        return Ok(false);
    }
    let trimmed = new_content.trim();
    if trimmed.is_empty() {
        return Ok(false);
    }

    let tx = conn.unchecked_transaction()?;

    // Step 1: Verify all candidate records exist and have identical content
    {
        let mut check_stmt = tx.prepare("SELECT content FROM agent_memory WHERE id = ?1")?;

        for (id, expected_content) in candidates {
            let current_content: Option<String> = check_stmt
                .query_row(params![id], |row| row.get(0))
                .optional()?;

            match current_content {
                Some(actual) if actual == *expected_content => {
                    // Record intact
                }
                Some(_) => {
                    log::warn!(
                        "Dream consolidation conflict: memory '{}' was modified concurrently. Aborting.",
                        id
                    );
                    return Ok(false);
                }
                None => {
                    log::warn!(
                        "Dream consolidation conflict: memory '{}' was deleted concurrently. Aborting.",
                        id
                    );
                    return Ok(false);
                }
            }
        }
    }

    // Step 2: Delete old candidate records
    {
        let mut del_stmt = tx.prepare("DELETE FROM agent_memory WHERE id = ?1")?;
        for (id, _) in candidates {
            del_stmt.execute(params![id])?;
        }
    }

    // Step 3: Insert new consolidated memory
    let new_id = uuid::Uuid::new_v4().to_string();
    tx.execute(
        "INSERT INTO agent_memory (id, type, content) VALUES (?1, 'summary', ?2)",
        params![new_id, trimmed],
    )?;

    // Step 4: Commit transaction atomically
    tx.commit()?;
    Ok(true)
}

/// Persist an evidence-backed operational lesson (`type = 'tool_guidance'`) extracted
/// by the Harness² Experience Reflector, deduplicating by content.
pub fn upsert_tool_guidance_lesson(conn: &Connection, lesson: &str) -> Result<bool> {
    let trimmed = lesson.trim();
    if trimmed.is_empty() {
        return Ok(false);
    }
    let existing: Option<String> = conn
        .query_row(
            "SELECT id FROM agent_memory WHERE type = 'tool_guidance' AND content = ?1 LIMIT 1",
            params![trimmed],
            |row| row.get(0),
        )
        .optional()?;
    if existing.is_some() {
        return Ok(false);
    }
    add_agent_memory(conn, "tool_guidance", trimmed)?;
    // Cap tool_guidance rows at 30 most recent entries so the playbook stays sharp
    let _ = conn.execute(
        "DELETE FROM agent_memory WHERE type = 'tool_guidance' AND id NOT IN (
            SELECT id FROM agent_memory WHERE type = 'tool_guidance' ORDER BY created_at DESC, rowid DESC LIMIT 30
        )",
        [],
    );
    Ok(true)
}

/// Fetch relevant `tool_guidance` and `reasoning` lessons for a given System-1 primary intent.
pub fn get_tool_guidance_lessons(
    conn: &Connection,
    intent_filter: Option<&str>,
    limit: usize,
) -> Result<Vec<String>> {
    let mut stmt = conn.prepare(
        "SELECT content FROM agent_memory
         WHERE type IN ('tool_guidance', 'reasoning')
         ORDER BY created_at DESC, rowid DESC
         LIMIT 30",
    )?;
    let all_rows: Vec<String> = stmt
        .query_map([], |row| row.get(0))?
        .filter_map(|r| r.ok())
        .collect();

    if let Some(intent) = intent_filter.filter(|s| !s.is_empty() && *s != "general_chat") {
        let tag = format!("intent={}", intent);
        let mut prioritized = Vec::new();
        let mut general = Vec::new();
        for item in all_rows {
            if item.contains(&tag) || !item.contains("intent=") {
                prioritized.push(item);
            } else {
                general.push(item);
            }
        }
        prioritized.extend(general);
        prioritized.truncate(limit);
        Ok(prioritized)
    } else {
        Ok(all_rows.into_iter().take(limit).collect())
    }
}

// ---------------------------------------------------------------------------
// Stream -> local file matches
// ---------------------------------------------------------------------------

/// Remember that `video_id` is the same recording as local track `track_id`.
pub fn save_stream_match(
    conn: &Connection,
    video_id: &str,
    track_id: &str,
    offset_seconds: f64,
) -> Result<()> {
    conn.execute(
        "INSERT INTO stream_matches (video_id, track_id, offset_seconds)
         VALUES (?1, ?2, ?3)
         ON CONFLICT(video_id) DO UPDATE SET
             track_id = excluded.track_id,
             offset_seconds = excluded.offset_seconds",
        params![video_id, track_id, offset_seconds],
    )?;
    Ok(())
}

/// Look up a previously confirmed match. Returns `(track_id, file_path, offset)`.
///
/// Joins `tracks` so a match whose row was deleted simply disappears instead of
/// handing back a dangling id.
pub fn get_stream_match(
    conn: &Connection,
    video_id: &str,
) -> Result<Option<(String, String, f64)>> {
    conn.query_row(
        "SELECT sm.track_id, t.file_path, sm.offset_seconds
         FROM stream_matches sm
         JOIN tracks t ON t.id = sm.track_id
         WHERE sm.video_id = ?1 AND t.source_type = 'file'",
        params![video_id],
        |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
    )
    .optional()
}

/// Resolve many `video_id`s to their confirmed local track in one pass.
///
/// `get_stream_match` answers for the one stream about to play. Building a
/// queue asks about every entry at once — one call per entry would take the
/// same connection lock N times just to learn which entries are duplicates of
/// each other. Unknown ids are simply absent from the result.
pub fn get_stream_matches(
    conn: &Connection,
    video_ids: &[String],
) -> Result<Vec<(String, String)>> {
    let mut matches = Vec::new();
    // SQLite caps host parameters per statement (999 on older builds), and a
    // search page can hand us more ids than that.
    for chunk in video_ids.chunks(500) {
        if chunk.is_empty() {
            continue;
        }
        let placeholders = std::iter::repeat_n("?", chunk.len())
            .collect::<Vec<_>>()
            .join(",");
        let sql = format!(
            "SELECT sm.video_id, sm.track_id
             FROM stream_matches sm
             JOIN tracks t ON t.id = sm.track_id
             WHERE t.source_type = 'file' AND sm.video_id IN ({placeholders})"
        );
        let mut stmt = conn.prepare(&sql)?;
        let rows = stmt.query_map(rusqlite::params_from_iter(chunk), |row| {
            Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
        })?;
        for row in rows {
            matches.push(row?);
        }
    }
    Ok(matches)
}

pub fn delete_stream_match(conn: &Connection, video_id: &str) -> Result<()> {
    conn.execute(
        "DELETE FROM stream_matches WHERE video_id = ?1",
        params![video_id],
    )?;
    Ok(())
}

// ---------------------------------------------------------------------------
// EQ Presets
// ---------------------------------------------------------------------------

pub fn save_eq_preset(
    conn: &Connection,
    id: &str,
    name: &str,
    gains: &[f32],
    is_custom: bool,
) -> Result<()> {
    let gains_json = serde_json::to_string(gains).unwrap_or_else(|_| "[]".to_string());
    conn.execute(
        "INSERT INTO eq_presets (id, name, gains, is_custom) 
         VALUES (?1, ?2, ?3, ?4) 
         ON CONFLICT(id) DO UPDATE SET name=excluded.name, gains=excluded.gains",
        params![id, name, gains_json, is_custom],
    )?;
    Ok(())
}

pub fn get_eq_presets(conn: &Connection) -> Result<Vec<EqPreset>> {
    let mut stmt =
        conn.prepare("SELECT id, name, gains, is_custom FROM eq_presets ORDER BY name ASC")?;
    let presets: Result<Vec<EqPreset>, _> = stmt
        .query_map([], |row| {
            let gains_str: String = row.get(2)?;
            let gains: Vec<f32> = serde_json::from_str(&gains_str).unwrap_or_default();
            Ok(EqPreset {
                id: row.get(0)?,
                name: row.get(1)?,
                gains,
                is_custom: row.get::<_, bool>(3)?,
            })
        })?
        .collect();
    presets
}

pub fn delete_eq_preset(conn: &Connection, id: &str) -> Result<()> {
    conn.execute("DELETE FROM eq_presets WHERE id = ?1", params![id])?;
    Ok(())
}

// ---------------------------------------------------------------------------
// Track EQ Cache (Wave 3 / G6)
// ---------------------------------------------------------------------------

pub fn get_cached_track_eq(conn: &Connection, track_id: &str) -> Result<Option<Vec<f32>>> {
    let mut stmt = conn.prepare("SELECT bands FROM track_eq_cache WHERE track_id = ?1")?;
    let mut rows = stmt.query(params![track_id])?;
    if let Some(row) = rows.next()? {
        let bands_str: String = row.get(0)?;
        let bands: Vec<f32> = serde_json::from_str(&bands_str).unwrap_or_default();
        if bands.len() == 10 {
            return Ok(Some(bands));
        }
    }
    Ok(None)
}

pub fn cache_track_eq(conn: &Connection, track_id: &str, bands: &[f32]) -> Result<()> {
    if bands.len() != 10 {
        return Err(rusqlite::Error::InvalidQuery);
    }
    let bands_str = serde_json::to_string(bands).map_err(|_| rusqlite::Error::InvalidQuery)?;
    conn.execute(
        "INSERT INTO track_eq_cache (track_id, bands, created_at)
         VALUES (?1, ?2, strftime('%s', 'now'))
         ON CONFLICT(track_id) DO UPDATE SET bands=excluded.bands, created_at=excluded.created_at",
        params![track_id, bands_str],
    )?;
    Ok(())
}

pub fn get_track_eq_cache(conn: &Connection, track_id: &str) -> Result<Option<Vec<f32>>> {
    get_cached_track_eq(conn, track_id)
}

pub fn save_track_eq_cache(conn: &Connection, track_id: &str, bands: &[f32]) -> Result<()> {
    cache_track_eq(conn, track_id, bands)
}

// ---------------------------------------------------------------------------
// Track Lyrics Persistence (Wave 2 / R2)
// ---------------------------------------------------------------------------

pub fn save_track_lyrics(
    conn: &Connection,
    track_id: &str,
    title: Option<&str>,
    artist: Option<&str>,
    lrc_content: &str,
    source: &str,
) -> Result<()> {
    save_track_lyrics_with_meta(
        conn,
        track_id,
        title,
        artist,
        lrc_content,
        source,
        None,
        None,
        None,
        2,
    )
}

#[allow(clippy::too_many_arguments)]
pub fn save_track_lyrics_with_meta(
    conn: &Connection,
    track_id: &str,
    title: Option<&str>,
    artist: Option<&str>,
    lrc_content: &str,
    source: &str,
    matched_title: Option<&str>,
    matched_artist: Option<&str>,
    lrclib_id: Option<i64>,
    matcher_version: i64,
) -> Result<()> {
    conn.execute(
        "INSERT INTO track_lyrics (
            track_id, title, artist, lrc_content, source, synced_at,
            matched_title, matched_artist, lrclib_id, matcher_version
         )
         VALUES (?1, ?2, ?3, ?4, ?5, strftime('%s', 'now'), ?6, ?7, ?8, ?9)
         ON CONFLICT(track_id) DO UPDATE SET
            title = COALESCE(excluded.title, track_lyrics.title),
            artist = COALESCE(excluded.artist, track_lyrics.artist),
            lrc_content = excluded.lrc_content,
            source = excluded.source,
            synced_at = excluded.synced_at,
            matched_title = excluded.matched_title,
            matched_artist = excluded.matched_artist,
            lrclib_id = excluded.lrclib_id,
            matcher_version = excluded.matcher_version",
        params![
            track_id,
            title,
            artist,
            lrc_content,
            source,
            matched_title,
            matched_artist,
            lrclib_id,
            matcher_version
        ],
    )?;
    Ok(())
}

pub fn get_track_lyrics(conn: &Connection, track_id: &str) -> Result<Option<TrackLyrics>> {
    let mut stmt = conn.prepare(
        "SELECT track_id, title, artist, lrc_content, source, synced_at,
                matched_title, matched_artist, lrclib_id, COALESCE(matcher_version, 1)
         FROM track_lyrics WHERE track_id = ?1",
    )?;
    let mut rows = stmt.query(params![track_id])?;
    if let Some(row) = rows.next()? {
        Ok(Some(TrackLyrics {
            track_id: row.get(0)?,
            title: row.get(1)?,
            artist: row.get(2)?,
            lrc_content: row.get(3)?,
            source: row.get(4)?,
            synced_at: row.get(5)?,
            matched_title: row.get(6)?,
            matched_artist: row.get(7)?,
            lrclib_id: row.get(8)?,
            matcher_version: row.get(9)?,
        }))
    } else {
        Ok(None)
    }
}

pub fn get_track_lyrics_by_title_artist(
    conn: &Connection,
    title: &str,
    artist: &str,
) -> Result<Option<TrackLyrics>> {
    let mut stmt = conn.prepare(
        "SELECT track_id, title, artist, lrc_content, source, synced_at,
                matched_title, matched_artist, lrclib_id, COALESCE(matcher_version, 1)
         FROM track_lyrics
         WHERE LOWER(TRIM(title)) = LOWER(TRIM(?1))
           AND LOWER(TRIM(artist)) = LOWER(TRIM(?2))
           AND (source != 'lrclib' OR COALESCE(matcher_version, 1) >= 2)
         ORDER BY synced_at DESC LIMIT 1",
    )?;
    let mut rows = stmt.query(params![title, artist])?;
    if let Some(row) = rows.next()? {
        Ok(Some(TrackLyrics {
            track_id: row.get(0)?,
            title: row.get(1)?,
            artist: row.get(2)?,
            lrc_content: row.get(3)?,
            source: row.get(4)?,
            synced_at: row.get(5)?,
            matched_title: row.get(6)?,
            matched_artist: row.get(7)?,
            lrclib_id: row.get(8)?,
            matcher_version: row.get(9)?,
        }))
    } else {
        Ok(None)
    }
}

pub fn delete_track_lyrics(conn: &Connection, track_id: &str) -> Result<()> {
    conn.execute("DELETE FROM track_lyrics WHERE track_id = ?1", params![track_id])?;
    Ok(())
}

// ---------------------------------------------------------------------------
// Internal helpers
// ---------------------------------------------------------------------------

pub fn get_genres(conn: &Connection) -> Result<Vec<String>> {
    let mut stmt = conn.prepare("SELECT DISTINCT genre FROM tracks WHERE genre IS NOT NULL AND genre != '' ORDER BY genre ASC")?;
    let genres: Result<Vec<String>, _> = stmt.query_map([], |row| row.get(0))?.collect();
    genres
}

/// Map a joined `tracks` result set row to the flat `Track` struct.
pub(crate) fn track_row_mapper(row: &Row) -> Result<Track> {
    Ok(Track {
        id: row.get(0)?,
        title: row.get(1)?,
        duration: row.get(2)?,
        cover_url: row.get::<_, Option<String>>(3)?.unwrap_or_default(),
        file_path: row.get(4)?,
        artist: row
            .get::<_, Option<String>>(5)?
            .unwrap_or_else(|| "Unknown Artist".to_string()),
        album: row
            .get::<_, Option<String>>(6)?
            .unwrap_or_else(|| "Unknown Album".to_string()),
        is_favorite: row.get(7)?,
        play_count: row.get(8)?,
        genre: row.get(9)?,
        source_type: row.get(10)?,
        video_id: row.get(11)?,
        year: row.get::<_, Option<u32>>(12).ok().flatten(),
    })
}

/// Produce a stable 16-character hex ID from an arbitrary string.
pub fn stable_id(input: &str) -> String {
    use sha2::{Digest, Sha256};
    let mut hasher = Sha256::new();
    hasher.update(input.as_bytes());
    let hash = format!("{:x}", hasher.finalize());
    hash.chars().take(16).collect()
}

/// Escape a raw user query for FTS5 `MATCH`.
///
/// FTS5 queries treat double quotes and some punctuation specially; wrapping
/// the input in double quotes and escaping embedded quotes keeps searches safe
/// and intuitive.
fn fts5_escape(query: &str) -> String {
    let escaped = query.replace('"', "\"\"");
    format!("\"{}\"", escaped)
}

#[derive(Serialize)]
pub struct GlobalSearchResult {
    pub library_tracks: Vec<Track>,
    pub youtube_tracks: Vec<Track>,
    pub youtube_collections: Vec<crate::downloader::YouTubeCollection>,
}

#[tauri::command]
pub async fn global_search(
    state: tauri::State<'_, DbState>,
    query: String,
    source: String,
    yt_limit: Option<u32>,
) -> Result<GlobalSearchResult, String> {
    global_search_with_persist(state, query, source, yt_limit, true).await
}

/// Persist valid playable YouTube single-video rows as background FK placeholders
/// (`in_library = 0`) only when caller policy permits it (host / paired write clients).
pub fn persist_youtube_results_if_enabled(
    conn: &Connection,
    youtube_tracks: &[Track],
    persist_youtube: bool,
) {
    if persist_youtube && !youtube_tracks.is_empty() {
        for yt_track in youtube_tracks {
            if yt_track.source_type == SourceType::Stream {
                let valid_vid = yt_track
                    .video_id
                    .as_deref()
                    .is_some_and(crate::streamer::is_valid_video_id);
                if !valid_vid || yt_track.duration == 0 {
                    continue;
                }
            }
            let _ = insert_track(conn, yt_track);
        }
    }
}

pub async fn global_search_with_persist(
    state: tauri::State<'_, DbState>,
    query: String,
    source: String,
    yt_limit: Option<u32>,
    persist_youtube: bool,
) -> Result<GlobalSearchResult, String> {
    let mut library_tracks = Vec::new();
    let mut youtube_tracks = Vec::new();
    let mut youtube_collections = Vec::new();
    let trimmed = query.trim().to_string();

    if trimmed.is_empty() {
        return Ok(GlobalSearchResult {
            library_tracks,
            youtube_tracks,
            youtube_collections,
        });
    }

    if source == "library" || source == "both" {
        if let Ok(conn) = state.reader() {
            library_tracks = search_tracks(&conn, &trimmed).unwrap_or_default();
        }
    }

    if source == "youtube" || source == "both" {
        let yt_query = trimmed.clone();
        let limit = yt_limit.unwrap_or(20);
        let (results, collections) = tokio::task::spawn_blocking(move || {
            crate::downloader::search_youtube_classified(yt_query, Some(limit))
        })
        .await
        .map_err(|e| format!("YouTube search task failed: {}", e))?
        .map_err(|e| format!("YouTube search unavailable: {}", e))?;

        youtube_tracks = results
            .iter()
            .map(|r| {
                crate::streamer::stream_track_to_db_track(
                    &crate::streamer::search_result_to_stream(r),
                )
            })
            .collect();
        youtube_collections = collections;
        if persist_youtube && !youtube_tracks.is_empty() {
            if let Ok(conn) = state.conn.lock() {
                persist_youtube_results_if_enabled(&conn, &youtube_tracks, true);
            }
        }
    }

    Ok(GlobalSearchResult {
        library_tracks,
        youtube_tracks,
        youtube_collections,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use rusqlite::Connection;

    /// Helper: open an in-memory DB and run migrations.
    fn test_db() -> Connection {
        let conn = Connection::open_in_memory().unwrap();
        optimize_connection(&conn).unwrap();
        init_db(&conn).unwrap();
        conn
    }

    /// Helper: create a sample Track with customizable fields.
    fn sample_track(id: &str, title: &str, artist: &str, album: &str) -> Track {
        Track {
            id: id.to_string(),
            title: title.to_string(),
            artist: artist.to_string(),
            album: album.to_string(),
            duration: 180,
            cover_url: "https://example.com/cover.jpg".to_string(),
            file_path: format!("/music/{}/{}.mp3", artist, title),
            is_favorite: false,
            play_count: 0,
            genre: Some("Pop".to_string()),
            source_type: SourceType::File,
            video_id: None,
            year: None,
        }
    }

    /// Helper: insert N sample tracks and return them.
    fn insert_sample_tracks(conn: &Connection, count: usize) -> Vec<Track> {
        let mut tracks = Vec::new();
        for i in 0..count {
            let t = Track {
                id: stable_id(&format!("track_{}", i)),
                title: format!("Song {}", i),
                artist: format!("Artist {}", i % 3),
                album: format!("Album {}", i % 5),
                duration: 120 + i as u32 * 30,
                cover_url: "".to_string(),
                file_path: format!("/music/song_{}.mp3", i),
                is_favorite: false,
                play_count: 0,
                genre: Some(
                    match i % 4 {
                        0 => "Pop",
                        1 => "Rock",
                        2 => "Jazz",
                        _ => "Classical",
                    }
                    .to_string(),
                ),
                source_type: SourceType::File,
                video_id: None,
                year: None,
            };
            insert_track(conn, &t).unwrap();
            tracks.push(t);
        }
        tracks
    }

    // ── Schema & Initialization ───────────────────────────────────────

    #[test]
    fn test_open_db_creates_tables() {
        let conn = test_db();
        let tables: Vec<String> = conn
            .prepare("SELECT name FROM sqlite_master WHERE type='table' ORDER BY name")
            .unwrap()
            .query_map([], |row| row.get(0))
            .unwrap()
            .filter_map(|r| r.ok())
            .collect();

        assert!(
            tables.contains(&"artists".to_string()),
            "missing artists table"
        );
        assert!(
            tables.contains(&"albums".to_string()),
            "missing albums table"
        );
        assert!(
            tables.contains(&"tracks".to_string()),
            "missing tracks table"
        );
        assert!(
            tables.contains(&"playlists".to_string()),
            "missing playlists table"
        );
        assert!(
            tables.contains(&"playlist_tracks".to_string()),
            "missing playlist_tracks table"
        );
        assert!(
            tables.contains(&"playback_history".to_string()),
            "missing playback_history table"
        );
        assert!(
            tables.contains(&"library_folders".to_string()),
            "missing library_folders table"
        );
        assert!(
            tables.contains(&"chat_sessions".to_string()),
            "missing chat_sessions table"
        );
        assert!(
            tables.contains(&"chat_messages".to_string()),
            "missing chat_messages table"
        );
        assert!(
            tables.contains(&"agent_memory".to_string()),
            "missing agent_memory table"
        );
    }

    #[test]
    fn test_init_db_idempotent() {
        let conn = test_db();
        // Running init_db again should not error
        init_db(&conn).unwrap();
        init_db(&conn).unwrap();
    }

    // ── stable_id ─────────────────────────────────────────────────────

    #[test]
    fn test_stable_id_deterministic() {
        let a = stable_id("hello world");
        let b = stable_id("hello world");
        assert_eq!(a, b, "same input should produce same output");
    }

    #[test]
    fn test_stable_id_different_inputs() {
        let a = stable_id("hello");
        let b = stable_id("world");
        assert_ne!(a, b, "different inputs should produce different outputs");
    }

    #[test]
    fn test_stable_id_length() {
        let id = stable_id("any arbitrary string");
        assert_eq!(id.len(), 16, "stable_id should always be 16 chars");
    }

    #[test]
    fn test_stable_id_hex_chars() {
        let id = stable_id("test input 🎵");
        assert!(
            id.chars().all(|c| c.is_ascii_hexdigit()),
            "stable_id should only contain hex characters, got: {}",
            id
        );
    }

    // ── fts5_escape ───────────────────────────────────────────────────

    #[test]
    fn test_fts5_escape_plain_text() {
        assert_eq!(fts5_escape("hello"), "\"hello\"");
    }

    #[test]
    fn test_fts5_escape_double_quotes() {
        assert_eq!(fts5_escape("say \"hi\""), "\"say \"\"hi\"\"\"");
    }

    #[test]
    fn test_fts5_escape_special_chars() {
        let result = fts5_escape("foo*bar+baz");
        assert!(result.starts_with('"') && result.ends_with('"'));
    }

    #[test]
    fn test_fts5_escape_vietnamese() {
        let result = fts5_escape("Bạn ơi hãy hát");
        assert_eq!(result, "\"Bạn ơi hãy hát\"");
    }

    // ── insert_track ──────────────────────────────────────────────────

    #[test]
    fn test_insert_track_creates_artist_album() {
        let conn = test_db();
        let track = sample_track("t1", "My Song", "My Artist", "My Album");
        insert_track(&conn, &track).unwrap();

        let artists = get_artists(&conn).unwrap();
        assert_eq!(artists.len(), 1);
        assert_eq!(artists[0].name, "My Artist");

        let albums = get_albums(&conn).unwrap();
        assert_eq!(albums.len(), 1);
        assert_eq!(albums[0].title, "My Album");
    }

    #[test]
    fn test_insert_track_upsert_on_same_path() {
        let conn = test_db();
        let mut track = sample_track("t1", "Original Title", "Artist", "Album");
        track.file_path = "/music/song.mp3".to_string();
        insert_track(&conn, &track).unwrap();

        // Update with same file_path but different title
        let mut track2 = sample_track("t2", "Updated Title", "Artist", "Album");
        track2.file_path = "/music/song.mp3".to_string();
        insert_track(&conn, &track2).unwrap();

        let tracks = get_all_tracks(&conn).unwrap();
        assert_eq!(tracks.len(), 1, "should have exactly 1 track (upserted)");
        assert_eq!(tracks[0].title, "Updated Title");
    }

    #[test]
    fn test_insert_different_tracks_same_album() {
        let conn = test_db();
        let t1 = sample_track("t1", "Song A", "Artist X", "Shared Album");
        let t2 = Track {
            file_path: "/music/Artist X/song_b.mp3".to_string(),
            ..sample_track("t2", "Song B", "Artist X", "Shared Album")
        };
        insert_track(&conn, &t1).unwrap();
        insert_track(&conn, &t2).unwrap();

        let albums = get_albums(&conn).unwrap();
        assert_eq!(
            albums.len(),
            1,
            "same artist+album should create only 1 album row"
        );

        let tracks = get_all_tracks(&conn).unwrap();
        assert_eq!(tracks.len(), 2);
    }

    // ── get_all_tracks ────────────────────────────────────────────────

    #[test]
    fn test_get_all_tracks_empty_db() {
        let conn = test_db();
        let tracks = get_all_tracks(&conn).unwrap();
        assert!(tracks.is_empty(), "empty DB should return no tracks");
    }

    #[test]
    fn test_get_all_tracks_returns_all() {
        let conn = test_db();
        insert_sample_tracks(&conn, 5);
        let tracks = get_all_tracks(&conn).unwrap();
        assert_eq!(tracks.len(), 5);
    }

    #[test]
    fn test_get_all_tracks_has_correct_fields() {
        let conn = test_db();
        let track = sample_track("t1", "Test Song", "Test Artist", "Test Album");
        insert_track(&conn, &track).unwrap();

        let tracks = get_all_tracks(&conn).unwrap();
        assert_eq!(tracks.len(), 1);
        let t = &tracks[0];
        assert_eq!(t.title, "Test Song");
        assert_eq!(t.artist, "Test Artist");
        assert_eq!(t.album, "Test Album");
        assert_eq!(t.duration, 180);
        assert_eq!(t.genre, Some("Pop".to_string()));
        assert!(!t.is_favorite);
        assert_eq!(t.play_count, 0);
    }

    // ── search_tracks ─────────────────────────────────────────────────

    #[test]
    fn test_search_tracks_empty_query() {
        let conn = test_db();
        insert_sample_tracks(&conn, 5);
        let result = search_tracks(&conn, "").unwrap();
        assert_eq!(result.len(), 5, "empty query should return all tracks");
    }

    #[test]
    fn test_search_tracks_by_title() {
        let conn = test_db();
        insert_sample_tracks(&conn, 10);
        let result = search_tracks(&conn, "Song 3").unwrap();
        assert!(!result.is_empty(), "should find Song 3");
        assert!(result.iter().any(|t| t.title == "Song 3"));
    }

    #[test]
    fn test_search_tracks_by_artist() {
        let conn = test_db();
        insert_sample_tracks(&conn, 10);
        let result = search_tracks(&conn, "Artist 0").unwrap();
        assert!(!result.is_empty(), "should find tracks by Artist 0");
    }

    #[test]
    fn test_search_tracks_no_results() {
        let conn = test_db();
        insert_sample_tracks(&conn, 5);
        let result = search_tracks(&conn, "xyznonexistent").unwrap();
        assert!(result.is_empty(), "non-matching query should return empty");
    }

    // ── get_tracks_by_genre ───────────────────────────────────────────

    #[test]
    fn test_get_tracks_by_genre() {
        let conn = test_db();
        insert_sample_tracks(&conn, 12);
        let result = get_tracks_by_genre(&conn, "Rock").unwrap();
        assert!(!result.is_empty(), "should find Rock tracks");
        // At least the ones with genre=Rock should be present
        for t in &result {
            if t.genre.as_deref() == Some("Rock") {
                return; // found at least one
            }
        }
        panic!("no Rock genre track found in results");
    }

    #[test]
    fn test_get_genres_returns_distinct() {
        let conn = test_db();
        insert_sample_tracks(&conn, 12);
        let genres = get_genres(&conn).unwrap();
        // We have Pop, Rock, Jazz, Classical
        assert!(
            genres.len() >= 4,
            "should have at least 4 distinct genres, got {}",
            genres.len()
        );
        // Should be sorted
        let mut sorted = genres.clone();
        sorted.sort();
        assert_eq!(genres, sorted, "genres should be sorted alphabetically");
    }

    #[test]
    fn test_get_genres_empty_db() {
        let conn = test_db();
        let genres = get_genres(&conn).unwrap();
        assert!(genres.is_empty());
    }

    // ── toggle_favorite ───────────────────────────────────────────────

    #[test]
    fn test_toggle_favorite_on_off() {
        let conn = test_db();
        let track = sample_track("t1", "Fav Song", "Artist", "Album");
        insert_track(&conn, &track).unwrap();

        // Initially not favorite
        let tracks = get_all_tracks(&conn).unwrap();
        assert!(!tracks[0].is_favorite);

        // Toggle on
        toggle_favorite(&conn, &track.id).unwrap();
        let tracks = get_all_tracks(&conn).unwrap();
        assert!(
            tracks[0].is_favorite,
            "should be favorite after first toggle"
        );

        // Toggle off
        toggle_favorite(&conn, &track.id).unwrap();
        let tracks = get_all_tracks(&conn).unwrap();
        assert!(
            !tracks[0].is_favorite,
            "should not be favorite after second toggle"
        );
    }

    #[test]
    fn test_get_favorite_tracks() {
        let conn = test_db();
        let tracks = insert_sample_tracks(&conn, 5);

        // Favorite first and third
        toggle_favorite(&conn, &tracks[0].id).unwrap();
        toggle_favorite(&conn, &tracks[2].id).unwrap();

        let favs = get_favorite_tracks(&conn).unwrap();
        assert_eq!(favs.len(), 2, "should have exactly 2 favorites");
        assert!(favs.iter().all(|t| t.is_favorite));
    }

    // ── increment_play_count ──────────────────────────────────────────

    #[test]
    fn test_increment_play_count() {
        let conn = test_db();
        let track = sample_track("t1", "Song", "Artist", "Album");
        insert_track(&conn, &track).unwrap();

        increment_play_count(&conn, &track.id).unwrap();
        let tracks = get_all_tracks(&conn).unwrap();
        assert_eq!(tracks[0].play_count, 1);

        increment_play_count(&conn, &track.id).unwrap();
        let tracks = get_all_tracks(&conn).unwrap();
        assert_eq!(tracks[0].play_count, 2);
    }

    #[test]
    fn test_increment_play_count_creates_history() {
        let conn = test_db();
        let track = sample_track("t1", "Song", "Artist", "Album");
        insert_track(&conn, &track).unwrap();

        increment_play_count(&conn, &track.id).unwrap();
        let history = get_playback_history(&conn).unwrap();
        assert_eq!(history.len(), 1);
        assert_eq!(history[0].title, "Song");
    }

    // ── AI Spaces ─────────────────────────────────────────────────────

    #[test]
    fn test_get_daily_mix_limit() {
        let conn = test_db();
        insert_sample_tracks(&conn, 50);
        let mix = get_daily_mix(&conn).unwrap();
        assert!(mix.len() <= 20, "daily mix should be limited to 20 tracks");
        assert!(!mix.is_empty(), "daily mix should have some tracks");
    }

    #[test]
    fn test_get_focus_space_with_matching_genre() {
        let conn = test_db();
        let t = Track {
            genre: Some("Classical".to_string()),
            ..sample_track("t1", "Moonlight", "Beethoven", "Piano Sonatas")
        };
        insert_track(&conn, &t).unwrap();
        let result = get_focus_space(&conn).unwrap();
        assert!(!result.is_empty(), "Classical should match focus space");
    }

    #[test]
    fn test_get_focus_space_fallback_when_no_genre_match() {
        let conn = test_db();
        // Insert a track with non-matching genre
        let t = Track {
            genre: Some("Death Metal".to_string()),
            ..sample_track("t1", "Heavy", "Band", "Album")
        };
        insert_track(&conn, &t).unwrap();
        let result = get_focus_space(&conn).unwrap();
        // Should fall back to random tracks
        assert!(!result.is_empty(), "focus space should fallback to random");
    }

    #[test]
    fn test_get_workout_space_with_matching_genre() {
        let conn = test_db();
        let t = Track {
            genre: Some("Rock".to_string()),
            ..sample_track("t1", "Thunderstruck", "AC/DC", "The Razors Edge")
        };
        insert_track(&conn, &t).unwrap();
        let result = get_workout_space(&conn).unwrap();
        assert!(!result.is_empty(), "Rock should match workout space");
    }

    #[test]
    fn test_get_relax_space_with_matching_genre() {
        let conn = test_db();
        let t = Track {
            genre: Some("Jazz".to_string()),
            ..sample_track("t1", "Take Five", "Dave Brubeck", "Time Out")
        };
        insert_track(&conn, &t).unwrap();
        let result = get_relax_space(&conn).unwrap();
        assert!(!result.is_empty(), "Jazz should match relax space");
    }

    // ── get_similar_track ─────────────────────────────────────────────

    #[test]
    fn test_get_similar_track_same_genre() {
        let conn = test_db();
        let t1 = Track {
            genre: Some("Jazz".to_string()),
            ..sample_track("t1", "Song A", "Artist", "Album A")
        };
        let t2 = Track {
            genre: Some("Jazz".to_string()),
            file_path: "/music/song_b.mp3".to_string(),
            ..sample_track("t2", "Song B", "Artist", "Album B")
        };
        insert_track(&conn, &t1).unwrap();
        insert_track(&conn, &t2).unwrap();

        let similar = get_similar_track(&conn, &t1.id).unwrap();
        assert!(similar.is_some(), "should find a similar track");
        assert_ne!(
            similar.unwrap().id,
            t1.id,
            "similar track should not be the same"
        );
    }

    #[test]
    fn test_get_similar_track_only_one_track() {
        let conn = test_db();
        let t = sample_track("t1", "Solo Song", "Solo Artist", "Solo Album");
        insert_track(&conn, &t).unwrap();

        let similar = get_similar_track(&conn, &t.id).unwrap();
        assert!(similar.is_none(), "no similar track when only one exists");
    }

    // ── Playlist CRUD ─────────────────────────────────────────────────

    #[test]
    fn test_playlist_create_get_delete() {
        let conn = test_db();
        let playlist = Playlist {
            id: "pl1".to_string(),
            name: "My Playlist".to_string(),
            description: Some("A test playlist".to_string()),
            cover_url: String::new(),
            created_at: 1000,
        };
        insert_playlist(&conn, &playlist).unwrap();

        let playlists = get_playlists(&conn).unwrap();
        assert_eq!(playlists.len(), 1);
        assert_eq!(playlists[0].name, "My Playlist");
        assert_eq!(
            playlists[0].description,
            Some("A test playlist".to_string())
        );

        delete_playlist(&conn, "pl1").unwrap();
        let playlists = get_playlists(&conn).unwrap();
        assert!(playlists.is_empty());
    }

    #[test]
    fn test_add_track_to_playlist() {
        let conn = test_db();
        let track = sample_track("t1", "Song", "Artist", "Album");
        insert_track(&conn, &track).unwrap();

        let playlist = Playlist {
            id: "pl1".to_string(),
            name: "My Playlist".to_string(),
            description: None,
            cover_url: String::new(),
            created_at: 1000,
        };
        insert_playlist(&conn, &playlist).unwrap();
        add_track_to_playlist(&conn, "pl1", &track.id).unwrap();

        let tracks = get_playlist_tracks(&conn, "pl1").unwrap();
        assert_eq!(tracks.len(), 1);
        assert_eq!(tracks[0].title, "Song");
    }

    #[test]
    fn test_add_multiple_tracks_to_playlist_position() {
        let conn = test_db();
        let t1 = sample_track("t1", "Song A", "Artist", "Album");
        let t2 = Track {
            file_path: "/music/song_b.mp3".to_string(),
            ..sample_track("t2", "Song B", "Artist", "Album")
        };
        insert_track(&conn, &t1).unwrap();
        insert_track(&conn, &t2).unwrap();

        let playlist = Playlist {
            id: "pl1".to_string(),
            name: "Test".to_string(),
            description: None,
            cover_url: String::new(),
            created_at: 1000,
        };
        insert_playlist(&conn, &playlist).unwrap();
        add_track_to_playlist(&conn, "pl1", &t1.id).unwrap();
        add_track_to_playlist(&conn, "pl1", &t2.id).unwrap();

        let tracks = get_playlist_tracks(&conn, "pl1").unwrap();
        assert_eq!(tracks.len(), 2);
    }

    /// Positions are 1-based and go sparse after a removal, so a caller's
    /// 0-based list index must be resolved as an ORDINAL, not used as a
    /// literal position value.
    #[test]
    fn test_remove_track_from_playlist_uses_ordinal_index() {
        let conn = test_db();
        let mut ids = Vec::new();
        for i in 0..3 {
            let t = Track {
                file_path: format!("/music/s{}.mp3", i),
                ..sample_track(
                    &format!("t{}", i),
                    &format!("Song {}", i),
                    "Artist",
                    "Album",
                )
            };
            insert_track(&conn, &t).unwrap();
            ids.push(t.id.clone());
        }
        let playlist = Playlist {
            id: "pl1".to_string(),
            name: "Test".to_string(),
            description: None,
            cover_url: String::new(),
            created_at: 1000,
        };
        insert_playlist(&conn, &playlist).unwrap();
        for id in &ids {
            add_track_to_playlist(&conn, "pl1", id).unwrap();
        }

        // Remove the FIRST entry (index 0) -> positions become sparse: 2, 3.
        remove_track_from_playlist(&conn, "pl1", 0).unwrap();
        let after = get_playlist_tracks(&conn, "pl1").unwrap();
        assert_eq!(after.len(), 2);
        assert_eq!(after[0].title, "Song 1");

        // Index 0 must now resolve to "Song 1" even though its position is 2.
        remove_track_from_playlist(&conn, "pl1", 0).unwrap();
        let after = get_playlist_tracks(&conn, "pl1").unwrap();
        assert_eq!(
            after.len(),
            1,
            "ordinal 0 must remove the first remaining row"
        );
        assert_eq!(after[0].title, "Song 2");
    }

    #[test]
    fn test_remove_track_from_playlist_out_of_range_is_noop() {
        let conn = test_db();
        let t = sample_track("t1", "Song", "Artist", "Album");
        insert_track(&conn, &t).unwrap();
        let playlist = Playlist {
            id: "pl1".to_string(),
            name: "Test".to_string(),
            description: None,
            cover_url: String::new(),
            created_at: 1000,
        };
        insert_playlist(&conn, &playlist).unwrap();
        add_track_to_playlist(&conn, "pl1", &t.id).unwrap();

        remove_track_from_playlist(&conn, "pl1", 99).unwrap();
        assert_eq!(get_playlist_tracks(&conn, "pl1").unwrap().len(), 1);
    }

    #[test]
    fn test_remove_track_from_playlist() {
        let conn = test_db();
        let t1 = sample_track("t1", "Song A", "Artist", "Album");
        let t2 = Track {
            file_path: "/music/song_b.mp3".to_string(),
            ..sample_track("t2", "Song B", "Artist", "Album")
        };
        insert_track(&conn, &t1).unwrap();
        insert_track(&conn, &t2).unwrap();

        let playlist = Playlist {
            id: "pl1".to_string(),
            name: "Test".to_string(),
            description: None,
            cover_url: String::new(),
            created_at: 1000,
        };
        insert_playlist(&conn, &playlist).unwrap();
        add_track_to_playlist(&conn, "pl1", &t1.id).unwrap();
        add_track_to_playlist(&conn, "pl1", &t2.id).unwrap();

        remove_track_from_playlist(&conn, "pl1", 1).unwrap();
        let tracks = get_playlist_tracks(&conn, "pl1").unwrap();
        assert_eq!(tracks.len(), 1);
    }

    // ── delete_track / clean_orphans ──────────────────────────────────

    #[test]
    fn test_delete_track_by_path() {
        let conn = test_db();
        let track = sample_track("t1", "Song", "Artist", "Album");
        insert_track(&conn, &track).unwrap();

        let deleted = delete_track_by_path(&conn, &track.file_path).unwrap();
        assert!(deleted, "should return true when track was deleted");

        let tracks = get_all_tracks(&conn).unwrap();
        assert!(tracks.is_empty(), "no tracks should remain after delete");
    }

    #[test]
    fn test_delete_track_by_path_nonexistent() {
        let conn = test_db();
        let deleted = delete_track_by_path(&conn, "/nonexistent/path.mp3").unwrap();
        assert!(!deleted, "should return false for nonexistent path");
    }

    #[test]
    fn test_clean_orphans_removes_empty_albums_artists() {
        let conn = test_db();
        let track = sample_track("t1", "Song", "Artist", "Album");
        insert_track(&conn, &track).unwrap();

        // Delete track directly, bypassing clean_orphans
        conn.execute("DELETE FROM tracks WHERE id = ?1", params![&track.id])
            .unwrap();

        // Before cleanup
        let artists_before = get_artists(&conn).unwrap();
        assert!(!artists_before.is_empty(), "artist should still exist");

        clean_orphans(&conn).unwrap();

        let artists = get_artists(&conn).unwrap();
        assert!(artists.is_empty(), "orphaned artist should be cleaned up");
        let albums = get_albums(&conn).unwrap();
        assert!(albums.is_empty(), "orphaned album should be cleaned up");
    }

    // ── update_track_genre ────────────────────────────────────────────

    #[test]
    fn test_update_track_genre() {
        let conn = test_db();
        let track = sample_track("t1", "Song", "Artist", "Album");
        insert_track(&conn, &track).unwrap();

        update_track_genre(&conn, &track.id, "Electronic").unwrap();
        let tracks = get_all_tracks(&conn).unwrap();
        assert_eq!(tracks[0].genre, Some("Electronic".to_string()));
    }

    // ── Library Folders ───────────────────────────────────────────────

    #[test]
    fn test_library_folder_crud() {
        let conn = test_db();

        add_library_folder(&conn, "/Users/test/Music").unwrap();
        let folders = get_library_folders(&conn).unwrap();
        assert_eq!(folders.len(), 1);
        assert_eq!(folders[0].1, "/Users/test/Music");

        let folder_id = &folders[0].0;
        remove_library_folder(&conn, folder_id).unwrap();
        let folders = get_library_folders(&conn).unwrap();
        assert!(folders.is_empty());
    }

    #[test]
    fn test_library_folder_add_idempotent() {
        let conn = test_db();
        add_library_folder(&conn, "/Users/test/Music").unwrap();
        add_library_folder(&conn, "/Users/test/Music").unwrap();
        let folders = get_library_folders(&conn).unwrap();
        assert_eq!(folders.len(), 1, "duplicate path should be ignored");
    }

    // ── Chat & Memory ─────────────────────────────────────────────────

    #[test]
    fn test_chat_session_create_idempotent() {
        let conn = test_db();
        create_chat_session(&conn, "session1").unwrap();
        create_chat_session(&conn, "session1").unwrap(); // should not error
    }

    #[test]
    fn test_save_and_get_chat_history() {
        let conn = test_db();
        create_chat_session(&conn, "s1").unwrap();
        save_chat_message(&conn, "s1", "user", "Hello").unwrap();
        std::thread::sleep(std::time::Duration::from_millis(10));
        save_chat_message(&conn, "s1", "agent", "Hi there!").unwrap();

        let history = get_chat_history(&conn, "s1", 10).unwrap();
        assert_eq!(history.len(), 2);
        assert_eq!(history[0].role, "user");
        assert_eq!(history[0].content, "Hello");
        assert_eq!(history[1].role, "agent");
        assert_eq!(history[1].content, "Hi there!");
    }

    #[test]
    fn test_chat_history_limit() {
        let conn = test_db();
        create_chat_session(&conn, "s1").unwrap();
        for i in 0..10 {
            // Sleep enough for created_at (second-level) to differ
            std::thread::sleep(std::time::Duration::from_millis(5));
            save_chat_message(&conn, "s1", "user", &format!("Message {}", i)).unwrap();
        }

        let history = get_chat_history(&conn, "s1", 3).unwrap();
        assert_eq!(
            history.len(),
            3,
            "should return only 3 most recent messages"
        );
        // Verify all returned messages are valid (content check without ordering assumption
        // since created_at has second-level granularity)
        for msg in &history {
            assert!(
                msg.content.starts_with("Message "),
                "unexpected content: {}",
                msg.content
            );
        }
    }

    #[test]
    fn test_delete_old_chat_messages() {
        let conn = test_db();
        create_chat_session(&conn, "s1").unwrap();
        for i in 0..10 {
            std::thread::sleep(std::time::Duration::from_millis(5));
            save_chat_message(&conn, "s1", "user", &format!("Msg {}", i)).unwrap();
        }

        delete_old_chat_messages(&conn, "s1", 3).unwrap();
        let history = get_chat_history(&conn, "s1", 100).unwrap();
        assert_eq!(history.len(), 3, "should keep only last 3 messages");
    }

    #[test]
    fn test_delete_old_chat_messages_prunes_leading_orphan_agent_turn() {
        let conn = test_db();
        create_chat_session(&conn, "s_pairs").unwrap();
        for i in 0..6 {
            save_chat_message(&conn, "s_pairs", "user", &format!("Q{}", i)).unwrap();
            save_chat_message(&conn, "s_pairs", "agent", &format!("A{}", i)).unwrap();
        }

        // Odd keep_last=5 would otherwise leave [A3, Q4, A4, Q5, A5] starting with "agent"
        delete_old_chat_messages(&conn, "s_pairs", 5).unwrap();
        let history = get_chat_history(&conn, "s_pairs", 100).unwrap();
        assert_eq!(history.len(), 4);
        assert_eq!(history[0].role, "user");
        assert_eq!(history[0].content, "Q4");
        assert_eq!(history[3].role, "agent");
        assert_eq!(history[3].content, "A5");
    }

    #[test]
    fn test_chat_session_hygiene_autotitle_list_and_delete() {
        let conn = test_db();
        // Empty session_id is ignored cleanly
        create_chat_session(&conn, "   ").unwrap();
        save_chat_message(&conn, "", "user", "ignored").unwrap();

        // Empty session with 0 messages is hidden from list_chat_sessions
        create_chat_session(&conn, "empty_sess").unwrap();
        assert!(list_chat_sessions(&conn, 20).unwrap().is_empty());

        // Saving a message lazily creates the session and lists it
        save_chat_message(
            &conn,
            "active_sess",
            "user",
            "[SYSTEM_EVENT] internal trigger",
        )
        .unwrap();
        update_chat_session_title_if_default(
            &conn,
            "active_sess",
            "[SYSTEM_EVENT] internal trigger",
        )
        .unwrap();
        let sessions = list_chat_sessions(&conn, 20).unwrap();
        assert_eq!(sessions.len(), 1);
        assert_eq!(sessions[0].title.as_deref(), Some("New Session"));

        // First real user message sets a clean UTF-8 truncated title
        let first_prompt = "Bạn có những thông tin gì về bài hát đang phát này, ý nghĩa nói về điều gì?";
        update_chat_session_title_if_default(&conn, "active_sess", first_prompt).unwrap();
        let sessions = list_chat_sessions(&conn, 20).unwrap();
        let title = sessions[0].title.as_deref().unwrap();
        assert!(title.starts_with("Bạn có những thông tin gì về bài hát"));
        assert!(title.ends_with('…'));

        // Subsequent prompts do not overwrite an established session title
        update_chat_session_title_if_default(&conn, "active_sess", "Bài khác").unwrap();
        let sessions2 = list_chat_sessions(&conn, 20).unwrap();
        assert_eq!(sessions2[0].title.as_deref(), Some(title));

        // delete_chat_session cleans trajectory, messages, and session row
        append_trajectory_event(&conn, "active_sess", "t1", 0, "user_prompt", "{}").unwrap();
        delete_chat_session(&conn, "active_sess").unwrap();
        assert!(get_chat_history(&conn, "active_sess", 20).unwrap().is_empty());
        assert!(list_chat_sessions(&conn, 20).unwrap().is_empty());
    }

    #[test]
    fn test_agent_memory_add_search() {
        let conn = test_db();
        add_agent_memory(&conn, "preference", "User loves jazz music").unwrap();
        std::thread::sleep(std::time::Duration::from_millis(5));
        add_agent_memory(&conn, "preference", "User prefers dark theme").unwrap();

        let results = search_agent_memory(&conn, "jazz", 5).unwrap();
        assert!(!results.is_empty(), "should find 'jazz' in memory");
        assert!(results[0].contains("jazz"), "result should contain 'jazz'");
    }

    #[test]
    fn test_agent_memory_search_empty_query() {
        let conn = test_db();
        add_agent_memory(&conn, "fact", "Some fact").unwrap();
        let results = search_agent_memory(&conn, "", 5).unwrap();
        assert!(results.is_empty(), "empty query should return no results");
    }

    // ── get_playback_history ──────────────────────────────────────────

    #[test]
    fn test_get_playback_history_empty() {
        let conn = test_db();
        let history = get_playback_history(&conn).unwrap();
        assert!(history.is_empty());
    }

    #[test]
    fn test_get_playback_history_ordered_by_time() {
        let conn = test_db();
        let t1 = sample_track("t1", "Old Song", "Artist", "Album");
        let t2 = Track {
            file_path: "/music/new_song.mp3".to_string(),
            ..sample_track("t2", "New Song", "Artist", "Album")
        };
        insert_track(&conn, &t1).unwrap();
        insert_track(&conn, &t2).unwrap();

        increment_play_count(&conn, &t1.id).unwrap();
        std::thread::sleep(std::time::Duration::from_millis(10));
        increment_play_count(&conn, &t2.id).unwrap();

        let history = get_playback_history(&conn).unwrap();
        assert_eq!(history.len(), 2);
        // Most recent should be first
        assert_eq!(history[0].title, "New Song");
        assert_eq!(history[1].title, "Old Song");
    }

    // ── Artists / Albums ──────────────────────────────────────────────

    #[test]
    fn test_get_artists_ordered() {
        let conn = test_db();
        let t1 = sample_track("t1", "Song A", "Zara", "Album");
        let t2 = Track {
            file_path: "/music/song_b.mp3".to_string(),
            ..sample_track("t2", "Song B", "Alice", "Album 2")
        };
        insert_track(&conn, &t1).unwrap();
        insert_track(&conn, &t2).unwrap();

        let artists = get_artists(&conn).unwrap();
        assert_eq!(artists.len(), 2);
        assert_eq!(artists[0].name, "Alice", "artists should be sorted by name");
        assert_eq!(artists[1].name, "Zara");
    }

    #[test]
    fn test_get_albums_has_artist_info() {
        let conn = test_db();
        let track = sample_track("t1", "Song", "Test Artist", "Test Album");
        insert_track(&conn, &track).unwrap();

        let albums = get_albums(&conn).unwrap();
        assert_eq!(albums.len(), 1);
        assert_eq!(albums[0].title, "Test Album");
        assert_eq!(albums[0].artist_name, "Test Artist");
    }

    #[test]
    fn test_get_album_tracks() {
        let conn = test_db();
        let t1 = sample_track("t1", "Track 1", "Artist", "Album X");
        let t2 = Track {
            file_path: "/music/track_2.mp3".to_string(),
            ..sample_track("t2", "Track 2", "Artist", "Album X")
        };
        let t3 = Track {
            file_path: "/music/track_3.mp3".to_string(),
            ..sample_track("t3", "Track 3", "Artist", "Different Album")
        };
        insert_track(&conn, &t1).unwrap();
        insert_track(&conn, &t2).unwrap();
        insert_track(&conn, &t3).unwrap();

        let albums = get_albums(&conn).unwrap();
        let album_x = albums.iter().find(|a| a.title == "Album X").unwrap();
        let tracks = get_album_tracks(&conn, &album_x.id).unwrap();
        assert_eq!(tracks.len(), 2, "Album X should have exactly 2 tracks");
    }

    #[test]
    fn test_get_artist_tracks() {
        let conn = test_db();
        let t1 = sample_track("t1", "Song 1", "Target Artist", "Album A");
        let t2 = Track {
            file_path: "/music/song_2.mp3".to_string(),
            ..sample_track("t2", "Song 2", "Target Artist", "Album B")
        };
        let t3 = Track {
            file_path: "/music/other.mp3".to_string(),
            ..sample_track("t3", "Other Song", "Other Artist", "Album C")
        };
        insert_track(&conn, &t1).unwrap();
        insert_track(&conn, &t2).unwrap();
        insert_track(&conn, &t3).unwrap();

        let artists = get_artists(&conn).unwrap();
        let target = artists.iter().find(|a| a.name == "Target Artist").unwrap();
        let tracks = get_artist_tracks(&conn, &target.id).unwrap();
        assert_eq!(
            tracks.len(),
            2,
            "Target Artist should have exactly 2 tracks"
        );
    }

    // ── AI space fallbacks (previously returned an empty list) ────────

    #[test]
    fn test_get_workout_space_fallback_when_no_genre_match() {
        let conn = test_db();
        // No Pop/Rock/Hip Hop/Dance/Electronic genre => must hit the fallback.
        let t = Track {
            genre: Some("Gregorian Chant".to_string()),
            ..sample_track("t1", "Kyrie", "Monks", "Chants")
        };
        insert_track(&conn, &t).unwrap();
        let result = get_workout_space(&conn).unwrap();
        assert!(
            !result.is_empty(),
            "workout space fallback must return tracks (it silently returned none \
             because the fallback query omitted source_type/video_id)"
        );
    }

    #[test]
    fn test_get_relax_space_fallback_when_no_genre_match() {
        let conn = test_db();
        let t = Track {
            genre: Some("Speedcore".to_string()),
            ..sample_track("t1", "Fast", "Band", "Album")
        };
        insert_track(&conn, &t).unwrap();
        let result = get_relax_space(&conn).unwrap();
        assert!(
            !result.is_empty(),
            "relax space fallback must return tracks"
        );
    }

    #[test]
    fn test_space_fallbacks_populate_source_type() {
        let conn = test_db();
        let t = Track {
            genre: Some("Gregorian Chant".to_string()),
            ..sample_track("t1", "Kyrie", "Monks", "Chants")
        };
        insert_track(&conn, &t).unwrap();
        for track in get_workout_space(&conn).unwrap() {
            assert_eq!(track.source_type, SourceType::File);
        }
    }

    // ── delete_track_by_path LIKE escaping ────────────────────────────

    #[test]
    fn test_delete_track_by_path_does_not_match_like_wildcards() {
        let conn = test_db();
        let victim = Track {
            file_path: "/music/abc/song.mp3".to_string(),
            ..sample_track("t1", "Keep Me", "Artist", "Album")
        };
        insert_track(&conn, &victim).unwrap();

        // "%" is a LIKE wildcard; unescaped, "/music/%" matched everything.
        let removed = delete_track_by_path(&conn, "/music/%").unwrap();
        assert!(
            !removed,
            "a wildcard-looking path must not delete real tracks"
        );
        assert_eq!(
            get_all_tracks(&conn).unwrap().len(),
            1,
            "track must survive"
        );
    }

    #[test]
    fn test_delete_track_by_path_still_deletes_folder_children() {
        let conn = test_db();
        let t = Track {
            file_path: "/music/albumA/song.mp3".to_string(),
            ..sample_track("t1", "Song", "Artist", "Album")
        };
        insert_track(&conn, &t).unwrap();
        assert!(delete_track_by_path(&conn, "/music/albumA").unwrap());
        assert!(get_all_tracks(&conn).unwrap().is_empty());
    }

    // ── empty artist tag ──────────────────────────────────────────────

    #[test]
    fn test_insert_track_empty_artist_becomes_unknown() {
        let conn = test_db();
        let t = Track {
            artist: "".to_string(),
            ..sample_track("t1", "Song", "", "Album")
        };
        insert_track(&conn, &t).unwrap();
        let artists = get_artists(&conn).unwrap();
        assert_eq!(artists.len(), 1);
        assert_eq!(artists[0].name, "Unknown Artist");
        assert!(!artists[0].name.is_empty());
    }

    // ── FTS rebuild is no longer unconditional ────────────────────────

    #[test]
    fn test_init_db_preserves_fts_rows_on_reinit() {
        let conn = test_db();
        insert_sample_tracks(&conn, 5);
        let before: i64 = conn
            .query_row("SELECT COUNT(*) FROM tracks_fts", [], |r| r.get(0))
            .unwrap();
        assert!(before > 0);

        init_db(&conn).unwrap(); // simulate an app restart
        let after: i64 = conn
            .query_row("SELECT COUNT(*) FROM tracks_fts", [], |r| r.get(0))
            .unwrap();
        assert_eq!(before, after, "restart must not re-index the whole library");
        assert!(!search_tracks(&conn, "Song 1").unwrap().is_empty());
    }

    #[test]
    fn test_init_db_migrates_legacy_fts_schema() {
        let conn = Connection::open_in_memory().unwrap();
        optimize_connection(&conn).unwrap();
        init_db(&conn).unwrap();
        insert_sample_tracks(&conn, 3);

        // Simulate the older 3-column index.
        conn.execute_batch(
            "DROP TRIGGER IF EXISTS tracks_ai_fts;
             DROP TRIGGER IF EXISTS tracks_ad_fts;
             DROP TRIGGER IF EXISTS tracks_au_fts;
             DROP TABLE IF EXISTS tracks_fts;
             CREATE VIRTUAL TABLE tracks_fts USING fts5(title, artist, album);",
        )
        .unwrap();

        init_db(&conn).unwrap();

        let cols: Vec<String> = conn
            .prepare("PRAGMA table_info(tracks_fts)")
            .unwrap()
            .query_map([], |r| r.get::<_, String>(1))
            .unwrap()
            .filter_map(|r| r.ok())
            .collect();
        assert_eq!(cols, vec!["title", "artist", "album", "genre"]);
        assert!(!search_tracks(&conn, "Song 1").unwrap().is_empty());
    }

    // ── Optimistic Memory Consolidation (Task 1 / G3) ─────────────────

    #[test]
    fn test_replace_consolidated_memory_optimistic_success() {
        let conn = test_db();
        for i in 1..=6 {
            add_agent_memory(&conn, "fact", &format!("Fact number {}", i)).unwrap();
        }

        let candidates = get_consolidatable_memory(&conn).unwrap();
        assert_eq!(candidates.len(), 6);

        let res = replace_consolidated_memory_optimistic(
            &conn,
            &candidates,
            "Consolidated core memory facts",
        )
        .unwrap();
        assert!(res, "expected optimistic consolidation to succeed");

        // Verify original candidates deleted
        for (id, _) in &candidates {
            let exists: bool = conn
                .query_row(
                    "SELECT EXISTS(SELECT 1 FROM agent_memory WHERE id = ?1)",
                    params![id],
                    |r| r.get(0),
                )
                .unwrap();
            assert!(!exists, "candidate {} should have been deleted", id);
        }

        // Verify new consolidated summary exists
        let search = search_agent_memory(&conn, "Consolidated", 5).unwrap();
        assert_eq!(search.len(), 1);
        assert_eq!(search[0], "Consolidated core memory facts");
        let memories = get_all_agent_memories(&conn).unwrap();
        assert_eq!(memories.len(), 1);
        assert_eq!(memories[0].r#type, "summary");
    }

    #[test]
    fn test_replace_consolidated_memory_optimistic_concurrent_delete() {
        let conn = test_db();
        for i in 1..=6 {
            add_agent_memory(&conn, "fact", &format!("Fact number {}", i)).unwrap();
        }

        let candidates = get_consolidatable_memory(&conn).unwrap();
        assert_eq!(candidates.len(), 6);

        // Concurrent delete of candidate #2
        delete_agent_memory(&conn, &candidates[1].0).unwrap();

        // Optimistic replace must abort cleanly
        let res = replace_consolidated_memory_optimistic(
            &conn,
            &candidates,
            "Consolidated core memory facts",
        )
        .unwrap();
        assert!(!res, "expected optimistic consolidation to abort on concurrent deletion");

        // Remaining 5 memories must remain intact
        let remaining = get_consolidatable_memory(&conn).unwrap();
        assert_eq!(remaining.len(), 5);

        // Consolidated summary must not have been inserted
        let search = search_agent_memory(&conn, "Consolidated", 5).unwrap();
        assert!(search.is_empty(), "aborted consolidation must not insert new summary");
    }

    #[test]
    fn test_replace_consolidated_memory_optimistic_concurrent_clear() {
        let conn = test_db();
        for i in 1..=6 {
            add_agent_memory(&conn, "fact", &format!("Fact number {}", i)).unwrap();
        }

        let candidates = get_consolidatable_memory(&conn).unwrap();
        assert_eq!(candidates.len(), 6);

        // User clears all memories
        clear_agent_memories(&conn).unwrap();

        let res = replace_consolidated_memory_optimistic(
            &conn,
            &candidates,
            "Consolidated core memory facts",
        )
        .unwrap();
        assert!(!res, "expected optimistic consolidation to abort after clear");

        // DB must remain completely empty (zero ghost resurrection)
        let count: i64 = conn
            .query_row("SELECT COUNT(*) FROM agent_memory", [], |r| r.get(0))
            .unwrap();
        assert_eq!(count, 0, "no ghost memories resurrected");
    }

    #[test]
    fn test_replace_consolidated_memory_optimistic_concurrent_modify() {
        let conn = test_db();
        for i in 1..=6 {
            add_agent_memory(&conn, "fact", &format!("Fact number {}", i)).unwrap();
        }

        let candidates = get_consolidatable_memory(&conn).unwrap();
        assert_eq!(candidates.len(), 6);

        // User concurrently modifies candidate #1 content
        conn.execute(
            "UPDATE agent_memory SET content = 'modified content' WHERE id = ?1",
            params![&candidates[0].0],
        )
        .unwrap();

        let res = replace_consolidated_memory_optimistic(
            &conn,
            &candidates,
            "Consolidated core memory facts",
        )
        .unwrap();
        assert!(!res, "expected optimistic consolidation to abort on content modification");

        // Memories must remain untouched
        let current = get_consolidatable_memory(&conn).unwrap();
        assert_eq!(current.len(), 6);
        let mod_item = current.iter().find(|(id, _)| id == &candidates[0].0).unwrap();
        assert_eq!(mod_item.1, "modified content");
    }

    // ── ReadOnlyPool & WAL Concurrency (Task 2 / G3) ───────────────────

    #[test]
    fn test_read_only_pool_pragmas_and_enforcement() {
        let dir = tempfile::tempdir().unwrap();
        let db_path = dir.path().join("test_pool.db");

        // Initialize DB with schema
        let writer = open_db(&db_path).unwrap();
        init_db(&writer).unwrap();

        let pool = ReadOnlyPool::new(&db_path, 2).unwrap();
        assert_eq!(pool.len(), 2);

        let reader = pool.acquire().unwrap();

        // Verify PRAGMA query_only is ON (1)
        let query_only: i32 = reader
            .query_row("PRAGMA query_only;", [], |r| r.get(0))
            .unwrap();
        assert_eq!(query_only, 1);

        // Verify PRAGMA busy_timeout is 5000
        let busy_timeout: i32 = reader
            .query_row("PRAGMA busy_timeout;", [], |r| r.get(0))
            .unwrap();
        assert_eq!(busy_timeout, 5000);

        // Verify mutations fail on read connection
        let mutate_res = reader.execute("CREATE TABLE test_fail (id INT);", []);
        assert!(mutate_res.is_err(), "mutations must be rejected on read connection");
    }

    #[test]
    fn test_concurrent_read_during_write_transaction() {
        let dir = tempfile::tempdir().unwrap();
        let db_path = dir.path().join("test_concurrent.db");

        let writer = open_db(&db_path).unwrap();
        init_db(&writer).unwrap();

        let sample = sample_track("t1", "Test Track", "Test Artist", "Test Album");
        insert_track(&writer, &sample).unwrap();

        let state = DbState::open(&db_path, 4).unwrap();

        // Lock writer with an active transaction
        let mut writer_guard = state.writer().unwrap();
        let tx = writer_guard.transaction().unwrap();
        tx.execute(
            "INSERT OR REPLACE INTO library_folders (id, path) VALUES ('f1', '/path1');",
            [],
        )
        .unwrap();

        // In parallel, reader acquires connection and performs read without blocking
        let reader = state.reader().unwrap();
        let tracks = get_all_tracks(&reader).unwrap();
        assert_eq!(tracks.len(), 1);
        assert_eq!(tracks[0].id, "t1");

        // Commit write transaction
        tx.commit().unwrap();
    }

    #[test]
    fn test_db_state_fallback_for_empty_pool() {
        let conn = Connection::open_in_memory().unwrap();
        init_db(&conn).unwrap();

        let state = DbState::single(conn);
        assert!(state.readers.is_empty());

        // reader() falls back to conn
        let reader = state.reader().unwrap();
        let tracks = get_all_tracks(&reader).unwrap();
        assert!(tracks.is_empty());
    }

    // ── Devices View Schema Parity (Task 3 / G7) ──────────────────────

    #[test]
    fn test_devices_view_schema_parity() {
        let conn = Connection::open_in_memory().unwrap();
        init_db(&conn).unwrap();

        // Verify view exists in sqlite_master
        let view_type: String = conn
            .query_row(
                "SELECT type FROM sqlite_master WHERE name = 'devices'",
                [],
                |row| row.get(0),
            )
            .expect("devices view should exist in sqlite_master");
        assert_eq!(view_type, "view");

        // Insert device into paired_devices
        add_paired_device(&conn, "dev-test-1", "iPad Air", "hash_abc", "playback").unwrap();

        // Query devices view
        let (id, name, hash, perm): (String, String, String, String) = conn
            .query_row(
                "SELECT id, name, token_hash, permission_level FROM devices WHERE id = 'dev-test-1'",
                [],
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?)),
            )
            .expect("querying devices view should succeed");

        assert_eq!(id, "dev-test-1");
        assert_eq!(name, "iPad Air");
        assert_eq!(hash, "hash_abc");
        assert_eq!(perm, "playback");
    }

    #[test]
    fn test_track_eq_cache_roundtrip() {
        let conn = Connection::open_in_memory().unwrap();
        init_db(&conn).unwrap();

        let cached = get_cached_track_eq(&conn, "track-123").unwrap();
        assert!(cached.is_none());

        let bands = vec![1.0, 2.0, -1.0, 0.0, 0.5, 1.5, 3.0, 2.0, -0.5, 0.0];
        cache_track_eq(&conn, "track-123", &bands).unwrap();

        let retrieved = get_cached_track_eq(&conn, "track-123").unwrap().expect("should find cached eq");
        assert_eq!(retrieved, bands);

        let updated = vec![2.0, 2.5, 0.0, 0.0, 0.0, 1.0, 2.0, 2.0, 0.0, 1.0];
        cache_track_eq(&conn, "track-123", &updated).unwrap();
        let retrieved2 = get_cached_track_eq(&conn, "track-123").unwrap().expect("should find updated eq");
        assert_eq!(retrieved2, updated);
    }

    #[test]
    fn test_track_lyrics_roundtrip() {
        let conn = Connection::open_in_memory().unwrap();
        init_db(&conn).unwrap();

        // 1. Initial lookup returns None
        assert!(get_track_lyrics(&conn, "track-1").unwrap().is_none());
        assert!(get_track_lyrics_by_title_artist(&conn, "Amnesia", "Sia").unwrap().is_none());

        // 2. Save lyrics
        let lrc = "[00:12.00]First line\n[00:15.50]Second line";
        save_track_lyrics(&conn, "track-1", Some("Amnesia"), Some("Sia"), lrc, "lrclib").unwrap();

        // 3. Retrieve by track_id
        let res = get_track_lyrics(&conn, "track-1").unwrap().expect("should find track lyrics");
        assert_eq!(res.track_id, "track-1");
        assert_eq!(res.title.as_deref(), Some("Amnesia"));
        assert_eq!(res.artist.as_deref(), Some("Sia"));
        assert_eq!(res.lrc_content, lrc);
        assert_eq!(res.source, "lrclib");

        // 4. Retrieve by title and artist (case and whitespace insensitive)
        let res_by_meta = get_track_lyrics_by_title_artist(&conn, "  amnesia ", " SIA ").unwrap().expect("should match by title/artist");
        assert_eq!(res_by_meta.track_id, "track-1");
        assert_eq!(res_by_meta.lrc_content, lrc);

        // 5. Update lyrics via UPSERT (e.g. AI sync)
        let ai_lrc = "[00:12.34]First line aligned\n[00:15.67]Second line aligned";
        save_track_lyrics(&conn, "track-1", None, None, ai_lrc, "ai_sync").unwrap();

        let updated = get_track_lyrics(&conn, "track-1").unwrap().expect("should find updated lyrics");
        assert_eq!(updated.lrc_content, ai_lrc);
        assert_eq!(updated.source, "ai_sync");
        // Title and artist preserved via COALESCE
        assert_eq!(updated.title.as_deref(), Some("Amnesia"));
        assert_eq!(updated.artist.as_deref(), Some("Sia"));

        // 6. Delete lyrics
        delete_track_lyrics(&conn, "track-1").unwrap();
        assert!(get_track_lyrics(&conn, "track-1").unwrap().is_none());

        // 7. Stale v1 `lrclib` row is hidden from cross-track title/artist lookup,
        //    while `user` and v2 `lrclib` rows remain visible.
        save_track_lyrics_with_meta(
            &conn,
            "track-stale",
            Some("Anyone Of Us"),
            Some("Gareth Gates"),
            "[00:08.83] Wrong song",
            "lrclib",
            None,
            None,
            None,
            1,
        )
        .unwrap();
        assert!(get_track_lyrics_by_title_artist(&conn, "Anyone Of Us", "Gareth Gates").unwrap().is_none());
        let stale_direct = get_track_lyrics(&conn, "track-stale").unwrap().unwrap();
        assert_eq!(stale_direct.matcher_version, 1);

        save_track_lyrics_with_meta(
            &conn,
            "track-v2",
            Some("Anyone Of Us"),
            Some("Gareth Gates"),
            "[00:10.00] I've been letting you down",
            "lrclib",
            Some("Anyone Of Us (Stupid Mistake)"),
            Some("Gareth Gates"),
            Some(15352285),
            2,
        )
        .unwrap();
        let v2_lookup = get_track_lyrics_by_title_artist(&conn, "Anyone Of Us", "Gareth Gates")
            .unwrap()
            .expect("v2 row visible");
        assert_eq!(v2_lookup.lrclib_id, Some(15352285));
        assert_eq!(v2_lookup.matched_title.as_deref(), Some("Anyone Of Us (Stupid Mistake)"));
        assert_eq!(v2_lookup.matched_artist.as_deref(), Some("Gareth Gates"));
    }

    #[test]
    fn test_a2a_default_session_isolation_in_db() {
        let conn = test_db();

        // 1. Initially no sessions
        assert!(get_latest_chat_session_id(&conn).unwrap().is_none());
        assert!(list_chat_sessions(&conn, 20).unwrap().is_empty());

        // 2. Create and write message to omni-a2a-default-session
        create_chat_session(&conn, A2A_DEFAULT_SESSION_ID).unwrap();
        save_chat_message(
            &conn,
            A2A_DEFAULT_SESSION_ID,
            "user",
            "Stop player",
        ).unwrap();
        save_chat_message(
            &conn,
            A2A_DEFAULT_SESSION_ID,
            "agent",
            "Đã dừng nhạc cho bạn rồi nhé. ⏸️",
        ).unwrap();

        // Must be completely excluded from get_latest_chat_session_id and list_chat_sessions
        assert!(get_latest_chat_session_id(&conn).unwrap().is_none());
        assert!(list_chat_sessions(&conn, 20).unwrap().is_empty());

        // 3. Create a real user session
        create_chat_session(&conn, "user-session-123").unwrap();
        save_chat_message(&conn, "user-session-123", "user", "Hello").unwrap();

        // Even if omni-a2a-default-session gets a newer message
        std::thread::sleep(std::time::Duration::from_millis(50));
        save_chat_message(&conn, A2A_DEFAULT_SESSION_ID, "user", "Play next").unwrap();

        // get_latest_chat_session_id MUST return user-session-123, NOT omni-a2a-default-session
        let latest = get_latest_chat_session_id(&conn).unwrap();
        assert_eq!(latest.as_deref(), Some("user-session-123"));

        // list_chat_sessions MUST list user-session-123 only
        let sessions = list_chat_sessions(&conn, 20).unwrap();
        assert_eq!(sessions.len(), 1);
        assert_eq!(sessions[0].id, "user-session-123");
    }

    #[test]
    fn test_get_all_tracks_excludes_unengaged_stream_placeholders() {
        let conn = test_db();
        let local = sample_track("local-1", "As It Was", "Harry Styles", "Harry's House");
        insert_track(&conn, &local).unwrap();

        let mix_placeholder = Track {
            file_path: "yt:V1Tzgdh53mA".to_string(),
            source_type: SourceType::Stream,
            video_id: Some("V1Tzgdh53mA".to_string()),
            ..sample_track("stream-1", "(S)TRONG Mix Candidate", "Trong Hieu", "Mix")
        };
        insert_track(&conn, &mix_placeholder).unwrap();

        // Unengaged stream placeholder must not pollute get_all_tracks
        let tracks = get_all_tracks(&conn).unwrap();
        assert_eq!(tracks.len(), 1);
        assert_eq!(tracks[0].id, "local-1");

        // Once played, it legitimately appears in get_all_tracks
        increment_play_count(&conn, &mix_placeholder.id).unwrap();
        let tracks_after_play = get_all_tracks(&conn).unwrap();
        assert_eq!(tracks_after_play.len(), 2);
    }

    #[test]
    fn test_clean_orphans_preserves_featured_artists_and_multi_artist_like_search() {
        let conn = test_db();
        let collab = sample_track(
            "collab-1",
            "Let Me Love You",
            "DJ Snake ft. Justin Bieber",
            "Encore",
        );
        insert_track(&conn, &collab).unwrap();

        // Featured artist has no primary album row, only a track_artists link.
        clean_orphans(&conn).unwrap();

        let artists = get_artists(&conn).unwrap();
        assert!(
            artists.iter().any(|a| a.name == "Justin Bieber"),
            "clean_orphans must preserve featured artists referenced by track_artists"
        );

        // Mid-word substring forces search_tracks past FTS5 prefix queries into the LIKE fallback.
        let found = search_tracks(&conn, "stin Bie").unwrap();
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].id, "collab-1");
    }

    #[test]
    fn test_search_agent_memory_handles_fts5_boolean_keywords() {
        let conn = test_db();
        add_agent_memory(&conn, "preference", "User loves classic rock and roll").unwrap();
        add_agent_memory(&conn, "rule", "Do not play loud tracks near midnight").unwrap();

        let hits = search_agent_memory(&conn, "play rock and roll", 10)
            .expect("FTS5 boolean keyword 'and' must not crash search_agent_memory");
        assert!(hits.iter().any(|m| m.contains("rock and roll")));

        let kw_only = search_agent_memory(&conn, "and or not near", 10)
            .expect("query consisting solely of FTS5 operators must not error");
        assert!(!kw_only.is_empty());
    }

    #[test]
    fn test_persist_youtube_results_if_enabled_respects_flag() {
        let conn = test_db();
        let yt_track = Track {
            file_path: "yt:dQw4w9WgXcQ".to_string(),
            source_type: SourceType::Stream,
            video_id: Some("dQw4w9WgXcQ".to_string()),
            ..sample_track("yt-1", "Never Gonna Give You Up", "Rick Astley", "Whenever")
        };

        // Non-write / guest callers pass persist_youtube = false -> zero rows inserted (H4)
        persist_youtube_results_if_enabled(&conn, std::slice::from_ref(&yt_track), false);
        let count_disabled: i64 = conn
            .query_row("SELECT COUNT(*) FROM tracks", [], |row| row.get(0))
            .unwrap();
        assert_eq!(count_disabled, 0);

        // Host / playback callers pass persist_youtube = true -> persisted cleanly
        persist_youtube_results_if_enabled(&conn, &[yt_track], true);
        let count_enabled: i64 = conn
            .query_row("SELECT COUNT(*) FROM tracks", [], |row| row.get(0))
            .unwrap();
        assert_eq!(count_enabled, 1);
    }

    #[test]
    fn test_cleanup_and_visibility_filter_block_corrupt_and_unengaged_streams() {
        let conn = test_db();
        let local = sample_track("local-ok", "Real Local", "Artist", "Album");
        insert_track(&conn, &local).unwrap();

        let corrupt_mix = Track {
            file_path: "yt:RDYcpMVsvK8pk".to_string(),
            source_type: SourceType::Stream,
            video_id: Some("RDYcpMVsvK8pk".to_string()),
            duration: 0,
            ..sample_track("bad-mix", "Mix - Bad", "Unknown Artist", "Mix")
        };
        let corrupt_channel = Track {
            file_path: "yt:UCnViSbCfRPqGP1xhZqWA2OA".to_string(),
            source_type: SourceType::Stream,
            video_id: Some("UCnViSbCfRPqGP1xhZqWA2OA".to_string()),
            duration: 0,
            ..sample_track("bad-chan", "MADISON B", "MADISON B", "Channel")
        };
        let unengaged_search = Track {
            file_path: "yt:OSb-X_YkLg4".to_string(),
            source_type: SourceType::Stream,
            video_id: Some("OSb-X_YkLg4".to_string()),
            duration: 128,
            ..sample_track("stale-trailer", "The Madison | Official Trailer", "Paramount Plus", "Trailer")
        };
        let engaged_stream = Track {
            file_path: "yt:YcpMVsvK8pk".to_string(),
            source_type: SourceType::Stream,
            video_id: Some("YcpMVsvK8pk".to_string()),
            duration: 269,
            ..sample_track("good-stream", "bittersweet", "Madison Beer", "Locket")
        };
        insert_track(&conn, &corrupt_mix).unwrap();
        insert_track(&conn, &corrupt_channel).unwrap();
        insert_track(&conn, &unengaged_search).unwrap();
        insert_track(&conn, &engaged_stream).unwrap();
        increment_play_count(&conn, "good-stream").unwrap();

        // Visibility filters hide corrupt & unengaged rows even before cleanup runs.
        let dm = get_daily_mix(&conn).unwrap();
        assert!(dm.iter().any(|t| t.id == "local-ok"));
        assert!(dm.iter().any(|t| t.id == "good-stream"));
        assert!(!dm.iter().any(|t| t.id == "bad-mix" || t.id == "bad-chan" || t.id == "stale-trailer"));

        let fs = get_focus_space(&conn).unwrap();
        assert!(!fs.iter().any(|t| t.id == "bad-mix" || t.id == "bad-chan" || t.id == "stale-trailer"));

        let s = search_tracks(&conn, "Madison").unwrap();
        assert!(s.iter().any(|t| t.id == "good-stream"));
        assert!(!s.iter().any(|t| t.id == "bad-mix" || t.id == "bad-chan" || t.id == "stale-trailer"));

        // Self-healing cleanup deletes corrupt + stale rows and keeps local + engaged tracks.
        let removed = cleanup_corrupt_and_unengaged_streams(&conn).unwrap();
        assert_eq!(removed, 3);
        let remaining: i64 = conn
            .query_row("SELECT COUNT(*) FROM tracks", [], |row| row.get(0))
            .unwrap();
        assert_eq!(remaining, 2);
    }
}
