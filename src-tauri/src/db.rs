#![allow(dead_code)]
#![allow(clippy::empty_line_after_doc_comments)]
use rusqlite::{params, Connection, OptionalExtension, Result, Row};
use serde::{Deserialize, Serialize};
use std::path::Path;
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

/// Application-managed database handle wrapped in a mutex so it can be shared
/// across Tauri command threads.
pub struct DbState {
    pub conn: Mutex<Connection>,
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

    // Vectorless RAG & Context Memory Migrations
    let _ = conn.execute_batch(
        "
        CREATE TABLE IF NOT EXISTS chat_sessions (
            id TEXT PRIMARY KEY,
            title TEXT,
            updated_at INTEGER NOT NULL DEFAULT (strftime('%s', 'now'))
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
        CREATE TRIGGER IF NOT EXISTS agent_memory_ad_fts AFTER DELETE ON agent_memory
        BEGIN
            DELETE FROM agent_memory_fts WHERE rowid = OLD.rowid;
        END;

        CREATE TRIGGER IF NOT EXISTS agent_memory_au_fts AFTER UPDATE OF content ON agent_memory
        BEGIN
            DELETE FROM agent_memory_fts WHERE rowid = OLD.rowid;
            INSERT INTO agent_memory_fts(rowid, content) VALUES (NEW.rowid, NEW.content);
        END;
        ",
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
        "INSERT OR IGNORE INTO albums (id, title, artist_id, cover_url)
         VALUES (?1, ?2, ?3, ?4)",
        params![&album_id, &track.album, primary_artist_id, &track.cover_url],
    )?;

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

    if let Some(existing_id) = existing_track_id {
        actual_track_id = existing_id;
        // Update existing track metadata.
        // If the new track is a 'file', it takes precedence over a 'stream' source type.
        tx.execute(
            "UPDATE tracks SET
                title = ?1,
                album_id = ?2,
                duration = CASE WHEN duration = 0 THEN ?3 ELSE duration END,
                cover_url = CASE WHEN ?4 != '' THEN ?4 ELSE cover_url END,
                genre = CASE WHEN ?5 != '' THEN ?5 ELSE genre END,
                source_type = CASE WHEN ?6 = 'file' THEN 'file' ELSE source_type END,
                video_id = COALESCE(?7, video_id),
                file_path = CASE WHEN ?6 = 'file' THEN ?9 ELSE file_path END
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
                &track.file_path
            ],
        )?;
    } else {
        // Insert new track
        tx.execute(
            "INSERT INTO tracks (id, title, album_id, duration, file_path, cover_url, genre, source_type, video_id, fingerprint_status)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, 'pending')",
            params![
                &actual_track_id,
                &track.title,
                &album_id,
                track.duration,
                &track.file_path,
                &track.cover_url,
                &track.genre,
                &track.source_type,
                &track.video_id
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

/// Return every track as the flat `Track` struct the frontend expects.
pub fn get_all_tracks(conn: &Connection) -> Result<Vec<Track>> {
    let mut stmt = conn.prepare(
        "SELECT t.id, t.title, t.duration, al.cover_url as cover_url, t.file_path,
                (SELECT GROUP_CONCAT(a2.name, ', ') FROM track_artists ta2 JOIN artists a2 ON ta2.artist_id = a2.id WHERE ta2.track_id = t.id) AS artist, al.title AS album, t.is_favorite, t.play_count, t.genre,
                t.source_type, t.video_id
         FROM tracks t
         JOIN albums al ON al.id = t.album_id
         JOIN artists a ON a.id = al.artist_id
         ORDER BY a.name, al.title, t.title",
    )?;
    let result: Result<Vec<_>, _> = stmt.query_map([], track_row_mapper)?.collect();
    result
}

/// Return tracks matching a genre (case-insensitive), falling back to title/artist matches if genre tags are missing.
pub fn get_tracks_by_genre(conn: &Connection, genre: &str) -> rusqlite::Result<Vec<Track>> {
    let pattern = format!("%{}%", genre);
    let mut stmt = conn.prepare(
        "SELECT t.id, t.title, t.duration, al.cover_url as cover_url, t.file_path,
                (SELECT GROUP_CONCAT(a2.name, ', ') FROM track_artists ta2 JOIN artists a2 ON ta2.artist_id = a2.id WHERE ta2.track_id = t.id) AS artist, al.title AS album, t.is_favorite, t.play_count, t.genre,
                t.source_type, t.video_id
         FROM tracks t
         JOIN albums al ON al.id = t.album_id
         JOIN artists a ON a.id = al.artist_id
         WHERE t.genre LIKE ?1 COLLATE NOCASE
            OR t.title LIKE ?1 COLLATE NOCASE
            OR a.name LIKE ?1 COLLATE NOCASE
            OR al.title LIKE ?1 COLLATE NOCASE
         ORDER BY 
            CASE WHEN t.genre LIKE ?1 COLLATE NOCASE THEN 1 ELSE 2 END,
            t.play_count DESC, 
            t.title COLLATE NOCASE
         LIMIT 200",
    )?;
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
    let mut stmt = conn.prepare(
        "SELECT t.id, t.title, t.duration, al.cover_url as cover_url, t.file_path,
                (SELECT GROUP_CONCAT(a2.name, ', ') FROM track_artists ta2 JOIN artists a2 ON ta2.artist_id = a2.id WHERE ta2.track_id = t.id) AS artist, al.title AS album, t.is_favorite, t.play_count, t.genre,
                t.source_type, t.video_id
         FROM tracks_fts fts
         JOIN tracks t ON t.rowid = fts.rowid
         JOIN albums al ON al.id = t.album_id
         JOIN artists a ON a.id = al.artist_id
         WHERE tracks_fts MATCH ?1
         ORDER BY rank",
    )?;
    let result: Result<Vec<_>, _> = stmt
        .query_map(params![escaped], track_row_mapper)?
        .collect();
    let tracks = result?;

    if !tracks.is_empty() {
        return Ok(tracks);
    }

    // Try prefix match
    let mut stmt2 = conn.prepare(
        "SELECT t.id, t.title, t.duration, al.cover_url as cover_url, t.file_path,
                (SELECT GROUP_CONCAT(a2.name, ', ') FROM track_artists ta2 JOIN artists a2 ON ta2.artist_id = a2.id WHERE ta2.track_id = t.id) AS artist, al.title AS album, t.is_favorite, t.play_count, t.genre,
                t.source_type, t.video_id
         FROM tracks_fts fts
         JOIN tracks t ON t.rowid = fts.rowid
         JOIN albums al ON al.id = t.album_id
         JOIN artists a ON a.id = al.artist_id
         WHERE tracks_fts MATCH ?1
         ORDER BY rank",
    )?;
    let result2: Result<Vec<_>, _> = stmt2
        .query_map(params![prefix_query], track_row_mapper)?
        .collect();
    let tracks2 = result2?;

    if !tracks2.is_empty() {
        return Ok(tracks2);
    }

    // Ultimate fallback: LIKE search on title, artist, album, genre
    let like_pattern = format!("%{}%", trimmed);
    let mut stmt3 = conn.prepare(
        "SELECT t.id, t.title, t.duration, al.cover_url as cover_url, t.file_path,
                (SELECT GROUP_CONCAT(a2.name, ', ') FROM track_artists ta2 JOIN artists a2 ON ta2.artist_id = a2.id WHERE ta2.track_id = t.id) AS artist, al.title AS album, t.is_favorite, t.play_count, t.genre,
                t.source_type, t.video_id
         FROM tracks t
         JOIN albums al ON al.id = t.album_id
         JOIN artists a ON a.id = al.artist_id
         WHERE t.title LIKE ?1
            OR a.name LIKE ?1
            OR al.title LIKE ?1
            OR t.genre LIKE ?1
         ORDER BY t.title COLLATE NOCASE
         LIMIT 200",
    )?;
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
pub fn add_track_to_playlist(conn: &Connection, playlist_id: &str, track_id: &str) -> Result<()> {
    let next_pos: u32 = conn.query_row(
        "SELECT COALESCE(MAX(position), 0) + 1 FROM playlist_tracks WHERE playlist_id = ?1",
        params![playlist_id],
        |row| row.get(0),
    )?;
    conn.execute(
        "INSERT OR IGNORE INTO playlist_tracks (playlist_id, track_id, position)
         VALUES (?1, ?2, ?3)",
        params![playlist_id, track_id, next_pos],
    )?;
    Ok(())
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
        "DELETE FROM artists WHERE id NOT IN (SELECT artist_id FROM albums)",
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
        "UPDATE tracks SET is_favorite = NOT is_favorite WHERE id = ?1",
        params![track_id],
    )?;
    Ok(())
}

/// Increment the play count of a track.
pub fn increment_play_count(conn: &Connection, track_id: &str) -> Result<()> {
    conn.execute(
        "UPDATE tracks SET play_count = play_count + 1 WHERE id = ?1",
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

/// Return tracks for Daily Mix (random mix of favorites, top played, and others).
pub fn get_daily_mix(conn: &Connection) -> Result<Vec<Track>> {
    let mut stmt = conn.prepare(
        "SELECT t.id, t.title, t.duration, al.cover_url as cover_url, t.file_path,
                (SELECT GROUP_CONCAT(a2.name, ', ') FROM track_artists ta2 JOIN artists a2 ON ta2.artist_id = a2.id WHERE ta2.track_id = t.id) AS artist, al.title AS album, t.is_favorite, t.play_count, t.genre,
                t.source_type, t.video_id
         FROM tracks t
         JOIN albums al ON al.id = t.album_id
         JOIN artists a ON a.id = al.artist_id
         ORDER BY 
            (t.is_favorite * 10) + t.play_count + (RANDOM() % 20) DESC
         LIMIT 20",
    )?;
    let result: Result<Vec<_>, _> = stmt.query_map([], track_row_mapper)?.collect();
    result
}

/// Return tracks for Focus Space (Lofi, Classical, Acoustic, Piano + random long tracks).
pub fn get_focus_space(conn: &Connection) -> Result<Vec<Track>> {
    let mut stmt = conn.prepare(
        "SELECT t.id, t.title, t.duration, al.cover_url as cover_url, t.file_path,
                (SELECT GROUP_CONCAT(a2.name, ', ') FROM track_artists ta2 JOIN artists a2 ON ta2.artist_id = a2.id WHERE ta2.track_id = t.id) AS artist, al.title AS album, t.is_favorite, t.play_count, t.genre,
                t.source_type, t.video_id
         FROM tracks t
         JOIN albums al ON al.id = t.album_id
         JOIN artists a ON a.id = al.artist_id
         WHERE t.genre LIKE '%Lofi%' 
            OR t.genre LIKE '%Classical%' 
            OR t.genre LIKE '%Acoustic%' 
            OR t.genre LIKE '%Piano%'
            OR t.genre LIKE '%Ambient%'
         ORDER BY RANDOM()
         LIMIT 20",
    )?;
    let mut result: Vec<Track> = stmt
        .query_map([], track_row_mapper)?
        .filter_map(Result::ok)
        .collect();

    if result.is_empty() {
        let mut stmt = conn.prepare(
            "SELECT t.id, t.title, t.duration, al.cover_url as cover_url, t.file_path,
                    (SELECT GROUP_CONCAT(a2.name, ', ') FROM track_artists ta2 JOIN artists a2 ON ta2.artist_id = a2.id WHERE ta2.track_id = t.id) AS artist, al.title AS album, t.is_favorite, t.play_count, t.genre,
                    t.source_type, t.video_id
             FROM tracks t
             JOIN albums al ON al.id = t.album_id
             JOIN artists a ON a.id = al.artist_id
             ORDER BY RANDOM()
             LIMIT 20",
        )?;
        result = stmt
            .query_map([], track_row_mapper)?
            .filter_map(Result::ok)
            .collect();
    }
    Ok(result)
}

/// Return tracks for Workout Space
pub fn get_workout_space(conn: &Connection) -> Result<Vec<Track>> {
    let mut stmt = conn.prepare(
        "SELECT t.id, t.title, t.duration, al.cover_url as cover_url, t.file_path,
                (SELECT GROUP_CONCAT(a2.name, ', ') FROM track_artists ta2 JOIN artists a2 ON ta2.artist_id = a2.id WHERE ta2.track_id = t.id) AS artist, al.title AS album, t.is_favorite, t.play_count, t.genre,
                t.source_type, t.video_id
         FROM tracks t
         JOIN albums al ON al.id = t.album_id
         JOIN artists a ON a.id = al.artist_id
         WHERE t.genre LIKE '%Pop%' 
            OR t.genre LIKE '%Rock%' 
            OR t.genre LIKE '%Hip Hop%' 
            OR t.genre LIKE '%Dance%'
            OR t.genre LIKE '%Electronic%'
         ORDER BY RANDOM()
         LIMIT 20",
    )?;
    let mut result: Vec<Track> = stmt
        .query_map([], track_row_mapper)?
        .filter_map(Result::ok)
        .collect();

    if result.is_empty() {
        let mut stmt = conn.prepare(
            "SELECT t.id, t.title, t.duration, al.cover_url as cover_url, t.file_path,
                    (SELECT GROUP_CONCAT(a2.name, ', ') FROM track_artists ta2 JOIN artists a2 ON ta2.artist_id = a2.id WHERE ta2.track_id = t.id) AS artist, al.title AS album, t.is_favorite, t.play_count, t.genre,
                    t.source_type, t.video_id
             FROM tracks t
             JOIN albums al ON al.id = t.album_id
             JOIN artists a ON a.id = al.artist_id
             ORDER BY RANDOM()
             LIMIT 20",
        )?;
        result = stmt
            .query_map([], track_row_mapper)?
            .filter_map(Result::ok)
            .collect();
    }
    Ok(result)
}

/// Return tracks for Relax Space
pub fn get_relax_space(conn: &Connection) -> Result<Vec<Track>> {
    let mut stmt = conn.prepare(
        "SELECT t.id, t.title, t.duration, al.cover_url as cover_url, t.file_path,
                (SELECT GROUP_CONCAT(a2.name, ', ') FROM track_artists ta2 JOIN artists a2 ON ta2.artist_id = a2.id WHERE ta2.track_id = t.id) AS artist, al.title AS album, t.is_favorite, t.play_count, t.genre,
                t.source_type, t.video_id
         FROM tracks t
         JOIN albums al ON al.id = t.album_id
         JOIN artists a ON a.id = al.artist_id
         WHERE t.genre LIKE '%Jazz%' 
            OR t.genre LIKE '%Blues%' 
            OR t.genre LIKE '%Soul%' 
            OR t.genre LIKE '%R&B%'
            OR t.genre LIKE '%Chill%'
         ORDER BY RANDOM()
         LIMIT 20",
    )?;
    let mut result: Vec<Track> = stmt
        .query_map([], track_row_mapper)?
        .filter_map(Result::ok)
        .collect();

    if result.is_empty() {
        let mut stmt = conn.prepare(
            "SELECT t.id, t.title, t.duration, al.cover_url as cover_url, t.file_path,
                    (SELECT GROUP_CONCAT(a2.name, ', ') FROM track_artists ta2 JOIN artists a2 ON ta2.artist_id = a2.id WHERE ta2.track_id = t.id) AS artist, al.title AS album, t.is_favorite, t.play_count, t.genre,
                    t.source_type, t.video_id
             FROM tracks t
             JOIN albums al ON al.id = t.album_id
             JOIN artists a ON a.id = al.artist_id
             ORDER BY RANDOM()
             LIMIT 20",
        )?;
        result = stmt
            .query_map([], track_row_mapper)?
            .filter_map(Result::ok)
            .collect();
    }
    Ok(result)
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
    let mut stmt = conn.prepare(
        "SELECT t.id, t.title, t.duration, al.cover_url as cover_url, t.file_path,
                (SELECT GROUP_CONCAT(a2.name, ', ') FROM track_artists ta2 JOIN artists a2 ON ta2.artist_id = a2.id WHERE ta2.track_id = t.id) AS artist, al.title AS album, t.is_favorite, t.play_count, t.genre,
                t.source_type, t.video_id
         FROM tracks t
         JOIN albums al ON al.id = t.album_id
         JOIN artists a ON a.id = al.artist_id
         WHERE t.id != ?1 AND t.genre = (SELECT genre FROM tracks WHERE id = ?1) AND t.genre IS NOT NULL
         ORDER BY RANDOM()
         LIMIT 1",
    )?;
    let mut rows = stmt.query_map(params![track_id], track_row_mapper)?;
    if let Some(Ok(track)) = rows.next() {
        return Ok(Some(track));
    }

    // Fallback: random track
    let mut fallback_stmt = conn.prepare(
        "SELECT t.id, t.title, t.duration, al.cover_url as cover_url, t.file_path,
                (SELECT GROUP_CONCAT(a2.name, ', ') FROM track_artists ta2 JOIN artists a2 ON ta2.artist_id = a2.id WHERE ta2.track_id = t.id) AS artist, al.title AS album, t.is_favorite, t.play_count, t.genre,
                t.source_type, t.video_id
         FROM tracks t
         JOIN albums al ON al.id = t.album_id
         JOIN artists a ON a.id = al.artist_id
         WHERE t.id != ?1
         ORDER BY RANDOM()
         LIMIT 1",
    )?;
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
    conn.execute(
        "INSERT OR IGNORE INTO chat_sessions (id, title) VALUES (?1, 'New Session')",
        params![session_id],
    )?;
    conn.execute(
        "UPDATE chat_sessions SET updated_at = strftime('%s', 'now') WHERE id = ?1",
        params![session_id],
    )?;
    Ok(())
}

pub fn get_latest_chat_session_id(conn: &Connection) -> Result<Option<String>> {
    let mut stmt = conn.prepare(
        "SELECT id FROM chat_sessions ORDER BY updated_at DESC, rowid DESC LIMIT 1",
    )?;
    let mut rows = stmt.query_map([], |row| row.get::<_, String>(0))?;
    rows.next().transpose()
}

pub fn save_chat_message(
    conn: &Connection,
    session_id: &str,
    role: &str,
    content: &str,
) -> Result<()> {
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let id = stable_id(&format!("msg|{}|{}|{}", session_id, role, nanos));
    conn.execute(
        "INSERT INTO chat_messages (id, session_id, role, content) VALUES (?1, ?2, ?3, ?4)",
        params![&id, session_id, role, content],
    )?;
    conn.execute(
        "UPDATE chat_sessions SET updated_at = strftime('%s', 'now') WHERE id = ?1",
        params![session_id],
    )?;
    Ok(())
}

pub fn get_chat_history(
    conn: &Connection,
    session_id: &str,
    limit: u32,
) -> Result<Vec<ChatMessageRec>> {
    let mut stmt = conn.prepare(
        "SELECT id, session_id, role, content, created_at
         FROM (
             SELECT id, session_id, role, content, created_at
             FROM chat_messages
             WHERE session_id = ?1
             ORDER BY created_at DESC
             LIMIT ?2
         )
         ORDER BY created_at ASC",
    )?;
    let history: Result<Vec<_>, _> = stmt
        .query_map(params![session_id, limit], |row| {
            Ok(ChatMessageRec {
                id: row.get(0)?,
                session_id: row.get(1)?,
                role: row.get(2)?,
                content: row.get(3)?,
                created_at: row.get(4)?,
            })
        })?
        .collect();
    history
}

pub fn delete_old_chat_messages(conn: &Connection, session_id: &str, keep_last: u32) -> Result<()> {
    conn.execute(
        "DELETE FROM chat_messages WHERE session_id = ?1 AND id NOT IN (
            SELECT id FROM chat_messages WHERE session_id = ?1 ORDER BY created_at DESC LIMIT ?2
        )",
        params![session_id, keep_last],
    )?;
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

    // e.g. "foo bar" -> "foo OR bar"
    let fts_query = tokens.join(" OR ");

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
        let placeholders = std::iter::repeat("?")
            .take(chunk.len())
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
// Internal helpers
// ---------------------------------------------------------------------------

pub fn get_genres(conn: &Connection) -> Result<Vec<String>> {
    let mut stmt = conn.prepare("SELECT DISTINCT genre FROM tracks WHERE genre IS NOT NULL AND genre != '' ORDER BY genre ASC")?;
    let genres: Result<Vec<String>, _> = stmt.query_map([], |row| row.get(0))?.collect();
    genres
}

/// Map a joined `tracks` result set row to the flat `Track` struct.
fn track_row_mapper(row: &Row) -> Result<Track> {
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
}

#[tauri::command]
pub async fn global_search(
    state: tauri::State<'_, DbState>,
    query: String,
    source: String,
) -> Result<GlobalSearchResult, String> {
    let mut library_tracks = Vec::new();
    let mut youtube_tracks = Vec::new();

    if source == "library" || source == "both" {
        if let Ok(conn) = state.conn.lock() {
            library_tracks = search_tracks(&conn, &query).unwrap_or_default();
        }
    }

    if source == "youtube" || source == "both" {
        let results = crate::downloader::search_youtube(query, Some(8))
            .map_err(|e| format!("YouTube search unavailable: {}", e))?;
        youtube_tracks = results
            .iter()
            .map(|r| {
                crate::streamer::stream_track_to_db_track(
                    &crate::streamer::search_result_to_stream(r),
                )
            })
            .collect();
    }

    Ok(GlobalSearchResult {
        library_tracks,
        youtube_tracks,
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
}
