//! Room Feature (Wave R) — Multi-room synchronized audio playback backend.
//!
//! Provides in-memory room management, SQLite persistence, role-based access control,
//! bcrypt password hashing, IP rate limiting, empty room auto-cleanup, and SSE broadcasting.

use std::collections::HashMap;
use std::net::IpAddr;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use rusqlite::Connection;
use serde::{Deserialize, Serialize};
use serde_json::json;
use tauri::Manager;

use crate::db::DbState;
use crate::pairing::IpRateLimiter;

fn lock_err_str<T>(_: T) -> String {
    "Failed to acquire lock".to_string()
}

pub const MAX_ACTIVE_ROOMS: usize = 32;
pub const MAX_CONCURRENT_BCRYPT: usize = 4;
pub const ROOM_PW_FAIL_MAX_ATTEMPTS: usize = 10;
pub const EMPTY_ROOM_TIMEOUT: Duration = Duration::from_secs(7200); // 2 hours
pub const MEMBER_STALE_TIMEOUT_SECS: i64 = 90;
pub const MAX_PENDING_REQUESTS_PER_USER: usize = 5;
pub const RATE_LIMIT_MAX_ATTEMPTS: usize = 5;
pub const LOOPBACK_RATE_LIMIT_MAX_ATTEMPTS: usize = 500;
pub const RATE_LIMIT_WINDOW: Duration = Duration::from_secs(60);

fn bcrypt_semaphore() -> &'static tokio::sync::Semaphore {
    static SEM: std::sync::OnceLock<tokio::sync::Semaphore> = std::sync::OnceLock::new();
    SEM.get_or_init(|| tokio::sync::Semaphore::new(MAX_CONCURRENT_BCRYPT))
}

/// Fast SHA-256 hash (`"sha256:<hex>"`) for high-entropy random UUID `creator_token`s.
pub fn hash_creator_token(token: &str) -> String {
    use sha2::{Digest, Sha256};
    let mut hasher = Sha256::new();
    hasher.update(token.as_bytes());
    let hex: String = hasher.finalize().iter().map(|b| format!("{:02x}", b)).collect();
    format!("sha256:{}", hex)
}

/// Verify a `creator_token` against either a `"sha256:<hex>"` digest or legacy bcrypt hash.
pub fn verify_creator_token(token: &str, stored_hash: &str) -> bool {
    if stored_hash.starts_with("sha256:") {
        let computed = hash_creator_token(token);
        member_secret_matches(stored_hash, &computed)
    } else {
        bcrypt::verify(token, stored_hash).unwrap_or(false)
    }
}

/// Count active rooms against `MAX_ACTIVE_ROOMS`, excluding archived/idle empty rooms
/// (`members.is_empty() && !playback.is_playing`).
pub fn count_active_rooms(rooms_map: &HashMap<String, RoomData>) -> usize {
    rooms_map
        .values()
        .filter(|r| !r.members.is_empty() || r.playback.is_playing)
        .count()
}

/// Pause playback when a room becomes empty so ghost audio never burns CPU/SQLite.
/// Returns `true` if `playback.is_playing` transitioned from `true` to `false`.
pub fn pause_empty_room(room: &mut RoomData) -> bool {
    if !room.members.is_empty() || !room.playback.is_playing {
        return false;
    }
    let cur = room.playback.current_position();
    room.playback.position_seconds = cur;
    room.playback.is_playing = false;
    room.playback.started_at = None;
    room.playback.loading_deadline = None;
    true
}

// ── Data Models ─────────────────────────────────────────────────────────────

fn default_repeat_mode() -> String {
    "off".to_string()
}

fn default_request_policy() -> String {
    "approval".to_string()
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RoomMeta {
    pub id: String,
    pub name: String,
    pub description: String,
    pub visibility: String, // "public" | "private"
    #[serde(skip_serializing)]
    pub password_hash: Option<String>,
    pub has_password: bool,
    pub owner_device_id: String,
    pub owner_name: String,
    pub cover_url: String,
    pub max_members: i32,
    pub playback_mode: String, // "sync" | "jukebox"
    pub created_at: i64,
    #[serde(default)]
    pub is_pinned: bool,
    #[serde(default = "default_repeat_mode")]
    pub repeat_mode: String, // "off" | "all" | "one"
    #[serde(default)]
    pub sync_volume: bool,
    #[serde(default)]
    pub auto_play_queue: bool,
    #[serde(default = "default_request_policy")]
    pub request_policy: String, // "approval" | "auto" | "off"
    #[serde(default)]
    pub creator_device_id: String,
    #[serde(skip_serializing)]
    pub creator_secret_hash: Option<String>,
    #[serde(default)]
    pub linked_playlist_id: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RoomMember {
    pub device_id: String,
    pub device_name: String,
    pub role: String, // "owner" | "dj" | "listener"
    pub joined_at: i64,
    pub last_seen_at: i64,
    #[serde(skip_serializing)]
    pub member_secret: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct QueueEntry {
    pub id: String,
    pub track_id: String,
    pub position: i32,
    pub added_by: String,
    pub added_at: i64,
    #[serde(default)]
    pub requester_name: String,
    #[serde(default)]
    pub note: String,
    #[serde(default)]
    pub title: String,
    #[serde(default)]
    pub artist: String,
    #[serde(default)]
    pub duration: i64,
    #[serde(default)]
    pub cover_url: String,
    #[serde(default)]
    pub file_path: Option<String>,
    #[serde(default)]
    pub source_type: Option<String>,
    #[serde(default)]
    pub video_id: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RoomRequestEntry {
    pub id: String,
    pub room_id: String,
    pub track_id: String,
    pub requested_by: String,
    pub requester_name: String,
    pub note: String,
    pub upvotes: Vec<String>,
    pub created_at: i64,
    #[serde(default)]
    pub title: String,
    #[serde(default)]
    pub artist: String,
    #[serde(default)]
    pub duration: i64,
    #[serde(default)]
    pub cover_url: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RoomPlayback {
    pub track: Option<serde_json::Value>,
    pub position_seconds: f64,
    pub is_playing: bool,
    pub volume: f64,
    #[serde(skip)]
    pub started_at: Option<Instant>,
    #[serde(skip)]
    pub loading_deadline: Option<Instant>,
    /// True when `track` was pre-populated from `queue[0]` while idle so the
    /// first `room_play` / `advance_to_next_track` pops `queue[0]` instead of
    /// playing Track 1 a second time back-to-back.
    #[serde(skip)]
    pub preloaded_from_queue: bool,
    pub queue: Vec<QueueEntry>,
    #[serde(default)]
    pub history: Vec<QueueEntry>,
}

impl Default for RoomPlayback {
    fn default() -> Self {
        Self {
            track: None,
            position_seconds: 0.0,
            is_playing: false,
            volume: 80.0,
            started_at: None,
            loading_deadline: None,
            preloaded_from_queue: false,
            queue: Vec::new(),
            history: Vec::new(),
        }
    }
}

impl RoomPlayback {
    pub fn current_position(&self) -> f64 {
        if self.is_playing {
            if let Some(started) = self.started_at {
                return self.position_seconds + started.elapsed().as_secs_f64();
            }
            if let Some(deadline) = self.loading_deadline {
                let now = Instant::now();
                if now >= deadline {
                    return self.position_seconds + now.duration_since(deadline).as_secs_f64();
                }
            }
        }
        self.position_seconds
    }

    pub fn track_json_from_entry(entry: &QueueEntry) -> serde_json::Value {
        json!({
            "id": entry.id,
            "title": entry.title,
            "artist": entry.artist,
            "duration": entry.duration,
            "cover_url": entry.cover_url,
            "file_path": entry.file_path,
            "source_type": entry.source_type,
            "video_id": entry.video_id,
            "requester_name": entry.requester_name,
            "note": entry.note,
        })
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RoomReportEntry {
    pub id: String,
    pub room_id: String,
    pub reporter_device_id: String,
    pub reporter_name: String,
    pub reason: String,
    pub created_at: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RoomListEntry {
    #[serde(flatten)]
    pub meta: RoomMeta,
    pub member_count: usize,
    pub report_count: usize,
    #[serde(default)]
    pub reports: Vec<RoomReportEntry>,
    #[serde(default)]
    pub is_playing: bool,
    #[serde(default)]
    pub current_track_id: Option<String>,
    #[serde(default)]
    pub current_track_title: Option<String>,
    #[serde(default)]
    pub current_track_artist: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RoomData {
    pub meta: RoomMeta,
    pub members: HashMap<String, RoomMember>,
    pub playback: RoomPlayback,
    #[serde(default)]
    pub requests: Vec<RoomRequestEntry>,
    #[serde(default)]
    pub reports: Vec<RoomReportEntry>,
    #[serde(skip)]
    pub empty_since: Option<Instant>,
}

impl RoomData {
    pub fn new(meta: RoomMeta) -> Self {
        Self {
            meta,
            members: HashMap::new(),
            playback: RoomPlayback::default(),
            requests: Vec::new(),
            reports: Vec::new(),
            empty_since: Some(Instant::now()),
        }
    }

    pub fn advance_to_next_track(&mut self, conn_opt: Option<&Connection>) {
        if let Some(curr) = self.playback.track.take() {
            let tid = curr.get("id").and_then(|v| v.as_str()).unwrap_or("").to_string();
            if self.playback.preloaded_from_queue {
                self.playback.preloaded_from_queue = false;
                if self.playback.queue.first().map(|q| q.track_id.as_str()) == Some(tid.as_str()) {
                    self.playback.queue.remove(0);
                    for (i, e) in self.playback.queue.iter_mut().enumerate() {
                        e.position = i as i32;
                    }
                }
            }
            let title = curr.get("title").and_then(|v| v.as_str()).unwrap_or("").to_string();
            let artist = curr.get("artist").and_then(|v| v.as_str()).unwrap_or("").to_string();
            let duration = curr.get("duration").and_then(|v| v.as_i64()).unwrap_or(0);
            let cover_url = curr.get("cover_url").and_then(|v| v.as_str()).unwrap_or("").to_string();
            let file_path = curr.get("file_path").and_then(|v| v.as_str()).map(|s| s.to_string());
            let source_type = curr.get("source_type").and_then(|v| v.as_str()).map(|s| s.to_string());
            let video_id = curr.get("video_id").and_then(|v| v.as_str()).map(|s| s.to_string());
            let requester_name = curr.get("requester_name").and_then(|v| v.as_str()).unwrap_or("").to_string();
            let note = curr.get("note").and_then(|v| v.as_str()).unwrap_or("").to_string();

            let finished_entry = QueueEntry {
                id: tid.clone(),
                track_id: tid,
                position: 0,
                added_by: "system".to_string(),
                added_at: now_epoch_secs(),
                requester_name,
                note,
                title,
                artist,
                duration,
                cover_url,
                file_path,
                source_type,
                video_id,
            };

            self.playback.history.push(finished_entry.clone());
            if self.playback.history.len() > 50 {
                self.playback.history.remove(0);
            }

            if self.meta.repeat_mode == "all" {
                let next_pos = self.playback.queue.len() as i32;
                let mut repeat_entry = finished_entry;
                repeat_entry.position = next_pos;
                self.playback.queue.push(repeat_entry);
            }
        } else {
            self.playback.preloaded_from_queue = false;
        }

        if !self.playback.queue.is_empty() {
            let next = self.playback.queue.remove(0);
            for (i, e) in self.playback.queue.iter_mut().enumerate() {
                e.position = i as i32;
            }
            self.playback.track = Some(RoomPlayback::track_json_from_entry(&next));
            self.playback.position_seconds = 0.0;
            if self.playback.is_playing {
                self.playback.started_at = None;
                self.playback.loading_deadline = Some(Instant::now() + Duration::from_secs(8));
            } else {
                self.playback.started_at = None;
                self.playback.loading_deadline = None;
            }
        } else {
            self.playback.track = None;
            self.playback.position_seconds = 0.0;
            self.playback.is_playing = false;
            self.playback.started_at = None;
            self.playback.loading_deadline = None;
        }

        if let Some(conn) = conn_opt {
            let _ = sync_queue_to_db(conn, &self.meta.id, &self.playback.queue);
        }
    }

    pub fn step_previous_track(&mut self, conn_opt: Option<&Connection>) {
        let pos = self.playback.current_position();
        if pos <= 3.0 && !self.playback.history.is_empty() {
            let prev_entry = self.playback.history.pop().unwrap();

            if let Some(curr) = self.playback.track.take() {
                let tid = curr.get("id").and_then(|v| v.as_str()).unwrap_or("").to_string();
                let title = curr.get("title").and_then(|v| v.as_str()).unwrap_or("").to_string();
                let artist = curr.get("artist").and_then(|v| v.as_str()).unwrap_or("").to_string();
                let duration = curr.get("duration").and_then(|v| v.as_i64()).unwrap_or(0);
                let cover_url = curr.get("cover_url").and_then(|v| v.as_str()).unwrap_or("").to_string();
                let file_path = curr.get("file_path").and_then(|v| v.as_str()).map(|s| s.to_string());
                let source_type = curr.get("source_type").and_then(|v| v.as_str()).map(|s| s.to_string());
                let video_id = curr.get("video_id").and_then(|v| v.as_str()).map(|s| s.to_string());
                let requester_name = curr.get("requester_name").and_then(|v| v.as_str()).unwrap_or("").to_string();
                let note = curr.get("note").and_then(|v| v.as_str()).unwrap_or("").to_string();

                self.playback.queue.insert(
                    0,
                    QueueEntry {
                        id: tid.clone(),
                        track_id: tid,
                        position: 0,
                        added_by: "system".to_string(),
                        added_at: now_epoch_secs(),
                        requester_name,
                        note,
                        title,
                        artist,
                        duration,
                        cover_url,
                        file_path,
                        source_type,
                        video_id,
                    },
                );
                for (i, e) in self.playback.queue.iter_mut().enumerate() {
                    e.position = i as i32;
                }
            }

            self.playback.track = Some(RoomPlayback::track_json_from_entry(&prev_entry));
            self.playback.position_seconds = 0.0;
            if self.playback.is_playing {
                self.playback.started_at = None;
                self.playback.loading_deadline = Some(Instant::now() + Duration::from_secs(8));
            } else {
                self.playback.started_at = None;
                self.playback.loading_deadline = None;
            }

            if let Some(conn) = conn_opt {
                let _ = sync_queue_to_db(conn, &self.meta.id, &self.playback.queue);
            }
        } else {
            self.playback.position_seconds = 0.0;
            if self.playback.is_playing {
                self.playback.started_at = Some(Instant::now());
                self.playback.loading_deadline = None;
            } else {
                self.playback.started_at = None;
                self.playback.loading_deadline = None;
            }
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[allow(non_snake_case)]
pub struct RoomCreateResult {
    pub room: RoomData,
    pub role: String,
    pub member_token: String,
    pub memberToken: String,
    pub creator_token: String,
    pub creatorToken: String,
    pub room_id: String,
    pub roomId: String,
    // Backwards-compatible fields matching flat RoomData:
    pub meta: RoomMeta,
    pub members: HashMap<String, RoomMember>,
    pub playback: RoomPlayback,
    pub requests: Vec<RoomRequestEntry>,
    #[serde(default)]
    pub reports: Vec<RoomReportEntry>,
}

// ── State Management ────────────────────────────────────────────────────────

#[derive(Clone)]
pub struct RoomState {
    pub rooms: Arc<Mutex<HashMap<String, RoomData>>>,
    pub join_limiter: Arc<Mutex<IpRateLimiter>>,
    tunnel_join_limiter: Arc<Mutex<HashMap<String, Vec<Instant>>>>,
    loopback_ip_limiter: Arc<Mutex<IpRateLimiter>>,
    pub room_pw_fail_limiter: Arc<Mutex<HashMap<String, Vec<Instant>>>>,
}

impl Default for RoomState {
    fn default() -> Self {
        Self {
            rooms: Arc::new(Mutex::new(HashMap::new())),
            join_limiter: Arc::new(Mutex::new(IpRateLimiter::new(
                RATE_LIMIT_MAX_ATTEMPTS,
                RATE_LIMIT_WINDOW,
            ))),
            tunnel_join_limiter: Arc::new(Mutex::new(HashMap::new())),
            loopback_ip_limiter: Arc::new(Mutex::new(IpRateLimiter::new(
                LOOPBACK_RATE_LIMIT_MAX_ATTEMPTS,
                RATE_LIMIT_WINDOW,
            ))),
            room_pw_fail_limiter: Arc::new(Mutex::new(HashMap::new())),
        }
    }
}

/// Automatically promote and start playing the first queued track when `auto_play_queue`
/// is enabled and the room is idle (`track.is_none()` or waiting on a `preloaded_from_queue`
/// track). Never unpauses a track that was manually paused.
fn maybe_auto_play_from_queue(room: &mut RoomData) -> bool {
    if !room.meta.auto_play_queue || room.playback.is_playing || room.playback.queue.is_empty() {
        return false;
    }
    if room.playback.track.is_some() && !room.playback.preloaded_from_queue {
        return false;
    }
    let next = room.playback.queue.remove(0);
    for (i, e) in room.playback.queue.iter_mut().enumerate() {
        e.position = i as i32;
    }
    room.playback.track = Some(RoomPlayback::track_json_from_entry(&next));
    room.playback.position_seconds = 0.0;
    room.playback.preloaded_from_queue = false;
    room.playback.is_playing = true;
    room.playback.started_at = None;
    room.playback.loading_deadline = Some(Instant::now() + Duration::from_secs(8));
    true
}

impl RoomState {
    pub fn new() -> Self {
        Self::default()
    }

    /// Per-room failed-password rate limit (max 10 failed attempts per 60s per `room_id`).
    pub fn check_room_pw_fail_limit(&self, room_id: &str) -> Result<(), Duration> {
        let now = Instant::now();
        let mut map = self
            .room_pw_fail_limiter
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        if let Some(entry) = map.get_mut(room_id) {
            entry.retain(|t| now.duration_since(*t) < RATE_LIMIT_WINDOW);
            if entry.len() >= ROOM_PW_FAIL_MAX_ATTEMPTS {
                let earliest = entry[0];
                let elapsed = now.duration_since(earliest);
                let retry_after = RATE_LIMIT_WINDOW.saturating_sub(elapsed);
                return Err(retry_after.max(Duration::from_secs(1)));
            }
        }
        Ok(())
    }

    /// Record a failed password attempt for `room_id`.
    pub fn record_room_pw_failure(&self, room_id: &str) {
        let now = Instant::now();
        let mut map = self
            .room_pw_fail_limiter
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        if map.len() > 2048 {
            map.retain(|_, ts| {
                ts.retain(|t| now.duration_since(*t) < RATE_LIMIT_WINDOW);
                !ts.is_empty()
            });
        }
        let entry = map.entry(room_id.to_string()).or_default();
        entry.retain(|t| now.duration_since(*t) < RATE_LIMIT_WINDOW);
        entry.push(now);
    }

    /// Sweep expired entries from all in-memory rate limiters.
    pub fn sweep_rate_limiters(&self) {
        let now = Instant::now();
        self.join_limiter
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .sweep();
        self.loopback_ip_limiter
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .sweep();
        self.tunnel_join_limiter
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .retain(|_, ts| {
                ts.retain(|t| now.duration_since(*t) < RATE_LIMIT_WINDOW);
                !ts.is_empty()
            });
        self.room_pw_fail_limiter
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .retain(|_, ts| {
                ts.retain(|t| now.duration_since(*t) < RATE_LIMIT_WINDOW);
                !ts.is_empty()
            });
    }

    /// Rate-limit `room_join` attempts.
    ///
    /// Cloudflare Tunnel (`cloudflared`) and local reverse proxies forward all
    /// café patrons over loopback (`127.0.0.1` / `::1` / `localhost`). For
    /// loopback peers we enforce a high aggregate cap (`500` / min) and key the
    /// `5` / min brute-force bucket by `format!("{}:{}", ip, dev_id)` so >5 café
    /// patrons can join concurrently without locking out the shop, while LAN
    /// peers continue to be capped at `5` / min per distinct LAN IP.
    pub fn check_join_rate_limit(
        &self,
        raw_ip_opt: Option<&str>,
        dev_id: &str,
    ) -> Result<(), Duration> {
        let trimmed = raw_ip_opt.map(str::trim).unwrap_or("");
        let ip = parse_ip_or_default(if trimmed.is_empty() { None } else { Some(trimmed) });
        let is_loopback_or_tunnel = trimmed.is_empty()
            || trimmed == "127.0.0.1"
            || trimmed == "::1"
            || trimmed.eq_ignore_ascii_case("localhost")
            || ip.is_loopback();

        if is_loopback_or_tunnel {
            {
                let mut loop_limiter = self
                    .loopback_ip_limiter
                    .lock()
                    .unwrap_or_else(|e| e.into_inner());
                loop_limiter.check_and_record(ip)?;
            }

            let ip_label = if trimmed.eq_ignore_ascii_case("localhost") {
                "localhost".to_string()
            } else {
                ip.to_string()
            };
            let bucket_key = format!("{}:{}", ip_label, dev_id);
            let now = Instant::now();
            let mut map = self
                .tunnel_join_limiter
                .lock()
                .unwrap_or_else(|e| e.into_inner());

            if map.len() > 2048 {
                map.retain(|_, ts| {
                    ts.retain(|t| now.duration_since(*t) < RATE_LIMIT_WINDOW);
                    !ts.is_empty()
                });
            }

            let entry = map.entry(bucket_key).or_default();
            entry.retain(|t| now.duration_since(*t) < RATE_LIMIT_WINDOW);
            if entry.len() >= RATE_LIMIT_MAX_ATTEMPTS {
                let earliest = entry[0];
                let elapsed = now.duration_since(earliest);
                let retry_after = RATE_LIMIT_WINDOW.saturating_sub(elapsed);
                return Err(retry_after.max(Duration::from_secs(1)));
            }
            entry.push(now);
            Ok(())
        } else {
            let mut limiter = self
                .join_limiter
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            limiter.check_and_record(ip)
        }
    }

    /// Load persisted rooms and queues from the database on startup.
    pub fn load_from_db(&self, conn: &Connection) -> Result<(), String> {
        let mut stmt = conn
            .prepare(
                "SELECT id, name, description, visibility, password_hash, owner_device_id,
                        owner_name, cover_url, max_members, playback_mode, created_at,
                        is_pinned, repeat_mode, sync_volume, request_policy,
                        creator_device_id, creator_secret_hash, linked_playlist_id,
                        COALESCE(auto_play_queue, 0)
                 FROM rooms",
            )
            .map_err(|e| e.to_string())?;

        let room_rows = stmt
            .query_map([], |row| {
                let pwd_hash: Option<String> = row.get(4)?;
                let has_password = pwd_hash.as_ref().is_some_and(|h| !h.is_empty());
                let is_pinned: bool = row.get::<_, i32>(11).map(|v| v != 0).unwrap_or(false);
                let repeat_mode: String = row.get(12).unwrap_or_else(|_| "off".to_string());
                let sync_volume: bool = row.get::<_, i32>(13).map(|v| v != 0).unwrap_or(false);
                let request_policy: String = row.get(14).unwrap_or_else(|_| "approval".to_string());
                let creator_device_id: String = row.get(15).unwrap_or_default();
                let creator_secret_hash: Option<String> = row.get(16).ok();
                let linked_playlist_id: Option<String> = row.get(17).ok();
                let auto_play_queue: bool = row.get::<_, i32>(18).map(|v| v != 0).unwrap_or(false);

                Ok(RoomMeta {
                    id: row.get(0)?,
                    name: row.get(1)?,
                    description: row.get(2)?,
                    visibility: row.get(3)?,
                    password_hash: pwd_hash,
                    has_password,
                    owner_device_id: row.get(5)?,
                    owner_name: row.get(6)?,
                    cover_url: row.get(7)?,
                    max_members: row.get(8)?,
                    playback_mode: row.get(9)?,
                    created_at: row.get(10)?,
                    is_pinned,
                    repeat_mode,
                    sync_volume,
                    auto_play_queue,
                    request_policy,
                    creator_device_id,
                    creator_secret_hash,
                    linked_playlist_id,
                })
            })
            .map_err(|e| e.to_string())?;

        let mut rooms_map = self.rooms.lock().map_err(lock_err_str)?;
        for r_res in room_rows {
            let meta = r_res.map_err(|e| e.to_string())?;
            let mut room = RoomData::new(meta);

            // Load queue with artist aggregation and stream metadata
            let mut q_stmt = conn
                .prepare(
                    "SELECT q.room_id, q.track_id, q.position, q.added_by, q.added_at,
                            COALESCE(t.title, ''),
                            COALESCE((
                                SELECT GROUP_CONCAT(a.name, ', ')
                                FROM track_artists ta
                                JOIN artists a ON ta.artist_id = a.id
                                WHERE ta.track_id = t.id
                            ), '') AS artist,
                            COALESCE(t.duration, 0),
                            COALESCE(t.cover_url, ''),
                            t.file_path, t.source_type, t.video_id,
                            COALESCE(q.requester_name, ''),
                            COALESCE(q.note, '')
                     FROM room_queue q
                     LEFT JOIN tracks t ON q.track_id = t.id
                     WHERE q.room_id = ?
                     ORDER BY q.position ASC",
                )
                .map_err(|e| e.to_string())?;

            let q_entries = q_stmt
                .query_map([&room.meta.id], |row| {
                    let track_id: String = row.get(1)?;
                    let mut cover_url: String = row.get(8)?;
                    let mut file_path: Option<String> = row.get(9).ok();
                    let mut source_type: Option<String> = row.get(10).ok();
                    let mut video_id: Option<String> = row.get(11).ok();

                    if file_path.as_deref().unwrap_or("").trim().is_empty() {
                        if let Some(vid) = video_id
                            .as_deref()
                            .map(str::trim)
                            .filter(|s| !s.is_empty())
                            .map(String::from)
                            .or_else(|| {
                                track_id
                                    .strip_prefix("yt:")
                                    .or_else(|| track_id.strip_prefix("yt_"))
                                    .map(str::trim)
                                    .filter(|s| !s.is_empty())
                                    .map(String::from)
                            })
                        {
                            file_path = Some(format!("yt:{}", vid));
                            if video_id.as_deref().unwrap_or("").trim().is_empty() {
                                video_id = Some(vid.clone());
                            }
                            if source_type.as_deref().unwrap_or("").trim().is_empty() {
                                source_type = Some("stream".to_string());
                            }
                            if cover_url.trim().is_empty() {
                                cover_url = format!("https://i.ytimg.com/vi/{}/hqdefault.jpg", vid);
                            }
                        }
                    }

                    Ok(QueueEntry {
                        id: track_id.clone(),
                        track_id,
                        position: row.get(2)?,
                        added_by: row.get(3)?,
                        added_at: row.get(4)?,
                        requester_name: row.get(12).unwrap_or_default(),
                        note: row.get(13).unwrap_or_default(),
                        title: row.get(5)?,
                        artist: row.get(6)?,
                        duration: row.get(7)?,
                        cover_url,
                        file_path,
                        source_type,
                        video_id,
                    })
                })
                .map_err(|e| e.to_string())?;

            for entry in q_entries.flatten() {
                room.playback.queue.push(entry);
            }

            // Load pending song requests
            if let Ok(mut req_stmt) = conn.prepare(
                "SELECT r.id, r.room_id, r.track_id, r.requested_by, r.requester_name, r.note, r.upvotes_json, r.created_at,
                        COALESCE(t.title, ''),
                        COALESCE((
                            SELECT GROUP_CONCAT(a.name, ', ')
                            FROM track_artists ta
                            JOIN artists a ON ta.artist_id = a.id
                            WHERE ta.track_id = t.id
                        ), '') AS artist,
                        COALESCE(t.duration, 0),
                        COALESCE(t.cover_url, '')
                 FROM room_requests r
                 LEFT JOIN tracks t ON r.track_id = t.id
                 WHERE r.room_id = ?
                 ORDER BY r.created_at ASC",
            ) {
                if let Ok(req_entries) = req_stmt.query_map([&room.meta.id], |row| {
                    let upvotes_raw: String = row.get(6).unwrap_or_else(|_| "[]".to_string());
                    let upvotes: Vec<String> = serde_json::from_str(&upvotes_raw).unwrap_or_default();
                    Ok(RoomRequestEntry {
                        id: row.get(0)?,
                        room_id: row.get(1)?,
                        track_id: row.get(2)?,
                        requested_by: row.get(3)?,
                        requester_name: row.get(4)?,
                        note: row.get(5)?,
                        upvotes,
                        created_at: row.get(7)?,
                        title: row.get(8)?,
                        artist: row.get(9)?,
                        duration: row.get(10)?,
                        cover_url: row.get(11)?,
                    })
                }) {
                    for entry in req_entries.flatten() {
                        room.requests.push(entry);
                    }
                    room.requests.sort_by(|a, b| {
                        b.upvotes.len().cmp(&a.upvotes.len()).then_with(|| a.created_at.cmp(&b.created_at))
                    });
                }
            }

            if let Some(first) = room.playback.queue.first() {
                room.playback.track = Some(RoomPlayback::track_json_from_entry(first));
                room.playback.preloaded_from_queue = true;
            }

            rooms_map.insert(room.meta.id.clone(), room);
        }

        Ok(())
    }

    /// Evicts rooms that have 0 members and have been empty longer than `max_idle`.
    /// Pinned café rooms (`meta.is_pinned == true`) are permanent and NEVER evicted.
    pub fn cleanup_empty_rooms(
        &self,
        conn_opt: Option<&Connection>,
        max_idle: Duration,
    ) -> Vec<String> {
        let mut evicted = Vec::new();
        if let Ok(mut rooms_map) = self.rooms.lock() {
            let now = Instant::now();
            let mut to_remove = Vec::new();
            for (id, room) in rooms_map.iter() {
                // Pinned café rooms are immune to empty room eviction
                if room.meta.is_pinned {
                    continue;
                }
                if room.members.is_empty() {
                    if let Some(empty_since) = room.empty_since {
                        if now.duration_since(empty_since) >= max_idle {
                            to_remove.push(id.clone());
                        }
                    }
                }
            }
            for id in to_remove {
                rooms_map.remove(&id);
                evicted.push(id);
            }
        }

        if let Some(conn) = conn_opt {
            for id in &evicted {
                let _ = conn.execute("DELETE FROM rooms WHERE id = ?", [id]);
            }
        }

        evicted
    }
}

// ── Helpers ─────────────────────────────────────────────────────────────────

fn now_epoch_secs() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs() as i64
}

pub fn member_secret_matches(expected: &str, provided: &str) -> bool {
    if expected.len() != provided.len() {
        return false;
    }
    expected
        .bytes()
        .zip(provided.bytes())
        .fold(0u8, |acc, (a, b)| acc | (a ^ b))
        == 0
}

pub fn is_admin_caller(caller_permission: Option<&str>, admin_bypass: Option<bool>) -> bool {
    match caller_permission {
        Some("write") => true,
        Some(_) => false,
        None => admin_bypass.unwrap_or(false),
    }
}

type AgentRoomGrantKey = (String, String, String);
type AgentRoomGrantVal = (String, Option<String>);

static AGENT_ROOM_TOKEN_GRANTS: std::sync::LazyLock<
    std::sync::Mutex<HashMap<AgentRoomGrantKey, AgentRoomGrantVal>>,
> = std::sync::LazyLock::new(|| std::sync::Mutex::new(HashMap::new()));

pub fn record_agent_room_token_grant(
    session_id: &str,
    device_id: &str,
    room_id: &str,
    member_token: String,
    creator_token: Option<String>,
) {
    if session_id.trim().is_empty() || device_id.trim().is_empty() || room_id.trim().is_empty() {
        return;
    }
    if let Ok(mut map) = AGENT_ROOM_TOKEN_GRANTS.lock() {
        if map.len() >= 256 {
            map.clear();
        }
        map.insert(
            (
                session_id.trim().to_string(),
                device_id.trim().to_string(),
                room_id.trim().to_string(),
            ),
            (member_token, creator_token),
        );
    }
}

const VERIFIED_ROOM_ACTION_TICKET_TTL: std::time::Duration = std::time::Duration::from_secs(60);

static VERIFIED_ROOM_ACTION_JOIN_TICKETS: std::sync::LazyLock<
    std::sync::Mutex<HashMap<(String, String), std::time::Instant>>,
> = std::sync::LazyLock::new(|| std::sync::Mutex::new(HashMap::new()));

pub(crate) async fn verify_room_action_join_password(
    state: &RoomState,
    room_id: &str,
    target_device_id: Option<&str>,
    password: Option<&str>,
    is_admin: bool,
    grant_ticket: bool,
) -> Result<(), String> {
    let (vis_snap, pwd_hash_snap) = {
        let rooms_map = state.rooms.lock().map_err(lock_err_str)?;
        let room = rooms_map
            .get(room_id)
            .ok_or_else(|| "Room not found".to_string())?;
        (room.meta.visibility.clone(), room.meta.password_hash.clone())
    };

    if vis_snap == "private" && !is_admin {
        if let Some(hash) = pwd_hash_snap {
            let pwd = password.unwrap_or("").trim().to_string();
            if pwd.is_empty() {
                return Err("403: Password required".to_string());
            }
            if let Err(retry_after) = state.check_room_pw_fail_limit(room_id) {
                return Err(format!(
                    "429: Too many failed password attempts. Please try again after {}s",
                    retry_after.as_secs()
                ));
            }
            let _permit = bcrypt_semaphore().acquire().await.map_err(|e| e.to_string())?;
            let valid = tokio::task::spawn_blocking(move || {
                bcrypt::verify(&pwd, &hash).unwrap_or(false)
            })
            .await
            .map_err(|e| format!("Verify task failed: {}", e))?;
            if !valid {
                state.record_room_pw_failure(room_id);
                return Err("403: Incorrect room password".to_string());
            }
            if grant_ticket {
                if let Some(dev) = target_device_id.map(str::trim).filter(|s| !s.is_empty()) {
                    if let Ok(mut map) = VERIFIED_ROOM_ACTION_JOIN_TICKETS.lock() {
                        let now = std::time::Instant::now();
                        map.retain(|_, ts| now.saturating_duration_since(*ts) < VERIFIED_ROOM_ACTION_TICKET_TTL);
                        if map.len() >= 256 {
                            map.clear();
                        }
                        map.insert((room_id.to_owned(), dev.to_owned()), now);
                    }
                }
            }
        }
    }
    Ok(())
}

pub(crate) fn consume_verified_room_action_join_ticket(room_id: &str, device_id: &str) -> bool {
    let Ok(mut map) = VERIFIED_ROOM_ACTION_JOIN_TICKETS.lock() else {
        return false;
    };
    let now = std::time::Instant::now();
    map.retain(|_, ts| now.saturating_duration_since(*ts) < VERIFIED_ROOM_ACTION_TICKET_TTL);
    map.remove(&(room_id.to_owned(), device_id.to_owned())).is_some()
}

pub fn take_agent_room_token_grant(
    session_id: &str,
    device_id: &str,
    room_id: &str,
) -> Option<(String, Option<String>)> {
    let mut map = AGENT_ROOM_TOKEN_GRANTS.lock().ok()?;
    map.remove(&(
        session_id.trim().to_string(),
        device_id.trim().to_string(),
        room_id.trim().to_string(),
    ))
}

pub fn verify_member_token(
    room: &RoomData,
    device_id: &str,
    member_token: Option<&str>,
    caller_permission: Option<&str>,
) -> Result<(), String> {
    if room.meta.is_pinned && (caller_permission == Some("write") || caller_permission.is_none()) {
        return Ok(());
    }
    if (caller_permission == Some("write") || caller_permission.is_none())
        && member_token.is_none()
        && (device_id == "desktop" || device_id == room.meta.owner_device_id)
    {
        return Ok(());
    }

    let member = room
        .members
        .get(device_id)
        .ok_or_else(|| format!("Authentication required: device '{}' is not a member of room", device_id))?;

    let Some(provided) = member_token.map(str::trim).filter(|s| !s.is_empty()) else {
        return Err("403: Invalid or missing room member token".to_string());
    };

    if !member_secret_matches(&member.member_secret, provided) {
        return Err("403: Invalid or missing room member token".to_string());
    }

    Ok(())
}

pub fn check_room_action_with_caller(
    room: &RoomData,
    device_id: Option<&str>,
    action: &str,
    caller_permission: Option<&str>,
) -> Result<(), String> {
    if room.meta.is_pinned && (caller_permission == Some("write") || caller_permission.is_none()) {
        return Ok(());
    }
    check_permission_for_action(room, device_id, action)
}

pub fn check_permission_for_action(
    room: &RoomData,
    device_id: Option<&str>,
    action: &str,
) -> Result<(), String> {
    let Some(dev_id) = device_id.map(str::trim).filter(|s| !s.is_empty()) else {
        return Err("Authentication required: device_id missing or not in room".to_string());
    };

    let role = room
        .members
        .get(dev_id)
        .map(|m| m.role.as_str())
        .or_else(|| {
            if dev_id == room.meta.owner_device_id {
                Some("owner")
            } else {
                None
            }
        })
        .ok_or_else(|| format!("Authentication required: device '{}' is not a member of room", dev_id))?;

    match action {
        "admin" => {
            if role == "owner" {
                Ok(())
            } else {
                Err(format!("Action '{}' requires owner role", action))
            }
        }
        "playback" => {
            if role == "owner" || role == "dj" {
                Ok(())
            } else {
                Err("Only room owner or DJ can control playback".to_string())
            }
        }
        "queue_add" => {
            if role == "owner" || role == "dj" || room.meta.playback_mode == "jukebox" {
                Ok(())
            } else {
                Err("Only owner or DJ can add to queue in sync mode".to_string())
            }
        }
        "queue_manage" => {
            if role == "owner" || role == "dj" {
                Ok(())
            } else {
                Err("Only owner or DJ can manage queue".to_string())
            }
        }
        _ => Ok(()),
    }
}

pub fn sync_queue_to_db(conn: &Connection, room_id: &str, queue: &[QueueEntry]) -> Result<(), String> {
    let tx = conn.unchecked_transaction().map_err(|e| e.to_string())?;
    tx.execute("DELETE FROM room_queue WHERE room_id = ?", [room_id])
        .map_err(|e| e.to_string())?;
    for (idx, entry) in queue.iter().enumerate() {
        tx.execute(
            "INSERT INTO room_queue (room_id, track_id, position, added_by, added_at, requester_name, note) VALUES (?, ?, ?, ?, ?, ?, ?)",
            rusqlite::params![room_id, &entry.track_id, idx as i32, &entry.added_by, entry.added_at, &entry.requester_name, &entry.note],
        ).map_err(|e| e.to_string())?;
    }
    tx.commit().map_err(|e| e.to_string())?;
    Ok(())
}

pub fn track_info_from_db(
    conn: &Connection,
    track_id: &str,
) -> (String, String, i64, String, Option<String>, Option<String>, Option<String>) {
    let mut title = "Track".to_string();
    let mut artist = "".to_string();
    let mut duration = 0i64;
    let mut cover_url = "".to_string();
    let mut file_path: Option<String> = None;
    let mut source_type: Option<String> = None;
    let mut video_id: Option<String> = None;
    let mut found = false;

    if let Ok(mut stmt) = conn.prepare(
        "SELECT t.title,
                COALESCE((
                    SELECT GROUP_CONCAT(a.name, ', ')
                    FROM track_artists ta
                    JOIN artists a ON ta.artist_id = a.id
                    WHERE ta.track_id = t.id
                ), '') AS artist,
                t.duration,
                COALESCE(t.cover_url, ''),
                t.file_path,
                t.source_type,
                t.video_id
         FROM tracks t
         WHERE t.id = ?",
    ) {
        if let Ok(mut rows) = stmt.query([track_id]) {
            if let Ok(Some(row)) = rows.next() {
                found = true;
                title = row.get(0).unwrap_or(title);
                artist = row.get(1).unwrap_or(artist);
                duration = row.get(2).unwrap_or(0);
                cover_url = row.get(3).unwrap_or(cover_url);
                file_path = row.get(4).ok();
                source_type = row.get(5).ok();
                video_id = row.get(6).ok();
            }
        }
    }

    let yt_fallback_vid = video_id
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(String::from)
        .or_else(|| {
            track_id
                .strip_prefix("yt:")
                .or_else(|| track_id.strip_prefix("yt_"))
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(String::from)
        });

    if let Some(vid) = yt_fallback_vid {
        if !found || file_path.as_deref().unwrap_or("").trim().is_empty() {
            file_path = Some(format!("yt:{}", vid));
        }
        if video_id.as_deref().unwrap_or("").trim().is_empty() {
            video_id = Some(vid.clone());
        }
        if source_type.as_deref().unwrap_or("").trim().is_empty() {
            source_type = Some("stream".to_string());
        }
        if cover_url.trim().is_empty() {
            cover_url = format!("https://i.ytimg.com/vi/{}/hqdefault.jpg", vid);
        }
    }

    (title, artist, duration, cover_url, file_path, source_type, video_id)
}

pub(crate) type RoomEventEmitterFn = dyn Fn(&str, serde_json::Value) + Send + Sync;

#[derive(Clone, Copy)]
pub(crate) enum RoomCtx<'a> {
    App(&'a tauri::AppHandle),
    Headless {
        db: Option<&'a DbState>,
        emit: Option<&'a RoomEventEmitterFn>,
    },
}

impl<'a> RoomCtx<'a> {
    pub(crate) fn emit_all(&self, event: &str, payload: serde_json::Value) {
        match self {
            Self::App(app) => crate::emit_all(app, event, payload),
            Self::Headless { emit: Some(f), .. } => f(event, payload),
            Self::Headless { emit: None, .. } => {}
        }
    }

    pub(crate) fn with_db<R>(&self, f: impl FnOnce(&Connection) -> R) -> Option<R> {
        match self {
            Self::App(app) => app
                .try_state::<DbState>()
                .and_then(|db| db.conn.lock().ok().map(|c| f(&c))),
            Self::Headless { db: Some(db), .. } => db.conn.lock().ok().map(|c| f(&c)),
            Self::Headless { db: None, .. } => None,
        }
    }

    pub(crate) fn with_db_mut_res<R>(
        &self,
        f: impl FnOnce(&mut Connection) -> Result<R, String>,
    ) -> Option<Result<R, String>> {
        match self {
            Self::App(app) => app
                .try_state::<DbState>()
                .and_then(|db| db.conn.lock().ok().map(|mut c| f(&mut c))),
            Self::Headless { db: Some(db), .. } => db.conn.lock().ok().map(|mut c| f(&mut c)),
            Self::Headless { db: None, .. } => None,
        }
    }

    pub(crate) fn with_reader<R>(&self, f: impl FnOnce(&Connection) -> R) -> Option<R> {
        match self {
            Self::App(app) => app
                .try_state::<DbState>()
                .and_then(|db| db.reader().ok().map(|c| f(&c))),
            Self::Headless { db: Some(db), .. } => db.reader().ok().map(|c| f(&c)),
            Self::Headless { db: None, .. } => None,
        }
    }
}

fn emit_room_state_ctx(ctx: RoomCtx<'_>, room_id: &str, playback: &RoomPlayback) {
    let payload = json!({
        "room_id": room_id,
        "track": playback.track,
        "position_seconds": playback.current_position(),
        "is_playing": playback.is_playing,
        "volume": playback.volume,
        "queue": playback.queue,
        "history": playback.history,
    });
    ctx.emit_all("room-state", payload);
}

fn emit_room_state(app: &tauri::AppHandle, room_id: &str, playback: &RoomPlayback) {
    emit_room_state_ctx(RoomCtx::App(app), room_id, playback);
}

fn emit_queue_changed_ctx(ctx: RoomCtx<'_>, room_id: &str, queue: &[QueueEntry]) {
    let payload = json!({
        "room_id": room_id,
        "queue": queue,
    });
    ctx.emit_all("room-queue-changed", payload);
}

fn emit_queue_changed(app: &tauri::AppHandle, room_id: &str, queue: &[QueueEntry]) {
    emit_queue_changed_ctx(RoomCtx::App(app), room_id, queue);
}

fn emit_requests_changed_ctx(ctx: RoomCtx<'_>, room_id: &str, requests: &[RoomRequestEntry]) {
    let payload = json!({
        "room_id": room_id,
        "requests": requests,
    });
    ctx.emit_all("room-requests-changed", payload);
}

fn emit_meta_changed_ctx(ctx: RoomCtx<'_>, room_id: &str, meta: &RoomMeta) {
    let payload = json!({
        "room_id": room_id,
        "meta": meta,
    });
    ctx.emit_all("room-meta-changed", payload);
}

fn parse_ip_or_default(ip_opt: Option<&str>) -> IpAddr {
    ip_opt
        .and_then(|s| s.parse::<IpAddr>().ok())
        .unwrap_or_else(|| "127.0.0.1".parse::<IpAddr>().unwrap())
}

fn ensure_non_write_cannot_claim_desktop(
    dev_id: &str,
    caller_permission: Option<&str>,
) -> Result<(), String> {
    if caller_permission.is_some_and(|p| p != "write")
        && dev_id.trim().eq_ignore_ascii_case("desktop")
    {
        return Err("403: Reserved deviceId 'desktop' requires write permission".to_string());
    }
    Ok(())
}

/// Run a short SQLite write strictly OUTSIDE any `RoomState::rooms` lock.
fn with_db_conn(app: &tauri::AppHandle, f: impl FnOnce(&Connection)) {
    RoomCtx::App(app).with_db(f);
}

fn with_db_conn_ctx(ctx: RoomCtx<'_>, f: impl FnOnce(&Connection)) {
    ctx.with_db(f);
}

/// Read track metadata strictly OUTSIDE any `RoomState::rooms` lock (note `DbState::reader()` falls back to `conn.lock()` when read pool is empty).
fn read_track_info_ctx(
    ctx: RoomCtx<'_>,
    track_id: &str,
) -> (String, String, i64, String, Option<String>, Option<String>, Option<String>) {
    if let Some(res) = ctx.with_reader(|conn| track_info_from_db(conn, track_id)) {
        return res;
    }
    ("Track".to_string(), "".to_string(), 0, "".to_string(), None, None, None)
}

struct StaleMemberSweep {
    owner_changes: Vec<(String, String, String, String)>,
    members_left: Vec<(String, String)>,
    paused_empty_states: Vec<(String, RoomPlayback)>,
}

fn collect_stale_members_in_memory(state: &RoomState) -> StaleMemberSweep {
    let now = now_epoch_secs();
    let mut owner_changes = Vec::new();
    let mut members_left = Vec::new();
    let mut paused_empty_states = Vec::new();

    if let Ok(mut rooms_map) = state.rooms.lock() {
        for (room_id, room) in rooms_map.iter_mut() {
            let stale_device_ids: Vec<String> = room
                .members
                .iter()
                .filter(|(_, m)| now - m.last_seen_at > MEMBER_STALE_TIMEOUT_SECS)
                .map(|(id, _)| id.clone())
                .collect();

            for dev_id in stale_device_ids {
                let is_owner = dev_id == room.meta.owner_device_id;
                room.members.remove(&dev_id);
                members_left.push((room_id.clone(), dev_id.clone()));

                if is_owner {
                    if room.meta.is_pinned {
                        // Pinned café rooms never transfer ownership to guests
                        continue;
                    }
                    let next_owner = room
                        .members
                        .values()
                        .filter(|m| m.role == "dj")
                        .min_by_key(|m| (m.joined_at, &m.device_id))
                        .cloned()
                        .or_else(|| {
                            room.members
                                .values()
                                .filter(|m| m.role == "listener")
                                .min_by_key(|m| (m.joined_at, &m.device_id))
                                .cloned()
                        });

                    if let Some(next) = next_owner {
                        if let Some(m) = room.members.get_mut(&next.device_id) {
                            m.role = "owner".to_string();
                        }
                        room.meta.owner_device_id = next.device_id.clone();
                        room.meta.owner_name = next.device_name.clone();
                        owner_changes.push((
                            room_id.clone(),
                            next.device_id,
                            next.device_name,
                            "auto_succession".to_string(),
                        ));
                    } else {
                        room.empty_since = Some(Instant::now());
                    }
                }
            }

            if room.members.is_empty() {
                if room.empty_since.is_none() {
                    room.empty_since = Some(Instant::now());
                }
                if pause_empty_room(room) {
                    paused_empty_states.push((room_id.clone(), room.playback.clone()));
                }
            }
        }
    }

    StaleMemberSweep {
        owner_changes,
        members_left,
        paused_empty_states,
    }
}

fn emit_stale_member_events(app: &tauri::AppHandle, sweep: StaleMemberSweep) {
    for (room_id, dev_id) in sweep.members_left {
        crate::emit_all(
            app,
            "room-member-left",
            json!({ "room_id": room_id, "device_id": dev_id }),
        );
    }

    for (room_id, new_owner_id, new_owner_name, reason) in sweep.owner_changes {
        crate::emit_all(
            app,
            "room-owner-changed",
            json!({
                "room_id": room_id,
                "new_owner_device_id": new_owner_id,
                "new_owner_name": new_owner_name,
                "reason": reason,
            }),
        );
    }

    for (room_id, playback) in sweep.paused_empty_states {
        emit_room_state(app, &room_id, &playback);
    }
}

pub fn sweep_stale_members(app: &tauri::AppHandle, state: &RoomState, conn_opt: Option<&Connection>) {
    let sweep = collect_stale_members_in_memory(state);

    if let Some(conn) = conn_opt {
        for (room_id, new_owner_id, new_owner_name, _) in &sweep.owner_changes {
            let _ = conn.execute(
                "UPDATE rooms SET owner_device_id = ?, owner_name = ? WHERE id = ?",
                [new_owner_id, new_owner_name, room_id],
            );
        }
    }

    emit_stale_member_events(app, sweep);
}

pub fn handle_owner_leave(
    app: &tauri::AppHandle,
    room: &mut RoomData,
    conn_opt: Option<&Connection>,
    dev_id: &str,
) {
    handle_owner_leave_ctx(RoomCtx::App(app), room, conn_opt, dev_id);
}

pub(crate) fn handle_owner_leave_ctx(
    ctx: RoomCtx<'_>,
    room: &mut RoomData,
    conn_opt: Option<&Connection>,
    dev_id: &str,
) {
    if dev_id != room.meta.owner_device_id {
        return;
    }
    if room.meta.is_pinned {
        return;
    }
    let next_owner = room
        .members
        .values()
        .filter(|m| m.role == "dj")
        .min_by_key(|m| (m.joined_at, &m.device_id))
        .cloned()
        .or_else(|| {
            room.members
                .values()
                .filter(|m| m.role == "listener")
                .min_by_key(|m| (m.joined_at, &m.device_id))
                .cloned()
        });

    if let Some(next) = next_owner {
        if let Some(m) = room.members.get_mut(&next.device_id) {
            m.role = "owner".to_string();
        }
        room.meta.owner_device_id = next.device_id.clone();
        room.meta.owner_name = next.device_name.clone();
        if let Some(conn) = conn_opt {
            let _ = conn.execute(
                "UPDATE rooms SET owner_device_id = ?, owner_name = ? WHERE id = ?",
                [&room.meta.owner_device_id, &room.meta.owner_name, &room.meta.id],
            );
        }
        ctx.emit_all(
            "room-owner-changed",
            json!({
                "room_id": room.meta.id,
                "new_owner_device_id": room.meta.owner_device_id,
                "new_owner_name": room.meta.owner_name,
                "reason": "auto_succession",
            }),
        );
    } else {
        room.empty_since = Some(Instant::now());
    }
}

// ── Background Ticker & Daemon ──────────────────────────────────────────────

/// Background daemon that periodically (every 15 seconds) sweeps stale members (>90s)
/// and every 60 seconds cleans up empty rooms (0 active members) that have been idle
/// for >= 2 hours (7200 seconds, skipping pinned café rooms).
pub fn start_empty_room_cleaner_daemon(app: tauri::AppHandle, state: RoomState) {
    tauri::async_runtime::spawn(async move {
        let mut cleanup_timer = tokio::time::interval(Duration::from_secs(15));
        let mut tick_count = 0u32;
        loop {
            cleanup_timer.tick().await;
            tick_count = tick_count.wrapping_add(1);

            if tick_count % 4 == 0 {
                state.sweep_rate_limiters();
            }

            // Hold ONLY `state.rooms.lock()` here; DB persistence happens strictly AFTER release.
            let sweep = collect_stale_members_in_memory(&state);
            let evicted = if tick_count % 4 == 0 {
                state.cleanup_empty_rooms(None, EMPTY_ROOM_TIMEOUT)
            } else {
                Vec::new()
            };

            if !sweep.owner_changes.is_empty() || !evicted.is_empty() {
                with_db_conn(&app, |conn| {
                    for (room_id, new_owner_id, new_owner_name, _) in &sweep.owner_changes {
                        let _ = conn.execute(
                            "UPDATE rooms SET owner_device_id = ?, owner_name = ? WHERE id = ?",
                            [new_owner_id, new_owner_name, room_id],
                        );
                    }
                    for room_id in &evicted {
                        let _ = conn.execute("DELETE FROM rooms WHERE id = ?", [room_id]);
                    }
                });
            }

            emit_stale_member_events(&app, sweep);
            for room_id in evicted {
                crate::emit_all(&app, "room-deleted", json!({ "room_id": room_id }));
            }
        }
    });
}

pub fn start_room_ticker(app: tauri::AppHandle, state: RoomState) {
    start_empty_room_cleaner_daemon(app.clone(), state.clone());

    tauri::async_runtime::spawn(async move {
        let mut ticker = tokio::time::interval(Duration::from_secs(1));

        loop {
            ticker.tick().await;
            let mut states_to_broadcast = Vec::new();
            let mut queue_changes = Vec::new();

            if let Ok(mut rooms_map) = state.rooms.lock() {
                for (room_id, room) in rooms_map.iter_mut() {
                    if room.playback.is_playing {
                        if room.playback.started_at.is_none() {
                            if let Some(deadline) = room.playback.loading_deadline {
                                if Instant::now() >= deadline {
                                    room.playback.started_at = Some(deadline);
                                    room.playback.loading_deadline = None;
                                }
                            }
                        }
                        let cur_pos = room.playback.current_position();
                        let track_duration = room.playback.track.as_ref()
                            .and_then(|t| t.get("duration"))
                            .and_then(|d| d.as_f64());

                        if let Some(dur) = track_duration {
                            if dur > 0.0 && cur_pos >= dur {
                                if room.meta.repeat_mode == "one" {
                                    room.playback.position_seconds = 0.0;
                                    room.playback.started_at = None;
                                    room.playback.loading_deadline = Some(Instant::now() + Duration::from_secs(8));
                                } else {
                                    // Save finished track to history
                                    let finished_tid = room
                                        .playback
                                        .track
                                        .as_ref()
                                        .and_then(|t| t.get("id"))
                                        .and_then(|v| v.as_str())
                                        .unwrap_or("")
                                        .to_string();
                                    if room.playback.preloaded_from_queue {
                                        room.playback.preloaded_from_queue = false;
                                        if room.playback.queue.first().map(|q| q.track_id.as_str())
                                            == Some(finished_tid.as_str())
                                        {
                                            room.playback.queue.remove(0);
                                        }
                                    }
                                    if let Some(finished) = &room.playback.track {
                                        let entry = QueueEntry {
                                            id: finished_tid.clone(),
                                            track_id: finished_tid,
                                            position: 0,
                                            added_by: "system".to_string(),
                                            added_at: now_epoch_secs(),
                                            requester_name: finished.get("requester_name").and_then(|v| v.as_str()).unwrap_or("").to_string(),
                                            note: finished.get("note").and_then(|v| v.as_str()).unwrap_or("").to_string(),
                                            title: finished.get("title").and_then(|v| v.as_str()).unwrap_or("").to_string(),
                                            artist: finished.get("artist").and_then(|v| v.as_str()).unwrap_or("").to_string(),
                                            duration: finished.get("duration").and_then(|v| v.as_i64()).unwrap_or(0),
                                            cover_url: finished.get("cover_url").and_then(|v| v.as_str()).unwrap_or("").to_string(),
                                            file_path: finished.get("file_path").and_then(|v| v.as_str()).map(|s| s.to_string()),
                                            source_type: finished.get("source_type").and_then(|v| v.as_str()).map(|s| s.to_string()),
                                            video_id: finished.get("video_id").and_then(|v| v.as_str()).map(|s| s.to_string()),
                                        };
                                        room.playback.history.push(entry.clone());
                                        if room.playback.history.len() > 50 {
                                            room.playback.history.remove(0);
                                        }
                                        if room.meta.repeat_mode == "all" {
                                            room.playback.queue.push(entry);
                                        }
                                    }

                                    if !room.playback.queue.is_empty() {
                                        let next = room.playback.queue.remove(0);
                                        for (i, e) in room.playback.queue.iter_mut().enumerate() {
                                            e.position = i as i32;
                                        }
                                        room.playback.track = Some(RoomPlayback::track_json_from_entry(&next));
                                        room.playback.position_seconds = 0.0;
                                        room.playback.started_at = None;
                                        room.playback.loading_deadline = Some(Instant::now() + Duration::from_secs(8));

                                        queue_changes.push((room_id.clone(), room.playback.queue.clone()));
                                    } else {
                                        room.playback.track = None;
                                        room.playback.is_playing = false;
                                        room.playback.started_at = None;
                                        room.playback.loading_deadline = None;
                                        room.playback.position_seconds = 0.0;
                                        queue_changes.push((room_id.clone(), Vec::new()));
                                    }
                                }
                            }
                        }
                        states_to_broadcast.push((room_id.clone(), room.playback.clone()));
                    }
                }
            }

            if !queue_changes.is_empty() {
                with_db_conn(&app, |conn| {
                    for (room_id, queue) in &queue_changes {
                        let _ = sync_queue_to_db(conn, room_id, queue);
                    }
                });
            }

            for (room_id, queue) in queue_changes {
                emit_queue_changed(&app, &room_id, &queue);
            }

            for (room_id, playback) in states_to_broadcast {
                emit_room_state(&app, &room_id, &playback);
            }
        }
    });
}

// ── Command Handlers ────────────────────────────────────────────────────────

#[allow(clippy::too_many_arguments)]
pub(crate) async fn room_create_ctx(
    ctx: RoomCtx<'_>,
    state: &RoomState,
    name: String,
    description: Option<String>,
    visibility: Option<String>,
    password: Option<String>,
    max_members: Option<i32>,
    playback_mode: Option<String>,
    owner_device_id: Option<String>,
    owner_name: Option<String>,
    cover_url: Option<String>,
    is_pinned: Option<bool>,
    repeat_mode: Option<String>,
    sync_volume: Option<bool>,
    auto_play_queue: Option<bool>,
    request_policy: Option<String>,
    linked_playlist_id: Option<String>,
    _caller_permission: Option<String>,
) -> Result<RoomCreateResult, String> {
    let name = name.trim().to_string();
    if name.is_empty() {
        return Err("Room name cannot be empty".to_string());
    }

    let pinned = is_pinned.unwrap_or(false);
    if pinned {
        if let Some(perm) = _caller_permission.as_deref() {
            if perm != "write" {
                return Err("403: Only write-permission clients can set is_pinned".to_string());
            }
        }
    }

    let vis = visibility.unwrap_or_else(|| "public".to_string()).to_lowercase();
    let is_private = vis == "private";
    let raw_pwd_opt = if is_private {
        let raw_pwd = password.as_deref().unwrap_or("").trim().to_string();
        if raw_pwd.is_empty() {
            return Err("Password required for private rooms".to_string());
        }
        Some(raw_pwd)
    } else {
        None
    };

    let owner_id = owner_device_id.unwrap_or_else(|| "desktop".to_string());
    ensure_non_write_cannot_claim_desktop(&owner_id, _caller_permission.as_deref())?;
    if _caller_permission.as_deref().is_some_and(|p| p != "write") && owner_id.trim().is_empty() {
        return Err("403: Valid non-desktop owner_device_id is required".to_string());
    }
    let owner_display = owner_name.unwrap_or_else(|| "Owner".to_string());
    let mode = playback_mode.unwrap_or_else(|| "sync".to_string());
    let desc = description.unwrap_or_default();
    let cover = cover_url.unwrap_or_default();
    let max_m = max_members.unwrap_or(0);
    let room_id = uuid::Uuid::new_v4().to_string();
    let now = now_epoch_secs();

    let rep_mode = repeat_mode.unwrap_or_else(|| "off".to_string());
    let sync_vol = sync_volume.unwrap_or(false);
    let auto_play = auto_play_queue.unwrap_or(false);
    let req_policy = request_policy.unwrap_or_else(|| "approval".to_string());

    let member_token = uuid::Uuid::new_v4().to_string();
    let creator_token = uuid::Uuid::new_v4().to_string();
    let creator_secret_hash = Some(hash_creator_token(&creator_token));
    let pwd_hash = if let Some(raw_pwd) = raw_pwd_opt {
        let _permit = bcrypt_semaphore().acquire().await.map_err(|e| e.to_string())?;
        Some(
            tokio::task::spawn_blocking(move || {
                bcrypt::hash(&raw_pwd, bcrypt::DEFAULT_COST).map_err(|e| e.to_string())
            })
            .await
            .map_err(|e| format!("Hash task failed: {}", e))??,
        )
    } else {
        None
    };

    let meta = RoomMeta {
        id: room_id.clone(),
        name,
        description: desc,
        visibility: if is_private { "private".into() } else { "public".into() },
        password_hash: pwd_hash.clone(),
        has_password: pwd_hash.is_some(),
        owner_device_id: owner_id.clone(),
        owner_name: owner_display.clone(),
        cover_url: cover,
        max_members: max_m,
        playback_mode: mode,
        created_at: now,
        is_pinned: pinned,
        repeat_mode: rep_mode,
        sync_volume: sync_vol,
        auto_play_queue: auto_play,
        request_policy: req_policy,
        creator_device_id: owner_id.clone(),
        creator_secret_hash,
        linked_playlist_id,
    };

    let mut room_data = RoomData::new(meta.clone());
    room_data.members.insert(
        owner_id.clone(),
        RoomMember {
            device_id: owner_id,
            device_name: owner_display,
            role: "owner".to_string(),
            joined_at: now,
            last_seen_at: now,
            member_secret: member_token.clone(),
        },
    );
    room_data.empty_since = None;

    // Capacity limit: max MAX_ACTIVE_ROOMS active rooms (idle empty rooms do not count)
    {
        let mut rooms_map = state.rooms.lock().map_err(lock_err_str)?;
        if count_active_rooms(&rooms_map) >= MAX_ACTIVE_ROOMS {
            return Err(format!(
                "Room capacity limit reached (max {} active rooms)",
                MAX_ACTIVE_ROOMS
            ));
        }
        rooms_map.insert(room_id.clone(), room_data.clone());
    }

    // Persist to DB if available
    ctx.with_db(|conn| {
        let _ = conn.execute(
            "INSERT INTO rooms (id, name, description, visibility, password_hash, owner_device_id, owner_name, cover_url, max_members, playback_mode, created_at, is_pinned, repeat_mode, sync_volume, auto_play_queue, request_policy, creator_device_id, creator_secret_hash, linked_playlist_id)
             VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)",
            rusqlite::params![
                &meta.id,
                &meta.name,
                &meta.description,
                &meta.visibility,
                &meta.password_hash,
                &meta.owner_device_id,
                &meta.owner_name,
                &meta.cover_url,
                meta.max_members,
                &meta.playback_mode,
                meta.created_at,
                if meta.is_pinned { 1 } else { 0 },
                &meta.repeat_mode,
                if meta.sync_volume { 1 } else { 0 },
                if meta.auto_play_queue { 1 } else { 0 },
                &meta.request_policy,
                &meta.creator_device_id,
                &meta.creator_secret_hash,
                &meta.linked_playlist_id,
            ],
        );
    });

    ctx.emit_all(
        "room-created",
        json!({
            "room_id": room_id,
            "meta": room_data.meta,
        }),
    );

    ctx.emit_all( "room-state", json!({
        "room_id": room_id,
        "track": null,
        "position_seconds": 0.0,
        "is_playing": false,
        "volume": 80.0,
        "queue": [],
    }));

    Ok(RoomCreateResult {
        room: room_data.clone(),
        role: "owner".to_string(),
        member_token: member_token.clone(),
        memberToken: member_token,
        creator_token: creator_token.clone(),
        creatorToken: creator_token,
        room_id: room_id.clone(),
        roomId: room_id,
        meta: room_data.meta,
        members: room_data.members,
        playback: room_data.playback,
        requests: room_data.requests,
        reports: room_data.reports,
    })
}


#[allow(clippy::too_many_arguments)]
#[tauri::command]
pub async fn room_create(

    app: tauri::AppHandle,
    state: tauri::State<'_, RoomState>,
    name: String,
    description: Option<String>,
    visibility: Option<String>,
    password: Option<String>,
    max_members: Option<i32>,
    playback_mode: Option<String>,
    owner_device_id: Option<String>,
    owner_name: Option<String>,
    cover_url: Option<String>,
    is_pinned: Option<bool>,
    repeat_mode: Option<String>,
    sync_volume: Option<bool>,
    auto_play_queue: Option<bool>,
    request_policy: Option<String>,
    linked_playlist_id: Option<String>,
    _caller_permission: Option<String>,

) -> Result<RoomCreateResult, String> {
    room_create_ctx(RoomCtx::App(&app), &state, name, description, visibility, password, max_members, playback_mode, owner_device_id, owner_name, cover_url, is_pinned, repeat_mode, sync_volume, auto_play_queue, request_policy, linked_playlist_id, _caller_permission).await
}
#[allow(clippy::too_many_arguments)]
pub(crate) async fn room_update_ctx(
    ctx: RoomCtx<'_>,
    state: &RoomState,
    room_id: String,
    name: Option<String>,
    description: Option<String>,
    visibility: Option<String>,
    password: Option<String>,
    max_members: Option<i32>,
    playback_mode: Option<String>,
    cover_url: Option<String>,
    device_id: Option<String>,
    member_token: Option<String>,
    is_pinned: Option<bool>,
    repeat_mode: Option<String>,
    sync_volume: Option<bool>,
    auto_play_queue: Option<bool>,
    request_policy: Option<String>,
    linked_playlist_id: Option<String>,
    _caller_permission: Option<String>,
) -> Result<RoomMeta, String> {
    let dev_id = device_id.as_deref().unwrap_or("desktop");
    let current_is_private = {
        let rooms_map = state.rooms.lock().map_err(lock_err_str)?;
        let room = rooms_map.get(&room_id).ok_or_else(|| "Room not found".to_string())?;
        verify_member_token(room, dev_id, member_token.as_deref(), _caller_permission.as_deref())?;
        check_room_action_with_caller(room, Some(dev_id), "admin", _caller_permission.as_deref())?;
        if let Some(new_pinned) = is_pinned {
            if new_pinned != room.meta.is_pinned {
                if let Some(perm) = _caller_permission.as_deref() {
                    if perm != "write" {
                        return Err("403: Only write-permission clients can set is_pinned".to_string());
                    }
                }
            }
        }
        room.meta.visibility == "private"
    };

    let target_is_private = visibility
        .as_deref()
        .map(|v| v.eq_ignore_ascii_case("private"))
        .unwrap_or(current_is_private);

    let hashed_private_pwd = if target_is_private {
        if let Some(raw_p) = password.as_deref().map(str::trim).filter(|s| !s.is_empty()).map(String::from) {
            let _permit = bcrypt_semaphore().acquire().await.map_err(|e| e.to_string())?;
            Some(
                tokio::task::spawn_blocking(move || bcrypt::hash(&raw_p, bcrypt::DEFAULT_COST).map_err(|e| e.to_string()))
                    .await
                    .map_err(|e| format!("Hash task failed: {}", e))??,
            )
        } else {
            None
        }
    } else {
        None
    };

    let (meta, playback_clone, q_clone, auto_started) = {
        let mut rooms_map = state.rooms.lock().map_err(lock_err_str)?;
        let room = rooms_map.get_mut(&room_id).ok_or_else(|| "Room not found".to_string())?;
        verify_member_token(room, dev_id, member_token.as_deref(), _caller_permission.as_deref())?;
        check_room_action_with_caller(room, Some(dev_id), "admin", _caller_permission.as_deref())?;

        if let Some(n) = name {
            let n = n.trim().to_string();
            if !n.is_empty() {
                room.meta.name = n;
            }
        }
        if let Some(d) = description {
            room.meta.description = d.trim().to_string();
        }
        if let Some(v) = visibility {
            let v_low = v.to_lowercase();
            if v_low == "private" {
                if !room.meta.has_password && hashed_private_pwd.is_none() {
                    return Err("Password required when setting room to private".to_string());
                }
                room.meta.visibility = "private".into();
                if let Some(hash) = hashed_private_pwd {
                    room.meta.password_hash = Some(hash);
                    room.meta.has_password = true;
                }
            } else {
                room.meta.visibility = "public".into();
                room.meta.password_hash = None;
                room.meta.has_password = false;
            }
        } else if let Some(hash) = hashed_private_pwd {
            room.meta.password_hash = Some(hash);
            room.meta.has_password = true;
        }
        if let Some(m) = max_members {
            room.meta.max_members = m;
        }
        if let Some(p) = playback_mode {
            room.meta.playback_mode = p;
        }
        if let Some(c) = cover_url {
            room.meta.cover_url = c;
        }

        if let Some(new_pinned) = is_pinned {
            if new_pinned != room.meta.is_pinned {
                if let Some(perm) = _caller_permission.as_deref() {
                    if perm != "write" {
                        return Err("403: Only write-permission clients can set is_pinned".to_string());
                    }
                }
                room.meta.is_pinned = new_pinned;
            }
        }
        if let Some(rep) = repeat_mode {
            let rep_low = rep.to_lowercase();
            if rep_low == "off" || rep_low == "all" || rep_low == "one" {
                room.meta.repeat_mode = rep_low;
            }
        }
        if let Some(sv) = sync_volume {
            room.meta.sync_volume = sv;
        }
        let mut auto_started = false;
        if let Some(apq) = auto_play_queue {
            room.meta.auto_play_queue = apq;
            if apq {
                auto_started = maybe_auto_play_from_queue(room);
            }
        }
        if let Some(rp) = request_policy {
            let rp_low = rp.to_lowercase();
            if rp_low == "approval" || rp_low == "auto" || rp_low == "off" {
                room.meta.request_policy = rp_low;
            }
        }
        if let Some(lp) = linked_playlist_id {
            room.meta.linked_playlist_id = Some(lp);
        }

        (room.meta.clone(), room.playback.clone(), room.playback.queue.clone(), auto_started)
    };

    ctx.with_db(|conn| {
        let _ = conn.execute(
            "UPDATE rooms SET name = ?, description = ?, visibility = ?, password_hash = ?, cover_url = ?, max_members = ?, playback_mode = ?, is_pinned = ?, repeat_mode = ?, sync_volume = ?, auto_play_queue = ?, request_policy = ?, linked_playlist_id = ?
             WHERE id = ?",
            (
                &meta.name,
                &meta.description,
                &meta.visibility,
                &meta.password_hash,
                &meta.cover_url,
                meta.max_members,
                &meta.playback_mode,
                if meta.is_pinned { 1 } else { 0 },
                &meta.repeat_mode,
                if meta.sync_volume { 1 } else { 0 },
                if meta.auto_play_queue { 1 } else { 0 },
                &meta.request_policy,
                &meta.linked_playlist_id,
                &meta.id,
            ),
        );
        if auto_started {
            let _ = sync_queue_to_db(conn, &room_id, &q_clone);
        }
    });

    emit_room_state_ctx(ctx, &room_id, &playback_clone);
    if auto_started {
        emit_queue_changed_ctx(ctx, &room_id, &q_clone);
    }
    emit_meta_changed_ctx(ctx, &room_id, &meta);
    Ok(meta)
}


#[allow(clippy::too_many_arguments)]
#[tauri::command]
pub async fn room_update(

    app: tauri::AppHandle,
    state: tauri::State<'_, RoomState>,
    room_id: String,
    name: Option<String>,
    description: Option<String>,
    visibility: Option<String>,
    password: Option<String>,
    max_members: Option<i32>,
    playback_mode: Option<String>,
    cover_url: Option<String>,
    device_id: Option<String>,
    member_token: Option<String>,
    is_pinned: Option<bool>,
    repeat_mode: Option<String>,
    sync_volume: Option<bool>,
    auto_play_queue: Option<bool>,
    request_policy: Option<String>,
    linked_playlist_id: Option<String>,
    _caller_permission: Option<String>,

) -> Result<RoomMeta, String> {
    room_update_ctx(RoomCtx::App(&app), &state, room_id, name, description, visibility, password, max_members, playback_mode, cover_url, device_id, member_token, is_pinned, repeat_mode, sync_volume, auto_play_queue, request_policy, linked_playlist_id, _caller_permission).await
}
#[allow(clippy::too_many_arguments)]
pub(crate) async fn room_delete_ctx(
    ctx: RoomCtx<'_>,
    state: &RoomState,
    room_id: String,
    device_id: Option<String>,
    member_token: Option<String>,
    _caller_permission: Option<String>,
    reason: Option<String>,
    admin_bypass: Option<bool>,
) -> Result<serde_json::Value, String> {
    let dev_id = device_id.as_deref().unwrap_or("desktop");
    let admin_override = is_admin_caller(_caller_permission.as_deref(), admin_bypass);
    let clean_reason = reason
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(String::from);

    let dissolved_by_admin = {
        let mut rooms_map = state.rooms.lock().map_err(lock_err_str)?;
        let room = rooms_map.get(&room_id).ok_or_else(|| "Room not found".to_string())?;

        let is_owner = dev_id == room.meta.owner_device_id
            || room
                .members
                .get(dev_id)
                .is_some_and(|m| m.role == "owner");

        let mod_dissolve = if admin_override && room.meta.is_pinned {
            false
        } else if admin_override && !room.meta.is_pinned && !is_owner {
            if !room.members.contains_key(dev_id) {
                return Err(
                    "403: Admin must join the room to verify content before dissolving it"
                        .to_string(),
                );
            }
            verify_member_token(
                room,
                dev_id,
                member_token.as_deref(),
                _caller_permission.as_deref(),
            )?;
            true
        } else {
            verify_member_token(
                room,
                dev_id,
                member_token.as_deref(),
                _caller_permission.as_deref(),
            )?;
            check_room_action_with_caller(
                room,
                Some(dev_id),
                "admin",
                _caller_permission.as_deref(),
            )?;
            if room.meta.is_pinned {
                if let Some(perm) = _caller_permission.as_deref() {
                    if perm != "write" {
                        return Err(
                            "403: Only write-permission clients can delete pinned rooms"
                                .to_string(),
                        );
                    }
                }
            }
            false
        };

        rooms_map.remove(&room_id);
        mod_dissolve
    };

    ctx.with_db(|conn| {
        let _ = conn.execute("DELETE FROM rooms WHERE id = ?", [&room_id]);
    });

    ctx.emit_all(
        "room-deleted",
        json!({
            "room_id": room_id,
            "dissolved_by_admin": dissolved_by_admin,
            "reason": clean_reason,
        }),
    );
    Ok(json!({
        "ok": true,
        "dissolved_by_admin": dissolved_by_admin,
        "reason": clean_reason,
    }))
}


#[tauri::command]
#[allow(clippy::too_many_arguments)]
pub async fn room_delete(

    app: tauri::AppHandle,
    state: tauri::State<'_, RoomState>,
    room_id: String,
    device_id: Option<String>,
    member_token: Option<String>,
    _caller_permission: Option<String>,
    reason: Option<String>,
    admin_bypass: Option<bool>,

) -> Result<serde_json::Value, String> {
    room_delete_ctx(RoomCtx::App(&app), &state, room_id, device_id, member_token, _caller_permission, reason, admin_bypass).await
}
pub(crate) fn room_list_from_state(
    state: &RoomState,
    _device_id: Option<String>,
) -> Result<Vec<RoomListEntry>, String> {
    let rooms_map = state.rooms.lock().map_err(lock_err_str)?;
    let mut list: Vec<RoomListEntry> = rooms_map
        .values()
        .map(|r| {
            let current_track = r.playback.track.as_ref();
            RoomListEntry {
                meta: r.meta.clone(),
                member_count: r.members.len(),
                report_count: r.reports.len(),
                reports: r.reports.clone(),
                is_playing: r.playback.is_playing,
                current_track_id: current_track
                    .and_then(|t| t.get("id"))
                    .and_then(|v| v.as_str())
                    .filter(|s| !s.is_empty())
                    .map(str::to_owned),
                current_track_title: current_track
                    .and_then(|t| t.get("title"))
                    .and_then(|v| v.as_str())
                    .filter(|s| !s.is_empty())
                    .map(str::to_owned),
                current_track_artist: current_track
                    .and_then(|t| t.get("artist"))
                    .and_then(|v| v.as_str())
                    .filter(|s| !s.is_empty())
                    .map(str::to_owned),
            }
        })
        .collect();
    list.sort_by(|a, b| {
        b.meta
            .is_pinned
            .cmp(&a.meta.is_pinned)
            .then_with(|| b.meta.created_at.cmp(&a.meta.created_at))
    });
    Ok(list)
}


#[tauri::command]
pub fn room_list(

    state: tauri::State<'_, RoomState>,
    _device_id: Option<String>,

) -> Result<Vec<RoomListEntry>, String> {
    room_list_from_state(&state, _device_id)
}
pub(crate) fn room_get_from_state(
    state: &RoomState,
    room_id: String,
) -> Result<RoomData, String> {
    let rooms_map = state.rooms.lock().map_err(lock_err_str)?;
    let room = rooms_map.get(&room_id).ok_or_else(|| "Room not found".to_string())?;
    let mut snapshot = room.clone();
    // Snapshot the live interpolated position so clients (especially those calling
    // reconcileActiveRoom after visibilitychange) get the accurate playback position
    // rather than the stale base offset (started_at is #[serde(skip)] so it cannot
    // be inferred from the serialized struct alone).
    snapshot.playback.position_seconds = room.playback.current_position();
    Ok(snapshot)
}

pub(crate) fn room_get_by_name_from_state(
    state: &RoomState,
    room_name: &str,
) -> Result<RoomData, String> {
    let needle = room_name.trim().to_lowercase();
    if needle.is_empty() {
        return Err("Room not found".to_string());
    }
    let rooms_map = state.rooms.lock().map_err(lock_err_str)?;
    let exact_match = rooms_map
        .values()
        .find(|r| r.meta.name.trim().to_lowercase() == needle);
    let room = if let Some(r) = exact_match {
        r
    } else {
        let mut partial: Vec<&RoomData> = rooms_map
            .values()
            .filter(|r| r.meta.name.to_lowercase().contains(&needle))
            .collect();
        if partial.len() == 1 {
            partial.pop().unwrap()
        } else {
            return Err("Room not found".to_string());
        }
    };
    let mut snapshot = room.clone();
    snapshot.playback.position_seconds = room.playback.current_position();
    Ok(snapshot)
}


#[tauri::command]
pub fn room_get(

    state: tauri::State<'_, RoomState>,
    room_id: String,

) -> Result<RoomData, String> {
    room_get_from_state(&state, room_id)
}
#[allow(clippy::too_many_arguments)]
pub(crate) async fn room_join_ctx(
    ctx: RoomCtx<'_>,
    state: &RoomState,
    room_id: String,
    password: Option<String>,
    device_name: Option<String>,
    device_id: Option<String>,
    client_ip: Option<String>,
    creator_token: Option<String>,
    admin_bypass: Option<bool>,
    _caller_permission: Option<String>,
) -> Result<serde_json::Value, String> {
    let dev_id = device_id.unwrap_or_else(|| format!("device-{}", uuid::Uuid::new_v4()));
    let admin_override = is_admin_caller(_caller_permission.as_deref(), admin_bypass);
    ensure_non_write_cannot_claim_desktop(&dev_id, _caller_permission.as_deref())?;

    // 1. Rate Limiting check (bypassed for verified admin callers)
    if !admin_override {
        if let Err(retry_after) = state.check_join_rate_limit(client_ip.as_deref(), &dev_id) {
            return Err(format!(
                "429: Too many join attempts. Please try again after {}s",
                retry_after.as_secs()
            ));
        }
    }

    // 2. Read room auth metadata in a short lock (NO bcrypt inside state.rooms.lock()!)
    let (vis_snap, pwd_hash_snap, creator_hash_snap) = {
        let rooms_map = state.rooms.lock().map_err(lock_err_str)?;
        let room = rooms_map.get(&room_id).ok_or_else(|| "Room not found".to_string())?;

        if !admin_override
            && room.meta.max_members > 0
            && room.members.len() >= room.meta.max_members as usize
            && !room.members.contains_key(&dev_id)
        {
            return Err("Room capacity reached (room is full)".to_string());
        }

        (
            room.meta.visibility.clone(),
            room.meta.password_hash.clone(),
            room.meta.creator_secret_hash.clone(),
        )
    };

    let pwd_to_verify = if vis_snap == "private" && !admin_override {
        if let Some(hash) = pwd_hash_snap {
            if consume_verified_room_action_join_ticket(&room_id, &dev_id) {
                None
            } else {
                let pwd = password.as_deref().unwrap_or("").trim().to_string();
                if pwd.is_empty() {
                    return Err("403: Password required".to_string());
                }
                Some((pwd, hash))
            }
        } else {
            None
        }
    } else {
        None
    };

    if pwd_to_verify.is_some() {
        if let Err(retry_after) = state.check_room_pw_fail_limit(&room_id) {
            return Err(format!(
                "429: Too many failed password attempts. Please try again after {}s",
                retry_after.as_secs()
            ));
        }
    }

    let creator_to_verify = creator_token
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .and_then(|ct| creator_hash_snap.map(|h| (ct.to_string(), h)));

    let creator_needs_bcrypt = creator_to_verify
        .as_ref()
        .is_some_and(|(_, hash)| !hash.starts_with("sha256:"));

    let (pwd_valid, is_creator) = if pwd_to_verify.is_some() || creator_needs_bcrypt {
        let _permit = bcrypt_semaphore().acquire().await.map_err(|e| e.to_string())?;
        tokio::task::spawn_blocking(move || {
            let p_ok = match pwd_to_verify {
                Some((pwd, hash)) => bcrypt::verify(&pwd, &hash).unwrap_or(false),
                None => true,
            };
            let c_ok = if p_ok {
                match creator_to_verify {
                    Some((ct, hash)) => verify_creator_token(&ct, &hash),
                    None => false,
                }
            } else {
                false
            };
            (p_ok, c_ok)
        })
        .await
        .map_err(|e| format!("Verify task failed: {}", e))?
    } else {
        let c_ok = match creator_to_verify {
            Some((ct, hash)) => verify_creator_token(&ct, &hash),
            None => false,
        };
        (true, c_ok)
    };

    if !pwd_valid {
        state.record_room_pw_failure(&room_id);
        return Err("403: Wrong password".to_string());
    }

    let dev_name = device_name.unwrap_or_else(|| "Guest".to_string());
    let now = now_epoch_secs();
    let member_token = uuid::Uuid::new_v4().to_string();

    let (role, room_clone, creator_restored) = {
        let mut rooms_map = state.rooms.lock().map_err(lock_err_str)?;
        let room = rooms_map.get_mut(&room_id).ok_or_else(|| "Room not found".to_string())?;

        if !admin_override
            && room.meta.max_members > 0
            && room.members.len() >= room.meta.max_members as usize
            && !room.members.contains_key(&dev_id)
        {
            return Err("Room capacity reached (room is full)".to_string());
        }

        if !is_creator && !admin_override && dev_id == room.meta.owner_device_id {
            return Err("403: creator_token required to reclaim room owner identity".to_string());
        }

        let mut restored = false;
        if is_creator
            && !room.meta.is_pinned
            && dev_id == room.meta.creator_device_id
            && room.meta.owner_device_id != dev_id
        {
            let old_owner_id = room.meta.owner_device_id.clone();
            if let Some(old_owner) = room.members.get_mut(&old_owner_id) {
                old_owner.role = "dj".to_string();
            }
            room.meta.owner_device_id = dev_id.clone();
            room.meta.owner_name = dev_name.clone();
            restored = true;
        }

        let role = if is_creator
            || (admin_override && (dev_id == room.meta.owner_device_id || room.meta.is_pinned))
        {
            "owner".to_string()
        } else {
            "listener".to_string()
        };

        let member = RoomMember {
            device_id: dev_id.clone(),
            device_name: dev_name.clone(),
            role: role.clone(),
            joined_at: now,
            last_seen_at: now,
            member_secret: member_token.clone(),
        };

        room.members.insert(dev_id.clone(), member);
        room.empty_since = None;

        let mut room_snap = room.clone();
        // Snapshot the live interpolated position so the joining client receives the
        // accurate current playback position (started_at is #[serde(skip)]).
        room_snap.playback.position_seconds = room.playback.current_position();
        (role, room_snap, restored)
    };

    if creator_restored {
        ctx.with_db(|conn| {
            let _ = conn.execute(
                "UPDATE rooms SET owner_device_id = ?, owner_name = ? WHERE id = ?",
                [&dev_id, &dev_name, &room_id],
            );
        });

        ctx.emit_all(
            "room-owner-changed",
            json!({
                "room_id": room_id,
                "new_owner_device_id": dev_id,
                "new_owner_name": dev_name,
                "reason": "creator_returned",
            }),
        );
    }

    // Broadcast member joined
    ctx.emit_all(
        "room-member-joined",
        json!({
            "room_id": room_id,
            "device_id": dev_id,
            "device_name": dev_name,
            "role": role,
        }),
    );

    Ok(json!({
        "role": role,
        "room": room_clone,
        "member_token": member_token,
        "memberToken": member_token,
    }))
}


#[tauri::command]
#[allow(clippy::too_many_arguments)]
pub async fn room_join(

    app: tauri::AppHandle,
    state: tauri::State<'_, RoomState>,
    room_id: String,
    password: Option<String>,
    device_name: Option<String>,
    device_id: Option<String>,
    client_ip: Option<String>,
    creator_token: Option<String>,
    admin_bypass: Option<bool>,
    _caller_permission: Option<String>,

) -> Result<serde_json::Value, String> {
    room_join_ctx(RoomCtx::App(&app), &state, room_id, password, device_name, device_id, client_ip, creator_token, admin_bypass, _caller_permission).await
}
pub(crate) async fn room_leave_ctx(
    ctx: RoomCtx<'_>,
    state: &RoomState,
    room_id: String,
    device_id: Option<String>,
    member_token: Option<String>,
    _caller_permission: Option<String>,
) -> Result<serde_json::Value, String> {
    let dev_id = device_id.unwrap_or_else(|| "desktop".to_string());
    ensure_non_write_cannot_claim_desktop(&dev_id, _caller_permission.as_deref())?;

    let (updated_owner, paused_empty_state) = {
        let mut rooms_map = state.rooms.lock().map_err(lock_err_str)?;
        let room = rooms_map.get_mut(&room_id).ok_or_else(|| "Room not found".to_string())?;

        verify_member_token(room, &dev_id, member_token.as_deref(), _caller_permission.as_deref())?;

        let is_owner = dev_id == room.meta.owner_device_id;
        room.members.remove(&dev_id);

        if is_owner {
            handle_owner_leave_ctx(ctx, room, None, &dev_id);
        } else if room.members.is_empty() {
            room.empty_since = Some(Instant::now());
        }

        let new_owner = if is_owner && !room.meta.is_pinned && room.meta.owner_device_id != dev_id {
            Some((room.meta.owner_device_id.clone(), room.meta.owner_name.clone()))
        } else {
            None
        };
        let paused_pb = if room.members.is_empty() && pause_empty_room(room) {
            Some(room.playback.clone())
        } else {
            None
        };
        (new_owner, paused_pb)
    };

    if let Some((new_owner_id, new_owner_name)) = updated_owner {
        with_db_conn_ctx(ctx, |conn| {
            let _ = conn.execute(
                "UPDATE rooms SET owner_device_id = ?, owner_name = ? WHERE id = ?",
                [&new_owner_id, &new_owner_name, &room_id],
            );
        });
    }

    ctx.emit_all(
        "room-member-left",
        json!({
            "room_id": room_id,
            "device_id": dev_id,
        }),
    );

    if let Some(pb) = paused_empty_state {
        emit_room_state_ctx(ctx, &room_id, &pb);
    }

    Ok(json!({ "ok": true }))
}


#[tauri::command]
pub async fn room_leave(

    app: tauri::AppHandle,
    state: tauri::State<'_, RoomState>,
    room_id: String,
    device_id: Option<String>,
    member_token: Option<String>,
    _caller_permission: Option<String>,

) -> Result<serde_json::Value, String> {
    room_leave_ctx(RoomCtx::App(&app), &state, room_id, device_id, member_token, _caller_permission).await
}
pub(crate) async fn room_kick_ctx(
    ctx: RoomCtx<'_>,
    state: &RoomState,
    room_id: String,
    target_device_id: String,
    device_id: Option<String>,
    member_token: Option<String>,
    _caller_permission: Option<String>,
) -> Result<serde_json::Value, String> {
    let mut rooms_map = state.rooms.lock().map_err(lock_err_str)?;
    let room = rooms_map.get_mut(&room_id).ok_or_else(|| "Room not found".to_string())?;

    let dev_id = device_id.as_deref().unwrap_or("desktop");
    verify_member_token(room, dev_id, member_token.as_deref(), _caller_permission.as_deref())?;
    check_room_action_with_caller(room, Some(dev_id), "admin", _caller_permission.as_deref())?;

    if target_device_id.trim() == dev_id.trim() {
        return Err("Cannot kick yourself; use room_leave instead".to_string());
    }

    room.members.remove(&target_device_id);

    if room.members.is_empty() {
        room.empty_since = Some(Instant::now());
    }
    let paused_empty = room.members.is_empty() && pause_empty_room(room);

    ctx.emit_all(
        "room-member-left",
        json!({
            "room_id": room_id,
            "device_id": target_device_id,
        }),
    );

    if paused_empty {
        emit_room_state_ctx(ctx, &room_id, &room.playback);
    }

    Ok(json!({ "ok": true }))
}


#[tauri::command]
pub async fn room_kick(

    app: tauri::AppHandle,
    state: tauri::State<'_, RoomState>,
    room_id: String,
    target_device_id: String,
    device_id: Option<String>,
    member_token: Option<String>,
    _caller_permission: Option<String>,

) -> Result<serde_json::Value, String> {
    room_kick_ctx(RoomCtx::App(&app), &state, room_id, target_device_id, device_id, member_token, _caller_permission).await
}
#[allow(clippy::too_many_arguments)]
pub(crate) async fn room_set_role_ctx(
    ctx: RoomCtx<'_>,
    state: &RoomState,
    room_id: String,
    target_device_id: String,
    role: String,
    device_id: Option<String>,
    member_token: Option<String>,
    _caller_permission: Option<String>,
) -> Result<serde_json::Value, String> {
    let role = role.to_lowercase();
    if role != "dj" && role != "listener" {
        return Err("Invalid role. Role can only be changed to 'dj' or 'listener'. Use room_transfer_ownership to transfer owner.".to_string());
    }

    let mut rooms_map = state.rooms.lock().map_err(lock_err_str)?;
    let room = rooms_map.get_mut(&room_id).ok_or_else(|| "Room not found".to_string())?;

    let dev_id = device_id.as_deref().unwrap_or("desktop");
    verify_member_token(room, dev_id, member_token.as_deref(), _caller_permission.as_deref())?;
    check_room_action_with_caller(room, Some(dev_id), "admin", _caller_permission.as_deref())?;

    if let Some(m) = room.members.get_mut(&target_device_id) {
        m.role = role.clone();
        ctx.emit_all(
            "room-member-joined",
            json!({
                "room_id": room_id,
                "device_id": target_device_id,
                "device_name": m.device_name,
                "role": role,
            }),
        );
        Ok(json!({ "ok": true }))
    } else {
        Err("Target member not in room".to_string())
    }
}


#[tauri::command]
#[allow(clippy::too_many_arguments)]
pub async fn room_set_role(

    app: tauri::AppHandle,
    state: tauri::State<'_, RoomState>,
    room_id: String,
    target_device_id: String,
    role: String,
    device_id: Option<String>,
    member_token: Option<String>,
    _caller_permission: Option<String>,

) -> Result<serde_json::Value, String> {
    room_set_role_ctx(RoomCtx::App(&app), &state, room_id, target_device_id, role, device_id, member_token, _caller_permission).await
}
pub(crate) async fn room_play_ctx(
    ctx: RoomCtx<'_>,
    state: &RoomState,
    room_id: String,
    device_id: Option<String>,
    member_token: Option<String>,
    _caller_permission: Option<String>,
) -> Result<serde_json::Value, String> {
    let (q_clone, pb_clone, queue_dirty) = {
        let mut rooms_map = state.rooms.lock().map_err(lock_err_str)?;
        let room = rooms_map.get_mut(&room_id).ok_or_else(|| "Room not found".to_string())?;

        let dev_id = device_id.as_deref().unwrap_or("desktop");
        verify_member_token(room, dev_id, member_token.as_deref(), _caller_permission.as_deref())?;
        check_room_action_with_caller(room, Some(dev_id), "playback", _caller_permission.as_deref())?;

        let mut dirty = false;
        if !room.playback.is_playing {
            if room.playback.track.is_none() && !room.playback.queue.is_empty() {
                let next = room.playback.queue.remove(0);
                for (i, e) in room.playback.queue.iter_mut().enumerate() {
                    e.position = i as i32;
                }
                dirty = true;
                room.playback.track = Some(RoomPlayback::track_json_from_entry(&next));
                room.playback.position_seconds = 0.0;
                room.playback.preloaded_from_queue = false;
            } else if room.playback.preloaded_from_queue {
                room.playback.preloaded_from_queue = false;
                let active_id = room
                    .playback
                    .track
                    .as_ref()
                    .and_then(|t| t.get("id"))
                    .and_then(|v| v.as_str())
                    .map(String::from);
                if active_id.is_some()
                    && active_id.as_deref() == room.playback.queue.first().map(|q| q.track_id.as_str())
                {
                    room.playback.queue.remove(0);
                    for (i, e) in room.playback.queue.iter_mut().enumerate() {
                        e.position = i as i32;
                    }
                    dirty = true;
                }
            }
            room.playback.preloaded_from_queue = false;
            room.playback.is_playing = true;
            if room.playback.position_seconds < 0.5 {
                room.playback.started_at = None;
                room.playback.loading_deadline = Some(Instant::now() + Duration::from_secs(8));
            } else {
                room.playback.started_at = Some(Instant::now());
                room.playback.loading_deadline = None;
            }
        }

        (room.playback.queue.clone(), room.playback.clone(), dirty)
    };

    if queue_dirty {
        with_db_conn_ctx(ctx, |conn| {
            let _ = sync_queue_to_db(conn, &room_id, &q_clone);
        });
    }

    emit_room_state_ctx(ctx, &room_id, &pb_clone);
    emit_queue_changed_ctx(ctx, &room_id, &q_clone);
    Ok(json!({ "ok": true }))
}


#[tauri::command]
pub async fn room_play(

    app: tauri::AppHandle,
    state: tauri::State<'_, RoomState>,
    room_id: String,
    device_id: Option<String>,
    member_token: Option<String>,
    _caller_permission: Option<String>,

) -> Result<serde_json::Value, String> {
    room_play_ctx(RoomCtx::App(&app), &state, room_id, device_id, member_token, _caller_permission).await
}
pub(crate) async fn room_pause_ctx(
    ctx: RoomCtx<'_>,
    state: &RoomState,
    room_id: String,
    device_id: Option<String>,
    member_token: Option<String>,
    _caller_permission: Option<String>,
) -> Result<serde_json::Value, String> {
    let mut rooms_map = state.rooms.lock().map_err(lock_err_str)?;
    let room = rooms_map.get_mut(&room_id).ok_or_else(|| "Room not found".to_string())?;

    let dev_id = device_id.as_deref().unwrap_or("desktop");
    verify_member_token(room, dev_id, member_token.as_deref(), _caller_permission.as_deref())?;
    check_room_action_with_caller(room, Some(dev_id), "playback", _caller_permission.as_deref())?;

    if room.playback.is_playing {
        let cur = room.playback.current_position();
        room.playback.position_seconds = cur;
        room.playback.is_playing = false;
        room.playback.started_at = None;
        room.playback.loading_deadline = None;
    }

    emit_room_state_ctx(ctx, &room_id, &room.playback);
    Ok(json!({ "ok": true }))
}


#[tauri::command]
pub async fn room_pause(

    app: tauri::AppHandle,
    state: tauri::State<'_, RoomState>,
    room_id: String,
    device_id: Option<String>,
    member_token: Option<String>,
    _caller_permission: Option<String>,

) -> Result<serde_json::Value, String> {
    room_pause_ctx(RoomCtx::App(&app), &state, room_id, device_id, member_token, _caller_permission).await
}
pub(crate) async fn room_skip_ctx(
    ctx: RoomCtx<'_>,
    state: &RoomState,
    room_id: String,
    device_id: Option<String>,
    member_token: Option<String>,
    _caller_permission: Option<String>,
) -> Result<serde_json::Value, String> {
    let (q_clone, pb_clone) = {
        let mut rooms_map = state.rooms.lock().map_err(lock_err_str)?;
        let room = rooms_map.get_mut(&room_id).ok_or_else(|| "Room not found".to_string())?;

        let dev_id = device_id.as_deref().unwrap_or("desktop");
        verify_member_token(room, dev_id, member_token.as_deref(), _caller_permission.as_deref())?;
        check_room_action_with_caller(room, Some(dev_id), "playback", _caller_permission.as_deref())?;

        room.advance_to_next_track(None);
        (room.playback.queue.clone(), room.playback.clone())
    };

    with_db_conn_ctx(ctx, |conn| {
        let _ = sync_queue_to_db(conn, &room_id, &q_clone);
    });

    emit_room_state_ctx(ctx, &room_id, &pb_clone);
    emit_queue_changed_ctx(ctx, &room_id, &q_clone);
    Ok(json!({ "ok": true }))
}


#[tauri::command]
pub async fn room_skip(

    app: tauri::AppHandle,
    state: tauri::State<'_, RoomState>,
    room_id: String,
    device_id: Option<String>,
    member_token: Option<String>,
    _caller_permission: Option<String>,

) -> Result<serde_json::Value, String> {
    room_skip_ctx(RoomCtx::App(&app), &state, room_id, device_id, member_token, _caller_permission).await
}
pub(crate) async fn room_previous_ctx(
    ctx: RoomCtx<'_>,
    state: &RoomState,
    room_id: String,
    device_id: Option<String>,
    member_token: Option<String>,
    _caller_permission: Option<String>,
) -> Result<serde_json::Value, String> {
    let (q_clone, pb_clone) = {
        let mut rooms_map = state.rooms.lock().map_err(lock_err_str)?;
        let room = rooms_map.get_mut(&room_id).ok_or_else(|| "Room not found".to_string())?;

        let dev_id = device_id.as_deref().unwrap_or("desktop");
        verify_member_token(room, dev_id, member_token.as_deref(), _caller_permission.as_deref())?;
        check_room_action_with_caller(room, Some(dev_id), "playback", _caller_permission.as_deref())?;

        room.step_previous_track(None);
        (room.playback.queue.clone(), room.playback.clone())
    };

    with_db_conn_ctx(ctx, |conn| {
        let _ = sync_queue_to_db(conn, &room_id, &q_clone);
    });

    emit_room_state_ctx(ctx, &room_id, &pb_clone);
    emit_queue_changed_ctx(ctx, &room_id, &q_clone);
    Ok(json!({ "ok": true }))
}


#[tauri::command]
pub async fn room_previous(

    app: tauri::AppHandle,
    state: tauri::State<'_, RoomState>,
    room_id: String,
    device_id: Option<String>,
    member_token: Option<String>,
    _caller_permission: Option<String>,

) -> Result<serde_json::Value, String> {
    room_previous_ctx(RoomCtx::App(&app), &state, room_id, device_id, member_token, _caller_permission).await
}
pub(crate) async fn room_seek_ctx(
    ctx: RoomCtx<'_>,
    state: &RoomState,
    room_id: String,
    seconds: f64,
    device_id: Option<String>,
    member_token: Option<String>,
    _caller_permission: Option<String>,
) -> Result<serde_json::Value, String> {
    let mut rooms_map = state.rooms.lock().map_err(lock_err_str)?;
    let room = rooms_map.get_mut(&room_id).ok_or_else(|| "Room not found".to_string())?;

    let dev_id = device_id.as_deref().unwrap_or("desktop");
    verify_member_token(room, dev_id, member_token.as_deref(), _caller_permission.as_deref())?;
    check_room_action_with_caller(room, Some(dev_id), "playback", _caller_permission.as_deref())?;

    if !seconds.is_finite() {
        return Err("Invalid seek position".to_string());
    }
    let track_dur = room
        .playback
        .track
        .as_ref()
        .and_then(|t| t.get("duration"))
        .and_then(|d| d.as_f64())
        .filter(|d| d.is_finite() && *d > 0.0);
    let clamped = match track_dur {
        Some(dur) => seconds.clamp(0.0, dur),
        None => seconds.max(0.0),
    };
    room.playback.position_seconds = clamped;
    room.playback.loading_deadline = None;
    if room.playback.is_playing {
        room.playback.started_at = Some(Instant::now());
    }

    emit_room_state_ctx(ctx, &room_id, &room.playback);
    Ok(json!({ "ok": true }))
}


#[tauri::command]
pub async fn room_seek(

    app: tauri::AppHandle,
    state: tauri::State<'_, RoomState>,
    room_id: String,
    seconds: f64,
    device_id: Option<String>,
    member_token: Option<String>,
    _caller_permission: Option<String>,

) -> Result<serde_json::Value, String> {
    room_seek_ctx(RoomCtx::App(&app), &state, room_id, seconds, device_id, member_token, _caller_permission).await
}
pub(crate) async fn room_playback_ready_ctx(
    ctx: RoomCtx<'_>,
    state: &RoomState,
    room_id: String,
    track_id: Option<String>,
    device_id: Option<String>,
    member_token: Option<String>,
    _caller_permission: Option<String>,
) -> Result<serde_json::Value, String> {
    let mut rooms_map = state.rooms.lock().map_err(lock_err_str)?;
    let room = rooms_map.get_mut(&room_id).ok_or_else(|| "Room not found".to_string())?;

    let dev_id = device_id.as_deref().unwrap_or("desktop");
    verify_member_token(room, dev_id, member_token.as_deref(), _caller_permission.as_deref())?;

    let mut promoted = false;
    if room.playback.is_playing
        && room.playback.started_at.is_none()
        && room.playback.loading_deadline.is_some()
    {
        let current_tid = room
            .playback
            .track
            .as_ref()
            .and_then(|t| t.get("id"))
            .and_then(|v| v.as_str())
            .map(|s| s.to_string());
        let matches = match (&track_id, &current_tid) {
            (Some(want), Some(cur)) => want == cur,
            (Some(_), None) => false,
            (None, Some(_)) => true,
            (None, None) => false,
        };
        if matches {
            room.playback.started_at = Some(Instant::now());
            room.playback.loading_deadline = None;
            promoted = true;
            emit_room_state_ctx(ctx, &room_id, &room.playback);
        }
    }

    Ok(json!({ "ok": true, "promoted": promoted }))
}


#[tauri::command]
pub async fn room_playback_ready(

    app: tauri::AppHandle,
    state: tauri::State<'_, RoomState>,
    room_id: String,
    track_id: Option<String>,
    device_id: Option<String>,
    member_token: Option<String>,
    _caller_permission: Option<String>,

) -> Result<serde_json::Value, String> {
    room_playback_ready_ctx(RoomCtx::App(&app), &state, room_id, track_id, device_id, member_token, _caller_permission).await
}
pub(crate) async fn room_set_volume_ctx(
    ctx: RoomCtx<'_>,
    state: &RoomState,
    room_id: String,
    value: f64,
    device_id: Option<String>,
    member_token: Option<String>,
    _caller_permission: Option<String>,
) -> Result<serde_json::Value, String> {
    let mut rooms_map = state.rooms.lock().map_err(lock_err_str)?;
    let room = rooms_map.get_mut(&room_id).ok_or_else(|| "Room not found".to_string())?;

    let dev_id = device_id.as_deref().unwrap_or("desktop");
    verify_member_token(room, dev_id, member_token.as_deref(), _caller_permission.as_deref())?;
    check_room_action_with_caller(room, Some(dev_id), "playback", _caller_permission.as_deref())?;

    room.playback.volume = value.clamp(0.0, 100.0);

    emit_room_state_ctx(ctx, &room_id, &room.playback);
    Ok(json!({ "ok": true }))
}


#[tauri::command]
pub async fn room_set_volume(

    app: tauri::AppHandle,
    state: tauri::State<'_, RoomState>,
    room_id: String,
    value: f64,
    device_id: Option<String>,
    member_token: Option<String>,
    _caller_permission: Option<String>,

) -> Result<serde_json::Value, String> {
    room_set_volume_ctx(RoomCtx::App(&app), &state, room_id, value, device_id, member_token, _caller_permission).await
}
pub(crate) async fn room_set_repeat_ctx(
    ctx: RoomCtx<'_>,
    state: &RoomState,
    room_id: String,
    repeat_mode: String,
    device_id: Option<String>,
    member_token: Option<String>,
    _caller_permission: Option<String>,
) -> Result<serde_json::Value, String> {
    let rep = repeat_mode.to_lowercase();
    if rep != "off" && rep != "all" && rep != "one" {
        return Err("Invalid repeat_mode. Must be 'off', 'all', or 'one'".to_string());
    }

    let (meta_clone, pb_clone) = {
        let mut rooms_map = state.rooms.lock().map_err(lock_err_str)?;
        let room = rooms_map.get_mut(&room_id).ok_or_else(|| "Room not found".to_string())?;

        let dev_id = device_id.as_deref().unwrap_or("desktop");
        verify_member_token(room, dev_id, member_token.as_deref(), _caller_permission.as_deref())?;
        check_room_action_with_caller(room, Some(dev_id), "playback", _caller_permission.as_deref())?;

        room.meta.repeat_mode = rep.clone();
        (room.meta.clone(), room.playback.clone())
    };

    with_db_conn_ctx(ctx, |conn| {
        let _ = conn.execute("UPDATE rooms SET repeat_mode = ? WHERE id = ?", [&rep, &room_id]);
    });

    emit_room_state_ctx(ctx, &room_id, &pb_clone);
    emit_meta_changed_ctx(ctx, &room_id, &meta_clone);
    Ok(json!({ "ok": true, "repeat_mode": rep }))
}


#[tauri::command]
pub async fn room_set_repeat(

    app: tauri::AppHandle,
    state: tauri::State<'_, RoomState>,
    room_id: String,
    repeat_mode: String,
    device_id: Option<String>,
    member_token: Option<String>,
    _caller_permission: Option<String>,

) -> Result<serde_json::Value, String> {
    room_set_repeat_ctx(RoomCtx::App(&app), &state, room_id, repeat_mode, device_id, member_token, _caller_permission).await
}
pub(crate) async fn room_queue_add_ctx(
    ctx: RoomCtx<'_>,
    state: &RoomState,
    room_id: String,
    track_id: String,
    device_id: Option<String>,
    member_token: Option<String>,
    _caller_permission: Option<String>,
) -> Result<serde_json::Value, String> {
    let dev_id = device_id.as_deref().unwrap_or("desktop").to_string();
    // Authorize before touching SQLite, and drop `rooms_map` before acquiring any DB lock.
    {
        let rooms_map = state.rooms.lock().map_err(lock_err_str)?;
        let room = rooms_map.get(&room_id).ok_or_else(|| "Room not found".to_string())?;
        verify_member_token(room, &dev_id, member_token.as_deref(), _caller_permission.as_deref())?;
        check_room_action_with_caller(room, Some(&dev_id), "queue_add", _caller_permission.as_deref())?;
    }

    let (title, artist, duration, cover_url, file_path, source_type, video_id) =
        read_track_info_ctx(ctx, &track_id);
    let now = now_epoch_secs();

    let (q_clone, pb_clone, pos, auto_started, requester_name) = {
        let mut rooms_map = state.rooms.lock().map_err(lock_err_str)?;
        let room = rooms_map.get_mut(&room_id).ok_or_else(|| "Room not found".to_string())?;
        verify_member_token(room, &dev_id, member_token.as_deref(), _caller_permission.as_deref())?;
        check_room_action_with_caller(room, Some(&dev_id), "queue_add", _caller_permission.as_deref())?;

        let pos = room.playback.queue.len() as i32;
        let requester_name = room
            .members
            .get(&dev_id)
            .map(|m| m.device_name.clone())
            .unwrap_or_default();
        let entry = QueueEntry {
            id: track_id.clone(),
            track_id: track_id.clone(),
            position: pos,
            added_by: dev_id.clone(),
            added_at: now,
            requester_name,
            note: String::new(),
            title: title.clone(),
            artist: artist.clone(),
            duration,
            cover_url: cover_url.clone(),
            file_path: file_path.clone(),
            source_type: source_type.clone(),
            video_id: video_id.clone(),
        };

        room.playback.queue.push(entry.clone());

        if room.playback.track.is_none() {
            room.playback.track = Some(RoomPlayback::track_json_from_entry(&entry));
            room.playback.preloaded_from_queue = true;
        }
        let auto_started = maybe_auto_play_from_queue(room);

        (room.playback.queue.clone(), room.playback.clone(), pos, auto_started, entry.requester_name)
    };

    with_db_conn_ctx(ctx, |conn| {
        if auto_started {
            let _ = sync_queue_to_db(conn, &room_id, &q_clone);
        } else {
            let _ = conn.execute(
                "INSERT OR REPLACE INTO room_queue (room_id, track_id, position, added_by, added_at, requester_name, note) VALUES (?, ?, ?, ?, ?, ?, ?)",
                (&room_id, &track_id, pos, &dev_id, now, &requester_name, ""),
            );
        }
    });

    emit_room_state_ctx(ctx, &room_id, &pb_clone);
    emit_queue_changed_ctx(ctx, &room_id, &q_clone);
    Ok(json!({ "ok": true }))
}


#[tauri::command]
pub async fn room_queue_add(

    app: tauri::AppHandle,
    state: tauri::State<'_, RoomState>,
    room_id: String,
    track_id: String,
    device_id: Option<String>,
    member_token: Option<String>,
    _caller_permission: Option<String>,

) -> Result<serde_json::Value, String> {
    room_queue_add_ctx(RoomCtx::App(&app), &state, room_id, track_id, device_id, member_token, _caller_permission).await
}
#[allow(clippy::too_many_arguments)]
pub(crate) async fn room_queue_add_batch_ctx(
    ctx: RoomCtx<'_>,
    state: &RoomState,
    room_id: String,
    track_ids: Vec<String>,
    device_id: Option<String>,
    member_token: Option<String>,
    _caller_permission: Option<String>,
    deduplicate: Option<bool>,
) -> Result<serde_json::Value, String> {
    let dev_id = device_id.as_deref().unwrap_or("desktop").to_string();
    {
        let rooms_map = state.rooms.lock().map_err(lock_err_str)?;
        let room = rooms_map.get(&room_id).ok_or_else(|| "Room not found".to_string())?;
        verify_member_token(room, &dev_id, member_token.as_deref(), _caller_permission.as_deref())?;
        check_room_action_with_caller(room, Some(&dev_id), "queue_manage", _caller_permission.as_deref())?;
    }

    let now = now_epoch_secs();
    let mut resolved_tracks = Vec::with_capacity(track_ids.len());
    ctx.with_reader(|conn| {
        for track_id in &track_ids {
            resolved_tracks.push((track_id.clone(), track_info_from_db(conn, track_id)));
        }
    });

    let dedupe = deduplicate.unwrap_or(true);
    let (added_count, skipped_count, q_clone, pb_clone) = {
        let mut rooms_map = state.rooms.lock().map_err(lock_err_str)?;
        let room = rooms_map.get_mut(&room_id).ok_or_else(|| "Room not found".to_string())?;
        verify_member_token(room, &dev_id, member_token.as_deref(), _caller_permission.as_deref())?;
        check_room_action_with_caller(room, Some(&dev_id), "queue_manage", _caller_permission.as_deref())?;

        let mut seen = std::collections::HashSet::new();
        if dedupe {
            for entry in &room.playback.queue {
                seen.insert(entry.track_id.clone());
            }
            if let Some(curr_id) = room
                .playback
                .track
                .as_ref()
                .and_then(|t| t.get("id"))
                .and_then(|v| v.as_str())
                .filter(|s| !s.is_empty())
            {
                seen.insert(curr_id.to_owned());
            }
        }

        let mut added_count = 0usize;
        let mut skipped_count = 0usize;
        for (track_id, (title, artist, duration, cover_url, file_path, source_type, video_id)) in
            resolved_tracks
        {
            if dedupe && !seen.insert(track_id.clone()) {
                skipped_count += 1;
                continue;
            }
            let pos = room.playback.queue.len() as i32;
            room.playback.queue.push(QueueEntry {
                id: track_id.clone(),
                track_id,
                position: pos,
                added_by: dev_id.clone(),
                added_at: now,
                requester_name: room
                    .members
                    .get(&dev_id)
                    .map(|m| m.device_name.clone())
                    .unwrap_or_default(),
                note: String::new(),
                title,
                artist,
                duration,
                cover_url,
                file_path,
                source_type,
                video_id,
            });
            added_count += 1;
        }

        if room.playback.track.is_none() && !room.playback.queue.is_empty() {
            let first = &room.playback.queue[0];
            room.playback.track = Some(RoomPlayback::track_json_from_entry(first));
            room.playback.preloaded_from_queue = true;
        }
        let _ = maybe_auto_play_from_queue(room);

        (added_count, skipped_count, room.playback.queue.clone(), room.playback.clone())
    };

    with_db_conn_ctx(ctx, |conn| {
        let _ = sync_queue_to_db(conn, &room_id, &q_clone);
    });

    emit_room_state_ctx(ctx, &room_id, &pb_clone);
    emit_queue_changed_ctx(ctx, &room_id, &q_clone);
    Ok(json!({
        "ok": true,
        "added_count": added_count,
        "skipped_count": skipped_count,
        "total_count": q_clone.len(),
    }))
}


#[tauri::command]
pub async fn room_queue_add_batch(

    app: tauri::AppHandle,
    state: tauri::State<'_, RoomState>,
    room_id: String,
    track_ids: Vec<String>,
    device_id: Option<String>,
    member_token: Option<String>,
    _caller_permission: Option<String>,

) -> Result<serde_json::Value, String> {
    room_queue_add_batch_ctx(RoomCtx::App(&app), &state, room_id, track_ids, device_id, member_token, _caller_permission, None).await
}
pub(crate) async fn room_queue_remove_ctx(
    ctx: RoomCtx<'_>,
    state: &RoomState,
    room_id: String,
    position: i32,
    device_id: Option<String>,
    member_token: Option<String>,
    _caller_permission: Option<String>,
) -> Result<serde_json::Value, String> {
    let (changed, q_clone, pb_clone) = {
        let mut rooms_map = state.rooms.lock().map_err(lock_err_str)?;
        let room = rooms_map.get_mut(&room_id).ok_or_else(|| "Room not found".to_string())?;

        let dev_id = device_id.as_deref().unwrap_or("desktop");
        verify_member_token(room, dev_id, member_token.as_deref(), _caller_permission.as_deref())?;
        check_room_action_with_caller(room, Some(dev_id), "queue_manage", _caller_permission.as_deref())?;

        let idx = position as usize;
        let mut changed = false;
        if idx < room.playback.queue.len() {
            room.playback.queue.remove(idx);
            for (i, entry) in room.playback.queue.iter_mut().enumerate() {
                entry.position = i as i32;
            }
            if room.playback.preloaded_from_queue && !room.playback.is_playing {
                if let Some(first) = room.playback.queue.first() {
                    room.playback.track = Some(RoomPlayback::track_json_from_entry(first));
                } else {
                    room.playback.track = None;
                    room.playback.preloaded_from_queue = false;
                }
            }
            changed = true;
        }
        (changed, room.playback.queue.clone(), room.playback.clone())
    };

    if changed {
        with_db_conn_ctx(ctx, |conn| {
            let _ = sync_queue_to_db(conn, &room_id, &q_clone);
        });
    }

    emit_room_state_ctx(ctx, &room_id, &pb_clone);
    emit_queue_changed_ctx(ctx, &room_id, &q_clone);
    Ok(json!({ "ok": true }))
}


#[tauri::command]
pub async fn room_queue_remove(

    app: tauri::AppHandle,
    state: tauri::State<'_, RoomState>,
    room_id: String,
    position: i32,
    device_id: Option<String>,
    member_token: Option<String>,
    _caller_permission: Option<String>,

) -> Result<serde_json::Value, String> {
    room_queue_remove_ctx(RoomCtx::App(&app), &state, room_id, position, device_id, member_token, _caller_permission).await
}
#[allow(clippy::too_many_arguments)]
pub(crate) async fn room_queue_reorder_ctx(
    ctx: RoomCtx<'_>,
    state: &RoomState,
    room_id: String,
    from: i32,
    to: i32,
    device_id: Option<String>,
    member_token: Option<String>,
    _caller_permission: Option<String>,
) -> Result<serde_json::Value, String> {
    let (changed, q_clone, pb_clone) = {
        let mut rooms_map = state.rooms.lock().map_err(lock_err_str)?;
        let room = rooms_map.get_mut(&room_id).ok_or_else(|| "Room not found".to_string())?;

        let dev_id = device_id.as_deref().unwrap_or("desktop");
        verify_member_token(room, dev_id, member_token.as_deref(), _caller_permission.as_deref())?;
        check_room_action_with_caller(room, Some(dev_id), "queue_manage", _caller_permission.as_deref())?;

        let from_idx = from as usize;
        let to_idx = to as usize;
        let len = room.playback.queue.len();
        let mut changed = false;

        if from_idx < len && to_idx < len && from_idx != to_idx {
            let entry = room.playback.queue.remove(from_idx);
            room.playback.queue.insert(to_idx, entry);

            for (i, e) in room.playback.queue.iter_mut().enumerate() {
                e.position = i as i32;
            }
            if room.playback.preloaded_from_queue && !room.playback.is_playing {
                if let Some(first) = room.playback.queue.first() {
                    room.playback.track = Some(RoomPlayback::track_json_from_entry(first));
                }
            }
            changed = true;
        }
        (changed, room.playback.queue.clone(), room.playback.clone())
    };

    if changed {
        with_db_conn_ctx(ctx, |conn| {
            let _ = sync_queue_to_db(conn, &room_id, &q_clone);
        });
    }

    emit_room_state_ctx(ctx, &room_id, &pb_clone);
    emit_queue_changed_ctx(ctx, &room_id, &q_clone);
    Ok(json!({ "ok": true }))
}


#[tauri::command]
#[allow(clippy::too_many_arguments)]
pub async fn room_queue_reorder(

    app: tauri::AppHandle,
    state: tauri::State<'_, RoomState>,
    room_id: String,
    from: i32,
    to: i32,
    device_id: Option<String>,
    member_token: Option<String>,
    _caller_permission: Option<String>,

) -> Result<serde_json::Value, String> {
    room_queue_reorder_ctx(RoomCtx::App(&app), &state, room_id, from, to, device_id, member_token, _caller_permission).await
}
pub(crate) async fn room_queue_clear_ctx(
    ctx: RoomCtx<'_>,
    state: &RoomState,
    room_id: String,
    device_id: Option<String>,
    member_token: Option<String>,
    _caller_permission: Option<String>,
) -> Result<serde_json::Value, String> {
    let (q_clone, pb_clone) = {
        let mut rooms_map = state.rooms.lock().map_err(lock_err_str)?;
        let room = rooms_map.get_mut(&room_id).ok_or_else(|| "Room not found".to_string())?;

        let dev_id = device_id.as_deref().unwrap_or("desktop");
        verify_member_token(room, dev_id, member_token.as_deref(), _caller_permission.as_deref())?;
        check_room_action_with_caller(room, Some(dev_id), "queue_manage", _caller_permission.as_deref())?;

        room.playback.queue.clear();
        if room.playback.preloaded_from_queue && !room.playback.is_playing {
            room.playback.track = None;
            room.playback.preloaded_from_queue = false;
        }
        (room.playback.queue.clone(), room.playback.clone())
    };

    with_db_conn_ctx(ctx, |conn| {
        let _ = conn.execute("DELETE FROM room_queue WHERE room_id = ?", [&room_id]);
    });

    emit_room_state_ctx(ctx, &room_id, &pb_clone);
    emit_queue_changed_ctx(ctx, &room_id, &q_clone);
    Ok(json!({ "ok": true }))
}


#[tauri::command]
pub async fn room_queue_clear(

    app: tauri::AppHandle,
    state: tauri::State<'_, RoomState>,
    room_id: String,
    device_id: Option<String>,
    member_token: Option<String>,
    _caller_permission: Option<String>,

) -> Result<serde_json::Value, String> {
    room_queue_clear_ctx(RoomCtx::App(&app), &state, room_id, device_id, member_token, _caller_permission).await
}
#[allow(clippy::too_many_arguments)]
pub(crate) async fn room_queue_add_playlist_ctx(
    ctx: RoomCtx<'_>,
    state: &RoomState,
    room_id: String,
    playlist_id: String,
    device_id: Option<String>,
    member_token: Option<String>,
    _caller_permission: Option<String>,
    replace: Option<bool>,
    deduplicate: Option<bool>,
) -> Result<serde_json::Value, String> {
    let dev_id = device_id.as_deref().unwrap_or("desktop").to_string();
    {
        let rooms_map = state.rooms.lock().map_err(lock_err_str)?;
        let room = rooms_map.get(&room_id).ok_or_else(|| "Room not found".to_string())?;
        verify_member_token(room, &dev_id, member_token.as_deref(), _caller_permission.as_deref())?;
        check_room_action_with_caller(room, Some(&dev_id), "queue_manage", _caller_permission.as_deref())?;
    }

    let now = now_epoch_secs();
    let mut playlist_tracks = Vec::new();
    if let Some(res) = ctx.with_reader(|conn| -> Result<(), String> {
        let mut stmt = conn
            .prepare(
                "SELECT track_id FROM playlist_tracks WHERE playlist_id = ? ORDER BY position ASC",
            )
            .map_err(|e| e.to_string())?;
        let rows = stmt
            .query_map([&playlist_id], |row| row.get::<_, String>(0))
            .map_err(|e| e.to_string())?;
        for track_id in rows.flatten() {
            let info = track_info_from_db(conn, &track_id);
            playlist_tracks.push((track_id, info));
        }
        Ok(())
    }) {
        res?;
    }

    let do_replace = replace.unwrap_or(false);
    let dedupe = deduplicate.unwrap_or(true);
    let (added_count, skipped_count, q_clone, pb_clone) = {
        let mut rooms_map = state.rooms.lock().map_err(lock_err_str)?;
        let room = rooms_map.get_mut(&room_id).ok_or_else(|| "Room not found".to_string())?;
        verify_member_token(room, &dev_id, member_token.as_deref(), _caller_permission.as_deref())?;
        check_room_action_with_caller(room, Some(&dev_id), "queue_manage", _caller_permission.as_deref())?;

        if do_replace {
            room.playback.queue.clear();
            if !room.playback.is_playing && room.playback.preloaded_from_queue {
                room.playback.track = None;
                room.playback.preloaded_from_queue = false;
            }
        }

        let mut seen = std::collections::HashSet::new();
        if dedupe {
            for entry in &room.playback.queue {
                seen.insert(entry.track_id.clone());
            }
            if let Some(curr_id) = room
                .playback
                .track
                .as_ref()
                .and_then(|t| t.get("id"))
                .and_then(|v| v.as_str())
                .filter(|s| !s.is_empty())
            {
                seen.insert(curr_id.to_owned());
            }
        }

        let mut added_count = 0usize;
        let mut skipped_count = 0usize;
        for (track_id, (title, artist, duration, cover_url, file_path, source_type, video_id)) in
            playlist_tracks
        {
            if dedupe && !seen.insert(track_id.clone()) {
                skipped_count += 1;
                continue;
            }
            let pos = room.playback.queue.len() as i32;
            room.playback.queue.push(QueueEntry {
                id: track_id.clone(),
                track_id,
                position: pos,
                added_by: dev_id.clone(),
                added_at: now,
                requester_name: room
                    .members
                    .get(&dev_id)
                    .map(|m| m.device_name.clone())
                    .unwrap_or_default(),
                note: String::new(),
                title,
                artist,
                duration,
                cover_url,
                file_path,
                source_type,
                video_id,
            });
            added_count += 1;
        }

        if room.playback.track.is_none() && !room.playback.queue.is_empty() {
            let first = &room.playback.queue[0];
            room.playback.track = Some(RoomPlayback::track_json_from_entry(first));
            room.playback.preloaded_from_queue = true;
        }
        let _ = maybe_auto_play_from_queue(room);

        (added_count, skipped_count, room.playback.queue.clone(), room.playback.clone())
    };

    with_db_conn_ctx(ctx, |conn| {
        let _ = sync_queue_to_db(conn, &room_id, &q_clone);
    });

    emit_room_state_ctx(ctx, &room_id, &pb_clone);
    emit_queue_changed_ctx(ctx, &room_id, &q_clone);
    Ok(json!({
        "ok": true,
        "added_count": added_count,
        "skipped_count": skipped_count,
        "total_count": q_clone.len(),
    }))
}


#[tauri::command]
pub async fn room_queue_add_playlist(

    app: tauri::AppHandle,
    state: tauri::State<'_, RoomState>,
    room_id: String,
    playlist_id: String,
    device_id: Option<String>,
    member_token: Option<String>,
    _caller_permission: Option<String>,

) -> Result<serde_json::Value, String> {
    room_queue_add_playlist_ctx(RoomCtx::App(&app), &state, room_id, playlist_id, device_id, member_token, _caller_permission, None, None).await
}
pub(crate) async fn room_heartbeat_from_state(
    state: &RoomState,
    room_id: String,
    device_id: Option<String>,
    member_token: Option<String>,
    agent_session_id: Option<String>,
    _caller_permission: Option<String>,
) -> Result<serde_json::Value, String> {
    let mut rooms_map = state.rooms.lock().map_err(lock_err_str)?;
    let room = rooms_map.get_mut(&room_id).ok_or_else(|| "Room not found".to_string())?;

    let dev_id = device_id.ok_or_else(|| "device_id required for heartbeat".to_string())?;
    let claimed_grant = if member_token
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .is_none()
    {
        agent_session_id
            .as_deref()
            .and_then(|sid| take_agent_room_token_grant(sid, &dev_id, &room_id))
    } else {
        None
    };
    let effective_member_tok = member_token
        .as_deref()
        .or_else(|| claimed_grant.as_ref().map(|(mt, _)| mt.as_str()));
    verify_member_token(room, &dev_id, effective_member_tok, _caller_permission.as_deref())?;

    if let Some(member) = room.members.get_mut(&dev_id) {
        member.last_seen_at = now_epoch_secs();
    }

    if let Some((mt, ct)) = claimed_grant {
        return Ok(json!({
            "ok": true,
            "member_token": mt,
            "memberToken": mt,
            "creator_token": ct,
            "creatorToken": ct,
        }));
    }

    Ok(json!({ "ok": true }))
}


#[tauri::command]
pub async fn room_heartbeat(

    state: tauri::State<'_, RoomState>,
    room_id: String,
    device_id: Option<String>,
    member_token: Option<String>,
    agent_session_id: Option<String>,
    _caller_permission: Option<String>,

) -> Result<serde_json::Value, String> {
    room_heartbeat_from_state(&state, room_id, device_id, member_token, agent_session_id, _caller_permission).await
}
pub(crate) async fn room_transfer_ownership_ctx(
    ctx: RoomCtx<'_>,
    state: &RoomState,
    room_id: String,
    target_device_id: String,
    device_id: Option<String>,
    member_token: Option<String>,
    _caller_permission: Option<String>,
) -> Result<serde_json::Value, String> {
    let target_name = {
        let mut rooms_map = state.rooms.lock().map_err(lock_err_str)?;
        let room = rooms_map.get_mut(&room_id).ok_or_else(|| "Room not found".to_string())?;

        let dev_id = device_id.as_deref().unwrap_or("desktop");
        verify_member_token(room, dev_id, member_token.as_deref(), _caller_permission.as_deref())?;
        check_room_action_with_caller(room, Some(dev_id), "admin", _caller_permission.as_deref())?;

        let t_name = {
            let target_member = room.members.get_mut(&target_device_id).ok_or_else(|| {
                format!("Target device '{}' is not a member of room", target_device_id)
            })?;
            target_member.role = "owner".to_string();
            target_member.device_name.clone()
        };

        if let Some(old_owner) = room.members.get_mut(dev_id) {
            old_owner.role = "dj".to_string();
        }

        room.meta.owner_device_id = target_device_id.clone();
        room.meta.owner_name = t_name.clone();
        room.meta.creator_device_id = target_device_id.clone();
        t_name
    };

    with_db_conn_ctx(ctx, |conn| {
        let _ = conn.execute(
            "UPDATE rooms SET owner_device_id = ?, owner_name = ?, creator_device_id = ? WHERE id = ?",
            [&target_device_id, &target_name, &target_device_id, &room_id],
        );
    });

    ctx.emit_all(
        "room-owner-changed",
        json!({
            "room_id": room_id,
            "new_owner_device_id": target_device_id,
            "new_owner_name": target_name,
            "reason": "manual_transfer",
        }),
    );

    Ok(json!({ "ok": true }))
}


#[tauri::command]
pub async fn room_transfer_ownership(

    app: tauri::AppHandle,
    state: tauri::State<'_, RoomState>,
    room_id: String,
    target_device_id: String,
    device_id: Option<String>,
    member_token: Option<String>,
    _caller_permission: Option<String>,

) -> Result<serde_json::Value, String> {
    room_transfer_ownership_ctx(RoomCtx::App(&app), &state, room_id, target_device_id, device_id, member_token, _caller_permission).await
}
pub(crate) async fn room_save_as_playlist_ctx(
    ctx: RoomCtx<'_>,
    state: &RoomState,
    room_id: String,
    playlist_name: String,
    device_id: Option<String>,
    member_token: Option<String>,
    _caller_permission: Option<String>,
) -> Result<serde_json::Value, String> {
    if let Some(perm) = _caller_permission.as_deref() {
        if perm != "write" {
            return Err("403: Only write-permission clients can save room as playlist".to_string());
        }
    }

    let track_ids = {
        let rooms_map = state.rooms.lock().map_err(lock_err_str)?;
        let room = rooms_map.get(&room_id).ok_or_else(|| "Room not found".to_string())?;

        let dev_id = device_id.as_deref().unwrap_or("desktop");
        verify_member_token(room, dev_id, member_token.as_deref(), _caller_permission.as_deref())?;
        check_room_action_with_caller(room, Some(dev_id), "admin", _caller_permission.as_deref())?;

        let mut ids = Vec::new();
        if let Some(curr) = &room.playback.track {
            if let Some(tid) = curr.get("id").and_then(|v| v.as_str()).filter(|s| !s.is_empty()) {
                ids.push(tid.to_string());
            }
        }
        for entry in &room.playback.queue {
            if !ids.contains(&entry.track_id) {
                ids.push(entry.track_id.clone());
            }
        }
        ids
    };

    let name = playlist_name.trim();
    if name.is_empty() {
        return Err("Playlist name cannot be empty".to_string());
    }

    let playlist_id = uuid::Uuid::new_v4().to_string();
    let now = now_epoch_secs();

    if let Some(res) = ctx.with_db_mut_res(|conn| {
        let tx = conn.transaction().map_err(|e| e.to_string())?;
        tx.execute(
            "INSERT INTO playlists (id, name, description, created_at) VALUES (?1, ?2, '', ?3)",
            rusqlite::params![&playlist_id, name, now],
        )
        .map_err(|e| e.to_string())?;

        for (pos, tid) in track_ids.iter().enumerate() {
            tx.execute(
                "INSERT OR IGNORE INTO playlist_tracks (playlist_id, track_id, position) VALUES (?1, ?2, ?3)",
                rusqlite::params![&playlist_id, tid, pos as i32],
            )
            .map_err(|e| e.to_string())?;
        }
        tx.commit().map_err(|e| e.to_string())?;
        Ok(())
    }) {
        res?;
    }

    ctx.emit_all( "playlist-updated", json!({ "playlistId": playlist_id }));
    ctx.emit_all("playlists_changed", serde_json::Value::Null);

    Ok(json!({
        "ok": true,
        "playlist_id": playlist_id,
        "track_count": track_ids.len(),
    }))
}

#[tauri::command]
pub async fn room_save_as_playlist(

    app: tauri::AppHandle,
    state: tauri::State<'_, RoomState>,
    room_id: String,
    playlist_name: String,
    device_id: Option<String>,
    member_token: Option<String>,
    _caller_permission: Option<String>,

) -> Result<serde_json::Value, String> {
    room_save_as_playlist_ctx(RoomCtx::App(&app), &state, room_id, playlist_name, device_id, member_token, _caller_permission).await
}

// ── Song Request Handlers (Pillar 2 / Feature F03) ──────────────────────────

enum RequestAddOutcome {
    Auto {
        pos: i32,
        now: i64,
        requester_name: String,
        note: String,
        auto_started: bool,
        q_clone: Vec<QueueEntry>,
        pb_clone: RoomPlayback,
    },
    Upvoted {
        req_id: String,
        upvotes_json: Option<String>,
        req_clone: Vec<RoomRequestEntry>,
    },
    Pending {
        entry: RoomRequestEntry,
        upvotes_json: String,
        req_clone: Vec<RoomRequestEntry>,
    },
}

#[allow(clippy::too_many_arguments)]
pub(crate) async fn room_request_add_ctx(
    ctx: RoomCtx<'_>,
    state: &RoomState,
    room_id: String,
    track_id: String,
    note: Option<String>,
    device_id: Option<String>,
    member_token: Option<String>,
    _caller_permission: Option<String>,
) -> Result<serde_json::Value, String> {
    let dev_id = device_id.ok_or_else(|| "device_id required for song request".to_string())?;
    ensure_non_write_cannot_claim_desktop(&dev_id, _caller_permission.as_deref())?;

    {
        let rooms_map = state.rooms.lock().map_err(lock_err_str)?;
        let room = rooms_map.get(&room_id).ok_or_else(|| "Room not found".to_string())?;
        verify_member_token(room, &dev_id, member_token.as_deref(), _caller_permission.as_deref())?;
        if room.meta.request_policy == "off" {
            return Err("403: Song requests are disabled in this room".to_string());
        }
    }

    let (title, artist, duration, cover_url, file_path, source_type, video_id) =
        read_track_info_ctx(ctx, &track_id);
    let now = now_epoch_secs();

    let outcome = {
        let mut rooms_map = state.rooms.lock().map_err(lock_err_str)?;
        let room = rooms_map.get_mut(&room_id).ok_or_else(|| "Room not found".to_string())?;

        verify_member_token(room, &dev_id, member_token.as_deref(), _caller_permission.as_deref())?;
        if room.meta.request_policy == "off" {
            return Err("403: Song requests are disabled in this room".to_string());
        }

        let role = if room.meta.is_pinned
            && (_caller_permission.as_deref() == Some("write") || _caller_permission.is_none())
        {
            "owner"
        } else {
            room.members
                .get(&dev_id)
                .map(|m| m.role.as_str())
                .unwrap_or("listener")
        };
        let dev_name = room
            .members
            .get(&dev_id)
            .map(|m| m.device_name.clone())
            .unwrap_or_else(|| "Guest".to_string());

        // Auto policy or Owner/DJ -> add directly to queue
        if room.meta.request_policy == "auto" || role == "owner" || role == "dj" {
            if role == "listener" {
                let user_queue_count =
                    room.playback.queue.iter().filter(|e| e.added_by == dev_id).count();
                if user_queue_count >= 10 {
                    return Err("You have reached the maximum of 10 songs in the queue".to_string());
                }
            }

            let pos = room.playback.queue.len() as i32;
            let req_note = note.as_deref().unwrap_or("").trim().to_string();
            let entry = QueueEntry {
                id: track_id.clone(),
                track_id: track_id.clone(),
                position: pos,
                added_by: dev_id.clone(),
                added_at: now,
                requester_name: dev_name.clone(),
                note: req_note.clone(),
                title: title.clone(),
                artist: artist.clone(),
                duration,
                cover_url: cover_url.clone(),
                file_path: file_path.clone(),
                source_type: source_type.clone(),
                video_id: video_id.clone(),
            };
            room.playback.queue.push(entry.clone());

            if room.playback.track.is_none() {
                room.playback.track = Some(RoomPlayback::track_json_from_entry(&entry));
                room.playback.preloaded_from_queue = true;
            }
            let auto_started = maybe_auto_play_from_queue(room);

            RequestAddOutcome::Auto {
                pos,
                now,
                requester_name: dev_name,
                note: req_note,
                auto_started,
                q_clone: room.playback.queue.clone(),
                pb_clone: room.playback.clone(),
            }
        } else if let Some(existing) = room.requests.iter_mut().find(|r| r.track_id == track_id) {
            let mut updated_upvotes_json = None;
            if !existing.upvotes.contains(&dev_id) {
                existing.upvotes.push(dev_id.clone());
                updated_upvotes_json = Some(
                    serde_json::to_string(&existing.upvotes).unwrap_or_else(|_| "[]".to_string()),
                );
            }
            let req_id = existing.id.clone();
            room.requests.sort_by(|a, b| {
                b.upvotes
                    .len()
                    .cmp(&a.upvotes.len())
                    .then_with(|| a.created_at.cmp(&b.created_at))
            });
            RequestAddOutcome::Upvoted {
                req_id,
                upvotes_json: updated_upvotes_json,
                req_clone: room.requests.clone(),
            }
        } else {
            let pending_count =
                room.requests.iter().filter(|r| r.requested_by == dev_id).count();
            if pending_count >= 5 {
                return Err("You have reached the maximum of 5 pending requests".to_string());
            }

            let request_id = uuid::Uuid::new_v4().to_string();
            let entry = RoomRequestEntry {
                id: request_id,
                room_id: room_id.clone(),
                track_id: track_id.clone(),
                requested_by: dev_id.clone(),
                requester_name: dev_name,
                note: note.unwrap_or_default(),
                upvotes: vec![dev_id.clone()],
                created_at: now,
                title,
                artist,
                duration,
                cover_url,
            };
            let upvotes_json =
                serde_json::to_string(&entry.upvotes).unwrap_or_else(|_| "[]".to_string());
            room.requests.push(entry.clone());
            room.requests.sort_by(|a, b| {
                b.upvotes
                    .len()
                    .cmp(&a.upvotes.len())
                    .then_with(|| a.created_at.cmp(&b.created_at))
            });
            RequestAddOutcome::Pending {
                entry,
                upvotes_json,
                req_clone: room.requests.clone(),
            }
        }
    };

    match outcome {
        RequestAddOutcome::Auto {
            pos,
            now,
            requester_name,
            note,
            auto_started,
            q_clone,
            pb_clone,
        } => {
            with_db_conn_ctx(ctx, |conn| {
                if auto_started {
                    let _ = sync_queue_to_db(conn, &room_id, &q_clone);
                } else {
                    let _ = conn.execute(
                        "INSERT OR REPLACE INTO room_queue (room_id, track_id, position, added_by, added_at, requester_name, note) VALUES (?, ?, ?, ?, ?, ?, ?)",
                        (&room_id, &track_id, pos, &dev_id, now, &requester_name, &note),
                    );
                }
            });
            emit_room_state_ctx(ctx, &room_id, &pb_clone);
            emit_queue_changed_ctx(ctx, &room_id, &q_clone);
            Ok(json!({ "status": "approved_auto", "track_id": track_id }))
        }
        RequestAddOutcome::Upvoted {
            req_id,
            upvotes_json,
            req_clone,
        } => {
            if let Some(json_str) = upvotes_json {
                with_db_conn_ctx(ctx, |conn| {
                    let _ = conn.execute(
                        "UPDATE room_requests SET upvotes_json = ? WHERE id = ?",
                        [&json_str, &req_id],
                    );
                });
            }
            emit_requests_changed_ctx(ctx, &room_id, &req_clone);
            Ok(json!({ "status": "upvoted", "request_id": req_id }))
        }
        RequestAddOutcome::Pending {
            entry,
            upvotes_json,
            req_clone,
        } => {
            with_db_conn_ctx(ctx, |conn| {
                let _ = conn.execute(
                    "INSERT INTO room_requests (id, room_id, track_id, requested_by, requester_name, note, upvotes_json, created_at)
                     VALUES (?, ?, ?, ?, ?, ?, ?, ?)",
                    (
                        &entry.id,
                        &entry.room_id,
                        &entry.track_id,
                        &entry.requested_by,
                        &entry.requester_name,
                        &entry.note,
                        &upvotes_json,
                        entry.created_at,
                    ),
                );
            });
            emit_requests_changed_ctx(ctx, &room_id, &req_clone);
            Ok(json!({ "status": "pending", "request_id": entry.id }))
        }
    }
}


#[tauri::command]
#[allow(clippy::too_many_arguments)]
pub async fn room_request_add(

    app: tauri::AppHandle,
    state: tauri::State<'_, RoomState>,
    room_id: String,
    track_id: String,
    note: Option<String>,
    device_id: Option<String>,
    member_token: Option<String>,
    _caller_permission: Option<String>,

) -> Result<serde_json::Value, String> {
    room_request_add_ctx(RoomCtx::App(&app), &state, room_id, track_id, note, device_id, member_token, _caller_permission).await
}
pub(crate) fn room_request_list_from_state(
    state: &RoomState,
    room_id: String,
) -> Result<Vec<RoomRequestEntry>, String> {
    let rooms_map = state.rooms.lock().map_err(lock_err_str)?;
    let room = rooms_map.get(&room_id).ok_or_else(|| "Room not found".to_string())?;
    Ok(room.requests.clone())
}


#[tauri::command]
pub fn room_request_list(

    state: tauri::State<'_, RoomState>,
    room_id: String,

) -> Result<Vec<RoomRequestEntry>, String> {
    room_request_list_from_state(&state, room_id)
}
pub(crate) async fn room_request_vote_ctx(
    ctx: RoomCtx<'_>,
    state: &RoomState,
    room_id: String,
    request_id: String,
    device_id: Option<String>,
    member_token: Option<String>,
    _caller_permission: Option<String>,
) -> Result<serde_json::Value, String> {
    let dev_id = device_id.ok_or_else(|| "device_id required to vote".to_string())?;
    ensure_non_write_cannot_claim_desktop(&dev_id, _caller_permission.as_deref())?;

    let (upvotes_count, upvotes_json, req_clone) = {
        let mut rooms_map = state.rooms.lock().map_err(lock_err_str)?;
        let room = rooms_map
            .get_mut(&room_id)
            .ok_or_else(|| "Room not found".to_string())?;

        verify_member_token(room, &dev_id, member_token.as_deref(), _caller_permission.as_deref())?;

        let req = room
            .requests
            .iter_mut()
            .find(|r| r.id == request_id)
            .ok_or_else(|| "Request not found".to_string())?;

        if let Some(idx) = req.upvotes.iter().position(|id| id == &dev_id) {
            req.upvotes.remove(idx);
        } else {
            req.upvotes.push(dev_id);
        }

        let upvotes_count = req.upvotes.len();
        let upvotes_json = serde_json::to_string(&req.upvotes).unwrap_or_else(|_| "[]".to_string());

        room.requests.sort_by(|a, b| {
            b.upvotes
                .len()
                .cmp(&a.upvotes.len())
                .then_with(|| a.created_at.cmp(&b.created_at))
        });
        (upvotes_count, upvotes_json, room.requests.clone())
    };

    with_db_conn_ctx(ctx, |conn| {
        let _ = conn.execute(
            "UPDATE room_requests SET upvotes_json = ? WHERE id = ?",
            [&upvotes_json, &request_id],
        );
    });

    emit_requests_changed_ctx(ctx, &room_id, &req_clone);

    Ok(json!({ "ok": true, "upvotes": upvotes_count }))
}


#[tauri::command]
pub async fn room_request_vote(

    app: tauri::AppHandle,
    state: tauri::State<'_, RoomState>,
    room_id: String,
    request_id: String,
    device_id: Option<String>,
    member_token: Option<String>,
    _caller_permission: Option<String>,

) -> Result<serde_json::Value, String> {
    room_request_vote_ctx(RoomCtx::App(&app), &state, room_id, request_id, device_id, member_token, _caller_permission).await
}
#[allow(clippy::too_many_arguments)]
pub(crate) async fn room_request_approve_ctx(
    ctx: RoomCtx<'_>,
    state: &RoomState,
    room_id: String,
    request_id: String,
    mode: Option<String>,
    save_to_playlist_id: Option<String>,
    device_id: Option<String>,
    member_token: Option<String>,
    _caller_permission: Option<String>,
) -> Result<serde_json::Value, String> {
    let dev_id = device_id.as_deref().unwrap_or("desktop");
    ensure_non_write_cannot_claim_desktop(dev_id, _caller_permission.as_deref())?;

    let req = {
        let mut rooms_map = state.rooms.lock().map_err(lock_err_str)?;
        let room = rooms_map
            .get_mut(&room_id)
            .ok_or_else(|| "Room not found".to_string())?;

        verify_member_token(room, dev_id, member_token.as_deref(), _caller_permission.as_deref())?;
        check_room_action_with_caller(room, Some(dev_id), "queue_manage", _caller_permission.as_deref())?;

        let req_pos = room
            .requests
            .iter()
            .position(|r| r.id == request_id)
            .ok_or_else(|| "Request not found".to_string())?;
        room.requests.remove(req_pos)
    };

    // Delete handled request and optionally persist track to playlist outside rooms lock
    let mut updated_playlist_id: Option<String> = None;
    with_db_conn_ctx(ctx, |conn| {
        let _ = conn.execute("DELETE FROM room_requests WHERE id = ?", [&request_id]);
        if let Some(pl_id) = save_to_playlist_id.as_ref() {
            if _caller_permission.as_deref() == Some("write") || _caller_permission.is_none() {
                let max_pos: i32 = conn
                    .query_row(
                        "SELECT COALESCE(MAX(position), -1) FROM playlist_tracks WHERE playlist_id = ?",
                        [pl_id],
                        |row| row.get(0),
                    )
                    .unwrap_or(-1);
                if conn
                    .execute(
                        "INSERT OR IGNORE INTO playlist_tracks (playlist_id, track_id, position) VALUES (?1, ?2, ?3)",
                        rusqlite::params![pl_id, &req.track_id, max_pos + 1],
                    )
                    .is_ok()
                {
                    updated_playlist_id = Some(pl_id.clone());
                }
            }
        }
    });

    let (title, artist, duration, cover_url, file_path, source_type, video_id) =
        ctx.with_reader(|conn| track_info_from_db(conn, &req.track_id))
            .unwrap_or((req.title, req.artist, req.duration, req.cover_url, None, None, None));

    let entry = QueueEntry {
        id: req.track_id.clone(),
        track_id: req.track_id,
        position: 0,
        added_by: req.requested_by,
        added_at: now_epoch_secs(),
        requester_name: req.requester_name,
        note: req.note,
        title,
        artist,
        duration,
        cover_url,
        file_path,
        source_type,
        video_id,
    };

    let (q_clone, req_clone, pb_clone) = {
        let mut rooms_map = state.rooms.lock().map_err(lock_err_str)?;
        let room = rooms_map
            .get_mut(&room_id)
            .ok_or_else(|| "Room not found".to_string())?;

        let play_next = mode.as_deref() == Some("play_next");
        if play_next {
            let insert_idx = if room.playback.preloaded_from_queue
                && !room.playback.is_playing
                && !room.playback.queue.is_empty()
            {
                1
            } else {
                0
            };
            room.playback.queue.insert(insert_idx, entry);
        } else {
            room.playback.queue.push(entry);
        }

        for (i, e) in room.playback.queue.iter_mut().enumerate() {
            e.position = i as i32;
        }

        if room.playback.track.is_none() && !room.playback.queue.is_empty() {
            let first = &room.playback.queue[0];
            room.playback.track = Some(RoomPlayback::track_json_from_entry(first));
            room.playback.preloaded_from_queue = true;
        }
        let _ = maybe_auto_play_from_queue(room);

        (
            room.playback.queue.clone(),
            room.requests.clone(),
            room.playback.clone(),
        )
    };

    with_db_conn_ctx(ctx, |conn| {
        let _ = sync_queue_to_db(conn, &room_id, &q_clone);
    });

    if let Some(pl_id) = updated_playlist_id {
        ctx.emit_all( "playlist-updated", json!({ "playlistId": pl_id }));
        ctx.emit_all("playlists_changed", serde_json::Value::Null);
    }
    emit_requests_changed_ctx(ctx, &room_id, &req_clone);
    emit_room_state_ctx(ctx, &room_id, &pb_clone);
    emit_queue_changed_ctx(ctx, &room_id, &q_clone);

    Ok(json!({ "ok": true }))
}


#[tauri::command]
#[allow(clippy::too_many_arguments)]
pub async fn room_request_approve(

    app: tauri::AppHandle,
    state: tauri::State<'_, RoomState>,
    room_id: String,
    request_id: String,
    mode: Option<String>,
    save_to_playlist_id: Option<String>,
    device_id: Option<String>,
    member_token: Option<String>,
    _caller_permission: Option<String>,

) -> Result<serde_json::Value, String> {
    room_request_approve_ctx(RoomCtx::App(&app), &state, room_id, request_id, mode, save_to_playlist_id, device_id, member_token, _caller_permission).await
}
pub(crate) async fn room_request_reject_ctx(
    ctx: RoomCtx<'_>,
    state: &RoomState,
    room_id: String,
    request_id: String,
    device_id: Option<String>,
    member_token: Option<String>,
    _caller_permission: Option<String>,
) -> Result<serde_json::Value, String> {
    let dev_id = device_id.as_deref().unwrap_or("desktop");
    ensure_non_write_cannot_claim_desktop(dev_id, _caller_permission.as_deref())?;

    let req_clone = {
        let mut rooms_map = state.rooms.lock().map_err(lock_err_str)?;
        let room = rooms_map
            .get_mut(&room_id)
            .ok_or_else(|| "Room not found".to_string())?;

        verify_member_token(room, dev_id, member_token.as_deref(), _caller_permission.as_deref())?;
        check_room_action_with_caller(room, Some(dev_id), "queue_manage", _caller_permission.as_deref())?;

        if let Some(pos) = room.requests.iter().position(|r| r.id == request_id) {
            room.requests.remove(pos);
        }

        room.requests.clone()
    };

    with_db_conn_ctx(ctx, |conn| {
        let _ = conn.execute("DELETE FROM room_requests WHERE id = ?", [&request_id]);
    });

    emit_requests_changed_ctx(ctx, &room_id, &req_clone);

    Ok(json!({ "ok": true }))
}


#[tauri::command]
pub async fn room_request_reject(

    app: tauri::AppHandle,
    state: tauri::State<'_, RoomState>,
    room_id: String,
    request_id: String,
    device_id: Option<String>,
    member_token: Option<String>,
    _caller_permission: Option<String>,

) -> Result<serde_json::Value, String> {
    room_request_reject_ctx(RoomCtx::App(&app), &state, room_id, request_id, device_id, member_token, _caller_permission).await
}
pub(crate) async fn room_request_remove_ctx(
    ctx: RoomCtx<'_>,
    state: &RoomState,
    room_id: String,
    request_id: String,
    device_id: Option<String>,
    member_token: Option<String>,
    _caller_permission: Option<String>,
) -> Result<serde_json::Value, String> {
    let dev_id = device_id.ok_or_else(|| "device_id required".to_string())?;
    ensure_non_write_cannot_claim_desktop(&dev_id, _caller_permission.as_deref())?;

    let req_clone = {
        let mut rooms_map = state.rooms.lock().map_err(lock_err_str)?;
        let room = rooms_map
            .get_mut(&room_id)
            .ok_or_else(|| "Room not found".to_string())?;

        verify_member_token(room, &dev_id, member_token.as_deref(), _caller_permission.as_deref())?;

        let is_admin = check_room_action_with_caller(
            room,
            Some(&dev_id),
            "admin",
            _caller_permission.as_deref(),
        )
        .is_ok();
        let req_idx = room
            .requests
            .iter()
            .position(|r| r.id == request_id)
            .ok_or_else(|| "Request not found".to_string())?;

        if !is_admin && room.requests[req_idx].requested_by != dev_id {
            return Err("403: Can only remove your own request".to_string());
        }

        room.requests.remove(req_idx);
        room.requests.clone()
    };

    with_db_conn_ctx(ctx, |conn| {
        let _ = conn.execute("DELETE FROM room_requests WHERE id = ?", [&request_id]);
    });

    emit_requests_changed_ctx(ctx, &room_id, &req_clone);

    Ok(json!({ "ok": true }))
}


#[tauri::command]
pub async fn room_request_remove(

    app: tauri::AppHandle,
    state: tauri::State<'_, RoomState>,
    room_id: String,
    request_id: String,
    device_id: Option<String>,
    member_token: Option<String>,
    _caller_permission: Option<String>,

) -> Result<serde_json::Value, String> {
    room_request_remove_ctx(RoomCtx::App(&app), &state, room_id, request_id, device_id, member_token, _caller_permission).await
}
#[allow(clippy::too_many_arguments)]
pub(crate) async fn room_report_ctx(
    ctx: RoomCtx<'_>,
    state: &RoomState,
    room_id: String,
    reason: String,
    device_id: Option<String>,
    reporter_name: Option<String>,
    member_token: Option<String>,
    _caller_permission: Option<String>,
) -> Result<serde_json::Value, String> {
    let dev_id = device_id
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| "device_id required to report room".to_string())?
        .to_string();
    ensure_non_write_cannot_claim_desktop(&dev_id, _caller_permission.as_deref())?;

    let clean_reason = reason.trim().chars().take(300).collect::<String>();
    if clean_reason.is_empty() {
        return Err("Report reason cannot be empty".to_string());
    }

    let now = now_epoch_secs();
    let (room_name, report_count, reports_snapshot, report_id) = {
        let mut rooms_map = state.rooms.lock().map_err(lock_err_str)?;
        let room = rooms_map
            .get_mut(&room_id)
            .ok_or_else(|| "Room not found".to_string())?;

        verify_member_token(room, &dev_id, member_token.as_deref(), _caller_permission.as_deref())?;

        if room.meta.is_pinned {
            return Err("403: Cannot report official pinned café rooms".to_string());
        }

        let resolved_name = reporter_name
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(String::from)
            .or_else(|| room.members.get(&dev_id).map(|m| m.device_name.clone()))
            .unwrap_or_else(|| "Guest".to_string());

        let rep_id = if let Some(existing) = room
            .reports
            .iter_mut()
            .find(|r| r.reporter_device_id == dev_id)
        {
            existing.reason = clean_reason.clone();
            existing.reporter_name = resolved_name.clone();
            existing.created_at = now;
            existing.id.clone()
        } else {
            if room.reports.len() >= 50 {
                room.reports.remove(0);
            }
            let new_id = uuid::Uuid::new_v4().to_string();
            room.reports.push(RoomReportEntry {
                id: new_id.clone(),
                room_id: room_id.clone(),
                reporter_device_id: dev_id.clone(),
                reporter_name: resolved_name.clone(),
                reason: clean_reason.clone(),
                created_at: now,
            });
            new_id
        };

        room.reports.sort_by_key(|a| std::cmp::Reverse(a.created_at));
        (
            room.meta.name.clone(),
            room.reports.len(),
            room.reports.clone(),
            rep_id,
        )
    };

    ctx.emit_all(
        "room-reported",
        json!({
            "room_id": room_id,
            "room_name": room_name,
            "report_id": report_id,
            "reason": clean_reason,
            "reporter_device_id": dev_id,
            "report_count": report_count,
        }),
    );
    ctx.emit_all(
        "room-reports-changed",
        json!({
            "room_id": room_id,
            "report_count": report_count,
            "reports": reports_snapshot,
        }),
    );

    Ok(json!({
        "ok": true,
        "report_id": report_id,
        "report_count": report_count,
    }))
}


#[tauri::command]
#[allow(clippy::too_many_arguments)]
pub async fn room_report(

    app: tauri::AppHandle,
    state: tauri::State<'_, RoomState>,
    room_id: String,
    reason: String,
    device_id: Option<String>,
    reporter_name: Option<String>,
    member_token: Option<String>,
    _caller_permission: Option<String>,

) -> Result<serde_json::Value, String> {
    room_report_ctx(RoomCtx::App(&app), &state, room_id, reason, device_id, reporter_name, member_token, _caller_permission).await
}
// ── Unit Tests ──────────────────────────────────────────────────────────────

#[cfg(test)]
mod tests {
    use super::*;

    fn make_test_meta(id: &str, is_pinned: bool) -> RoomMeta {
        RoomMeta {
            id: id.to_string(),
            name: format!("Room {}", id),
            description: String::new(),
            visibility: "public".into(),
            password_hash: None,
            has_password: false,
            owner_device_id: "owner-1".into(),
            owner_name: "Owner".into(),
            cover_url: String::new(),
            max_members: 0,
            playback_mode: "sync".into(),
            created_at: 1000,
            is_pinned,
            repeat_mode: "off".into(),
            sync_volume: false,
            auto_play_queue: false,
            request_policy: "approval".into(),
            creator_device_id: "owner-1".into(),
            creator_secret_hash: None,
            linked_playlist_id: None,
        }
    }

    #[test]
    fn test_room_lifecycle_and_capacity_limit() {
        let state = RoomState::new();

        // 1. Create MAX_ACTIVE_ROOMS (32) rooms
        for i in 1..=MAX_ACTIVE_ROOMS {
            let meta = make_test_meta(&format!("room-{}", i), false);
            let mut rooms = state.rooms.lock().unwrap();
            assert!(rooms.len() < MAX_ACTIVE_ROOMS);
            rooms.insert(meta.id.clone(), RoomData::new(meta));
        }

        // 2. 33rd room rejected by capacity limit
        {
            let rooms = state.rooms.lock().unwrap();
            assert_eq!(rooms.len(), MAX_ACTIVE_ROOMS);
        }

        // 3. Delete a room
        {
            let mut rooms = state.rooms.lock().unwrap();
            rooms.remove("room-1");
            assert_eq!(rooms.len(), MAX_ACTIVE_ROOMS - 1);
        }
    }

    #[test]
    fn test_room_password_bcrypt_hashing_and_verification() {
        let password = "cafe_secret_pass";
        let hash = bcrypt::hash(password, bcrypt::DEFAULT_COST).expect("hash must succeed");

        assert!(bcrypt::verify(password, &hash).unwrap());
        assert!(!bcrypt::verify("wrong_password", &hash).unwrap());
    }

    #[test]
    fn test_join_rate_limiter_barrier() {
        let mut limiter = IpRateLimiter::new(5, Duration::from_secs(60));
        let ip: IpAddr = "192.168.1.50".parse().unwrap();

        // 5 attempts allowed
        for _ in 0..5 {
            assert!(limiter.check_and_record(ip).is_ok());
        }

        // 6th attempt rejected
        let res = limiter.check_and_record(ip);
        assert!(res.is_err());
    }

    #[test]
    fn test_role_permissions_matrix() {
        let meta = make_test_meta("test-room", false);

        let mut room = RoomData::new(meta);
        room.members.insert(
            "dev-owner".into(),
            RoomMember {
                device_id: "dev-owner".into(),
                device_name: "Owner".into(),
                role: "owner".into(),
                joined_at: 1000,
                last_seen_at: 1000,
                member_secret: "secret-owner".into(),
            },
        );
        room.members.insert(
            "dev-dj".into(),
            RoomMember {
                device_id: "dev-dj".into(),
                device_name: "DJ".into(),
                role: "dj".into(),
                joined_at: 1000,
                last_seen_at: 1000,
                member_secret: "secret-dj".into(),
            },
        );
        room.members.insert(
            "dev-listener".into(),
            RoomMember {
                device_id: "dev-listener".into(),
                device_name: "Listener".into(),
                role: "listener".into(),
                joined_at: 1000,
                last_seen_at: 1000,
                member_secret: "secret-listener".into(),
            },
        );

        // Owner can admin, playback, queue
        assert!(check_permission_for_action(&room, Some("dev-owner"), "admin").is_ok());
        assert!(check_permission_for_action(&room, Some("dev-owner"), "playback").is_ok());
        assert!(check_permission_for_action(&room, Some("dev-owner"), "queue_add").is_ok());

        // DJ can playback and queue, but not admin
        assert!(check_permission_for_action(&room, Some("dev-dj"), "admin").is_err());
        assert!(check_permission_for_action(&room, Some("dev-dj"), "playback").is_ok());
        assert!(check_permission_for_action(&room, Some("dev-dj"), "queue_add").is_ok());

        // Listener cannot playback or add to queue in sync mode
        assert!(check_permission_for_action(&room, Some("dev-listener"), "admin").is_err());
        assert!(check_permission_for_action(&room, Some("dev-listener"), "playback").is_err());
        assert!(check_permission_for_action(&room, Some("dev-listener"), "queue_add").is_err());

        // Listener CAN add to queue in jukebox mode
        room.meta.playback_mode = "jukebox".into();
        assert!(check_permission_for_action(&room, Some("dev-listener"), "queue_add").is_ok());

        // Missing or spoofed device_id is strictly rejected
        assert!(check_permission_for_action(&room, None, "admin").is_err());
        assert!(check_permission_for_action(&room, Some(""), "admin").is_err());
        assert!(check_permission_for_action(&room, Some("desktop"), "admin").is_err());
        assert!(check_permission_for_action(&room, Some("host"), "admin").is_err());
    }

    #[test]
    fn test_queue_ordering_and_reorder() {
        let mut playback = RoomPlayback::default();
        for i in 0..3 {
            playback.queue.push(QueueEntry {
                id: format!("t{}", i),
                track_id: format!("t{}", i),
                position: i,
                added_by: "guest".into(),
                added_at: 1000,
                requester_name: String::new(),
                note: String::new(),
                title: format!("Track {}", i),
                artist: "Artist".into(),
                duration: 180,
                cover_url: String::new(),
                file_path: None,
                source_type: None,
                video_id: None,
            });
        }

        assert_eq!(playback.queue[0].id, "t0");
        assert_eq!(playback.queue[1].id, "t1");
        assert_eq!(playback.queue[2].id, "t2");

        // Move item 0 to item 2
        let item = playback.queue.remove(0);
        playback.queue.insert(2, item);
        for (idx, e) in playback.queue.iter_mut().enumerate() {
            e.position = idx as i32;
        }

        assert_eq!(playback.queue[0].id, "t1");
        assert_eq!(playback.queue[1].id, "t2");
        assert_eq!(playback.queue[2].id, "t0");
        assert_eq!(playback.queue[0].position, 0);
        assert_eq!(playback.queue[1].position, 1);
        assert_eq!(playback.queue[2].position, 2);
    }

    #[test]
    fn test_empty_room_auto_cleanup() {
        assert_eq!(EMPTY_ROOM_TIMEOUT, Duration::from_secs(7200));

        let state = RoomState::new();
        let meta_idle = make_test_meta("idle-room", false);
        let mut room_idle = RoomData::new(meta_idle);
        // Simulate empty since 3 hours ago (exceeds EMPTY_ROOM_TIMEOUT 7200s)
        room_idle.empty_since = Some(Instant::now() - Duration::from_secs(10800));

        let meta_recent = make_test_meta("recent-room", false);
        let mut room_recent = RoomData::new(meta_recent);
        // Simulate empty since 10 minutes ago (within EMPTY_ROOM_TIMEOUT)
        room_recent.empty_since = Some(Instant::now() - Duration::from_secs(600));

        // Pinned room empty since 10 hours ago — should NEVER be evicted
        let meta_pinned = make_test_meta("pinned-room", true);
        let mut room_pinned = RoomData::new(meta_pinned);
        room_pinned.empty_since = Some(Instant::now() - Duration::from_secs(36000));

        {
            let mut rooms = state.rooms.lock().unwrap();
            rooms.insert(room_idle.meta.id.clone(), room_idle);
            rooms.insert(room_recent.meta.id.clone(), room_recent);
            rooms.insert(room_pinned.meta.id.clone(), room_pinned);
        }

        let evicted = state.cleanup_empty_rooms(None, EMPTY_ROOM_TIMEOUT);
        assert_eq!(evicted, vec!["idle-room"]);

        let rooms = state.rooms.lock().unwrap();
        assert_eq!(rooms.len(), 2);
        assert!(rooms.contains_key("recent-room"));
        assert!(rooms.contains_key("pinned-room"));
    }

    #[test]
    fn test_member_token_constant_time_verification() {
        let meta = make_test_meta("token-room", false);
        let mut room = RoomData::new(meta);
        room.members.insert(
            "dev-1".into(),
            RoomMember {
                device_id: "dev-1".into(),
                device_name: "Guest 1".into(),
                role: "listener".into(),
                joined_at: 1000,
                last_seen_at: 1000,
                member_secret: "secret-token-abc".into(),
            },
        );

        // Correct token succeeds
        assert!(verify_member_token(&room, "dev-1", Some("secret-token-abc"), Some("read")).is_ok());

        // Incorrect token fails 403
        let err = verify_member_token(&room, "dev-1", Some("wrong-token"), Some("read"));
        assert!(err.is_err());
        assert!(err.unwrap_err().contains("403"));

        // Missing token fails 403
        let err = verify_member_token(&room, "dev-1", None, Some("read"));
        assert!(err.is_err());
        assert!(err.unwrap_err().contains("403"));

        // Write permission caller without token cannot impersonate a non-owner patron on a non-pinned room,
        // but IS exempt as "desktop" or on a pinned café room.
        assert!(verify_member_token(&room, "dev-1", None, Some("write")).is_err());
        assert!(verify_member_token(&room, "desktop", None, Some("write")).is_ok());
        room.meta.is_pinned = true;
        assert!(verify_member_token(&room, "dev-1", None, Some("write")).is_ok());
        room.meta.is_pinned = false;

        // Unknown device fails
        let err = verify_member_token(&room, "dev-unknown", Some("secret-token-abc"), Some("read"));
        assert!(err.is_err());
    }

    #[test]
    fn test_tunnel_loopback_rate_limiter_allows_many_patrons_and_caps_per_device() {
        let state = RoomState::new();
        // 15 distinct café patrons behind cloudflared (127.0.0.1) all succeed
        for i in 0..15 {
            let dev_id = format!("patron-dev-{}", i);
            assert!(
                state.check_join_rate_limit(Some("127.0.0.1"), &dev_id).is_ok(),
                "distinct tunnel patron {} should not be locked out",
                i
            );
        }

        // Single device exceeding 5 attempts on loopback is still rate-limited
        for _ in 0..5 {
            assert!(state.check_join_rate_limit(Some("127.0.0.1"), "brute-dev").is_ok());
        }
        assert!(state.check_join_rate_limit(Some("127.0.0.1"), "brute-dev").is_err());

        // Distinct LAN IP continues to cap at 5 attempts per IP across devices
        for i in 0..5 {
            assert!(state
                .check_join_rate_limit(Some("192.168.1.77"), &format!("lan-dev-{}", i))
                .is_ok());
        }
        assert!(state.check_join_rate_limit(Some("192.168.1.77"), "lan-dev-6").is_err());
    }

    #[test]
    fn test_preloaded_first_track_never_plays_twice_on_advance() {
        let meta = make_test_meta("dup-room", false);
        let mut room = RoomData::new(meta);
        for (idx, tid) in ["t1", "t2"].iter().enumerate() {
            room.playback.queue.push(QueueEntry {
                id: (*tid).to_string(),
                track_id: (*tid).to_string(),
                position: idx as i32,
                added_by: "owner-1".into(),
                added_at: 1000,
                requester_name: String::new(),
                note: String::new(),
                title: format!("Song {}", tid),
                artist: "Artist".into(),
                duration: 180,
                cover_url: String::new(),
                file_path: None,
                source_type: None,
                video_id: None,
            });
        }
        room.playback.track = Some(RoomPlayback::track_json_from_entry(&room.playback.queue[0]));
        room.playback.preloaded_from_queue = true;

        // Advancing from preloaded Track 1 must move directly to Track 2 (not Track 1 again)
        room.advance_to_next_track(None);
        assert_eq!(
            room.playback
                .track
                .as_ref()
                .and_then(|t| t.get("id"))
                .and_then(|v| v.as_str()),
            Some("t2")
        );
        assert!(room.playback.queue.is_empty());
        assert_eq!(room.playback.history.len(), 1);
        assert_eq!(room.playback.history[0].track_id, "t1");
    }

    #[test]
    fn test_track_info_from_db_synthesizes_youtube_stream_metadata() {
        let conn = Connection::open_in_memory().unwrap();
        crate::db::init_db(&conn).unwrap();

        let (title, _, _, cover, fp, st, vid) = track_info_from_db(&conn, "yt:dQw4w9WgXcQ");
        assert_eq!(title, "Track");
        assert_eq!(fp.as_deref(), Some("yt:dQw4w9WgXcQ"));
        assert_eq!(st.as_deref(), Some("stream"));
        assert_eq!(vid.as_deref(), Some("dQw4w9WgXcQ"));
        assert!(cover.contains("dQw4w9WgXcQ"));
    }

    #[test]
    fn test_pause_empty_room_stops_ghost_audio() {
        let meta = make_test_meta("ghost-room", true);
        let mut room = RoomData::new(meta);
        room.playback.is_playing = true;
        room.playback.position_seconds = 42.0;
        room.playback.started_at = Some(Instant::now());

        // Non-empty room is NOT paused
        room.members.insert(
            "dev-1".into(),
            RoomMember {
                device_id: "dev-1".into(),
                device_name: "Patron".into(),
                role: "owner".into(),
                joined_at: 1000,
                last_seen_at: 1000,
                member_secret: "sec".into(),
            },
        );
        assert!(!pause_empty_room(&mut room));
        assert!(room.playback.is_playing);

        // Once last member leaves, ghost audio is paused immediately and only transitions once
        room.members.clear();
        assert!(pause_empty_room(&mut room));
        assert!(!room.playback.is_playing);
        assert!(room.playback.started_at.is_none());
        assert!(room.playback.position_seconds >= 42.0);
        assert!(!pause_empty_room(&mut room));
    }

    #[test]
    fn test_count_active_rooms_excludes_idle_empty_rooms() {
        let mut map = HashMap::new();

        // 1. Idle pinned room (empty + not playing) -> does NOT count against MAX_ACTIVE_ROOMS
        let idle_room = RoomData::new(make_test_meta("idle-pinned", true));
        map.insert("idle-pinned".to_string(), idle_room);
        assert_eq!(count_active_rooms(&map), 0);

        // 2. Occupied room -> counts
        let mut occupied = RoomData::new(make_test_meta("occupied", false));
        occupied.members.insert(
            "dev-1".into(),
            RoomMember {
                device_id: "dev-1".into(),
                device_name: "Host".into(),
                role: "owner".into(),
                joined_at: 1000,
                last_seen_at: 1000,
                member_secret: "s1".into(),
            },
        );
        map.insert("occupied".to_string(), occupied);
        assert_eq!(count_active_rooms(&map), 1);

        // 3. Playing room -> counts
        let mut playing = RoomData::new(make_test_meta("playing", false));
        playing.playback.is_playing = true;
        map.insert("playing".to_string(), playing);
        assert_eq!(count_active_rooms(&map), 2);
    }

    #[test]
    fn test_creator_token_sha256_and_legacy_bcrypt_fallback() {
        let raw_token = "creator-uuid-987654";
        let sha_hash = hash_creator_token(raw_token);
        assert!(sha_hash.starts_with("sha256:"));
        assert!(verify_creator_token(raw_token, &sha_hash));
        assert!(!verify_creator_token("wrong-token", &sha_hash));

        // Legacy DB row with bcrypt hash still verifies cleanly
        let legacy_bcrypt = bcrypt::hash(raw_token, 4).unwrap();
        assert!(verify_creator_token(raw_token, &legacy_bcrypt));
        assert!(!verify_creator_token("wrong-token", &legacy_bcrypt));
    }

    #[test]
    fn test_room_pw_fail_limiter_blocks_after_ten_failures_and_sweeps() {
        let state = RoomState::new();
        for _ in 0..ROOM_PW_FAIL_MAX_ATTEMPTS {
            assert!(state.check_room_pw_fail_limit("private-room-1").is_ok());
            state.record_room_pw_failure("private-room-1");
        }
        // 11th attempt on private-room-1 is rate-limited even across randomized deviceIds
        assert!(state.check_room_pw_fail_limit("private-room-1").is_err());
        // Unrelated room is unaffected
        assert!(state.check_room_pw_fail_limit("private-room-2").is_ok());

        state.sweep_rate_limiters();
        assert!(state.check_room_pw_fail_limit("private-room-1").is_err());
    }

    #[test]
    fn test_loading_deadline_holds_position_until_started_at_or_deadline() {
        let hold = RoomPlayback {
            is_playing: true,
            position_seconds: 12.0,
            started_at: None,
            loading_deadline: Some(Instant::now() + Duration::from_secs(5)),
            volume: 100.0,
            ..RoomPlayback::default()
        };
        // Clock must NOT advance while members are still buffering within deadline
        assert!((hold.current_position() - 12.0).abs() < 1e-6);

        // Once loading_deadline passes without started_at, fallback clock starts advancing
        let expired = RoomPlayback {
            loading_deadline: Some(Instant::now() - Duration::from_secs(2)),
            ..hold.clone()
        };
        assert!(expired.current_position() >= 13.8);

        // Explicit started_at supersedes loading_deadline
        let started = RoomPlayback {
            started_at: Some(Instant::now() - Duration::from_secs(4)),
            loading_deadline: Some(Instant::now() + Duration::from_secs(5)),
            ..hold
        };
        assert!(started.current_position() >= 15.8);
    }

    #[test]
    fn test_ensure_non_write_cannot_claim_desktop_blocks_spoofing() {
        for caller in ["read", "playback"] {
            let err = ensure_non_write_cannot_claim_desktop("desktop", Some(caller)).unwrap_err();
            assert!(err.contains("403"));
            let trimmed_err =
                ensure_non_write_cannot_claim_desktop(" DESKTOP ", Some(caller)).unwrap_err();
            assert!(trimmed_err.contains("403"));
            assert!(ensure_non_write_cannot_claim_desktop("web-guest-1", Some(caller)).is_ok());
        }
        assert!(ensure_non_write_cannot_claim_desktop("desktop", Some("write")).is_ok());
        assert!(ensure_non_write_cannot_claim_desktop("desktop", None).is_ok());
    }

    #[test]
    fn test_concurrent_rooms_and_db_locks_no_abba_deadlock() {
        let dir = std::env::temp_dir().join(format!("omni_room_lock_test_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let db_path = dir.join("test_rooms.db");

        let db_state = std::sync::Arc::new(crate::db::DbState::open(&db_path, 2).unwrap());
        let room_state = std::sync::Arc::new(RoomState::new());
        {
            let mut rooms = room_state.rooms.lock().unwrap();
            let mut r = RoomData::new(make_test_meta("lock-room", true));
            r.meta.repeat_mode = "off".to_string();
            rooms.insert("lock-room".to_string(), r);
        }

        let mut handles = Vec::new();
        for worker in 0..4 {
            let db = std::sync::Arc::clone(&db_state);
            let rs = std::sync::Arc::clone(&room_state);
            handles.push(std::thread::spawn(move || {
                for iter in 0..80 {
                    // Always mutate RoomState first, extract owned snapshot, DROP rooms lock before DB access.
                    let room_id = {
                        let mut rooms = rs.rooms.lock().unwrap();
                        let room = rooms.get_mut("lock-room").unwrap();
                        room.meta.repeat_mode = if (worker + iter) % 2 == 0 {
                            "all".to_string()
                        } else {
                            "off".to_string()
                        };
                        room.meta.id.clone()
                    };
                    if let Ok(conn) = db.writer() {
                        let _ = conn.query_row("SELECT 1 FROM sqlite_master LIMIT 1", [], |row| {
                            row.get::<_, i64>(0)
                        });
                    }
                    if let Ok(reader) = db.reader() {
                        let _ = reader.query_row("SELECT ?1", [room_id], |row| {
                            row.get::<_, String>(0)
                        });
                    }
                }
            }));
        }

        for h in handles {
            h.join().expect("lock ordering worker panicked");
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn test_room_auto_play_queue_toggle_and_manual_pause_guard() {
        let dir = std::env::temp_dir().join(format!(
            "omni_room_apq_test_{}_{}",
            std::process::id(),
            uuid::Uuid::new_v4()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let db = crate::db::DbState::open(&dir.join("library.db"), 2).unwrap();
        {
            let conn = db.writer().unwrap();
            let _ = conn.execute("INSERT OR IGNORE INTO artists (id, name) VALUES ('a1', 'Artist')", []);
            let _ = conn.execute("INSERT OR IGNORE INTO albums (id, title, artist_id) VALUES ('al1', 'Album', 'a1')", []);
            let _ = conn.execute(
                "INSERT OR IGNORE INTO tracks (id, title, album_id, duration, file_path, source_type) VALUES ('t1', 'Song 1', 'al1', 180, '/tmp/s1.mp3', 'file')",
                [],
            );
            let _ = conn.execute(
                "INSERT OR IGNORE INTO tracks (id, title, album_id, duration, file_path, source_type) VALUES ('t2', 'Song 2', 'al1', 200, '/tmp/s2.mp3', 'file')",
                [],
            );
        }

        let state = RoomState::new();
        let ctx = RoomCtx::Headless {
            db: Some(&db),
            emit: None,
        };

        // 1. Default auto_play_queue = false: adding a track preloads paused.
        let created_off = room_create_ctx(
            ctx, &state, "Idle Off".into(), None, None, None, None, None,
            Some("owner-1".into()), Some("Owner".into()), None, None, None, None,
            Some(false), None, None, None,
        ).await.unwrap();
        room_queue_add_ctx(
            ctx, &state, created_off.room_id.clone(), "t1".into(),
            Some("owner-1".into()), Some(created_off.member_token.clone()), None,
        ).await.unwrap();
        {
            let rooms = state.rooms.lock().unwrap();
            let r = rooms.get(&created_off.room_id).unwrap();
            assert!(!r.meta.auto_play_queue);
            assert!(!r.playback.is_playing);
            assert!(r.playback.preloaded_from_queue);
            assert_eq!(r.playback.queue.len(), 1);
        }

        // 2. Toggling auto_play_queue = true via room_update immediately promotes & starts playback.
        room_update_ctx(
            ctx, &state, created_off.room_id.clone(),
            None, None, None, None, None, None, None,
            Some("owner-1".into()), Some(created_off.member_token.clone()),
            None, None, None, Some(true), None, None, None,
        ).await.unwrap();
        {
            let rooms = state.rooms.lock().unwrap();
            let r = rooms.get(&created_off.room_id).unwrap();
            assert!(r.meta.auto_play_queue);
            assert!(r.playback.is_playing);
            assert!(!r.playback.preloaded_from_queue);
            assert!(r.playback.queue.is_empty());
        }
        {
            let conn = db.reader().unwrap();
            let count: i64 = conn
                .query_row(
                    "SELECT COUNT(*) FROM room_queue WHERE room_id = ?1",
                    [&created_off.room_id],
                    |row| row.get(0),
                )
                .unwrap();
            assert_eq!(count, 0, "popped auto-play track must not remain orphaned in room_queue");
        }

        // 3. With auto_play_queue = true from creation, adding a track starts playing immediately.
        let created_on = room_create_ctx(
            ctx, &state, "Auto On".into(), None, None, None, None, None,
            Some("owner-2".into()), Some("Owner".into()), None, None, None, None,
            Some(true), None, None, None,
        ).await.unwrap();
        room_queue_add_ctx(
            ctx, &state, created_on.room_id.clone(), "t1".into(),
            Some("owner-2".into()), Some(created_on.member_token.clone()), None,
        ).await.unwrap();
        {
            let rooms = state.rooms.lock().unwrap();
            let r = rooms.get(&created_on.room_id).unwrap();
            assert!(r.playback.is_playing);
            assert!(!r.playback.preloaded_from_queue);
            assert!(r.playback.queue.is_empty());
        }

        // 4. Manual pause must NOT be overridden when another song is added.
        {
            let mut rooms = state.rooms.lock().unwrap();
            let r = rooms.get_mut(&created_on.room_id).unwrap();
            r.playback.is_playing = false;
            r.playback.preloaded_from_queue = false;
            r.playback.position_seconds = 12.0;
        }
        room_queue_add_ctx(
            ctx, &state, created_on.room_id.clone(), "t2".into(),
            Some("owner-2".into()), Some(created_on.member_token.clone()), None,
        ).await.unwrap();
        {
            let rooms = state.rooms.lock().unwrap();
            let r = rooms.get(&created_on.room_id).unwrap();
            assert!(!r.playback.is_playing, "must not unpause manually paused track");
            assert_eq!(r.playback.queue.len(), 1);
        }

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn test_room_request_note_persists_through_auto_approve_queue_and_playback() {
        let dir = std::env::temp_dir().join(format!(
            "omni_room_note_test_{}",
            uuid::Uuid::new_v4()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let db_path = dir.join("library.db");
        let db = crate::db::DbState::open(&db_path, 2).unwrap();
        {
            let conn = db.writer().unwrap();
            crate::db::init_db(&conn).unwrap();
            conn.execute(
                "INSERT INTO artists (id, name) VALUES ('art-1', 'Test Artist')",
                [],
            )
            .unwrap();
            conn.execute(
                "INSERT INTO albums (id, title, artist_id) VALUES ('alb-1', 'Test Album', 'art-1')",
                [],
            )
            .unwrap();
            conn.execute(
                "INSERT INTO tracks (id, title, album_id, duration, cover_url, file_path, source_type) VALUES ('t1', 'First Song', 'alb-1', 180, '', '/tmp/1.mp3', 'file')",
                [],
            )
            .unwrap();
            conn.execute(
                "INSERT INTO track_artists (track_id, artist_id) VALUES ('t1', 'art-1')",
                [],
            )
            .unwrap();
            conn.execute(
                "INSERT INTO tracks (id, title, album_id, duration, cover_url, file_path, source_type) VALUES ('t2', 'Second Song', 'alb-1', 200, '', '/tmp/2.mp3', 'file')",
                [],
            )
            .unwrap();
            conn.execute(
                "INSERT INTO track_artists (track_id, artist_id) VALUES ('t2', 'art-1')",
                [],
            )
            .unwrap();
        }

        let state = RoomState::new();
        let ctx = RoomCtx::Headless {
            db: Some(&db),
            emit: None,
        };

        let created = room_create_ctx(
            ctx,
            &state,
            "Cosmos Station".into(),
            None,
            None,
            None,
            None,
            None,
            Some("owner-1".into()),
            Some("Host".into()),
            None,
            None,
            None,
            None,
            Some(true),
            Some("approval".into()),
            None,
            None,
        )
        .await
        .unwrap();

        let guest = room_join_ctx(
            ctx,
            &state,
            created.room_id.clone(),
            None,
            Some("Bàn 5".into()),
            Some("guest-5".into()),
            Some("127.0.0.1".into()),
            None,
            None,
            None,
        )
        .await
        .unwrap();
        let guest_token = guest["member_token"].as_str().unwrap().to_string();

        // 1. Guest requests t1 in approval mode with a note, then owner approves it.
        let req_res = room_request_add_ctx(
            ctx,
            &state,
            created.room_id.clone(),
            "t1".into(),
            Some("Chúc mừng sinh nhật bàn 5!".into()),
            Some("guest-5".into()),
            Some(guest_token.clone()),
            None,
        )
        .await
        .unwrap();
        let req_id = req_res["request_id"].as_str().unwrap().to_string();
        room_request_approve_ctx(
            ctx,
            &state,
            created.room_id.clone(),
            req_id,
            None,
            None,
            Some("owner-1".into()),
            Some(created.member_token.clone()),
            None,
        )
        .await
        .unwrap();

        {
            let rooms = state.rooms.lock().unwrap();
            let r = rooms.get(&created.room_id).unwrap();
            let track = r.playback.track.as_ref().unwrap();
            assert_eq!(track["note"].as_str(), Some("Chúc mừng sinh nhật bàn 5!"));
            assert_eq!(track["requester_name"].as_str(), Some("Bàn 5"));
        }

        // 2. Owner switches policy to auto; guest requests t2 with a note -> goes straight into queue.
        room_update_ctx(
            ctx,
            &state,
            created.room_id.clone(),
            None,
            None,
            None,
            None,
            None,
            None,
            None,
            Some("owner-1".into()),
            Some(created.member_token.clone()),
            None,
            None,
            None,
            None,
            Some("auto".into()),
            None,
            None,
        )
        .await
        .unwrap();
        let auto_res = room_request_add_ctx(
            ctx,
            &state,
            created.room_id.clone(),
            "t2".into(),
            Some("  Tặng cả quán buổi tối  ".into()),
            Some("guest-5".into()),
            Some(guest_token),
            None,
        )
        .await
        .unwrap();
        assert_eq!(auto_res["status"].as_str(), Some("approved_auto"));

        // 3. Verify room_list_from_state + room_get_by_name_from_state + SQLite reload preserve note & requester_name.
        let listed = room_list_from_state(&state, None).unwrap();
        assert!(listed[0].is_playing);
        assert_eq!(listed[0].current_track_id.as_deref(), Some("t1"));
        assert_eq!(listed[0].current_track_title.as_deref(), Some("First Song"));

        let fetched = room_get_by_name_from_state(&state, "cosmos station").unwrap();
        assert_eq!(fetched.playback.queue.len(), 1);
        assert_eq!(fetched.playback.queue[0].requester_name, "Bàn 5");
        assert_eq!(fetched.playback.queue[0].note, "Tặng cả quán buổi tối");

        let reloaded = RoomState::new();
        {
            let conn = db.reader().unwrap();
            reloaded.load_from_db(&conn).unwrap();
        }
        let reloaded_room = room_get_by_name_from_state(&reloaded, "COSMOS").unwrap();
        assert_eq!(reloaded_room.playback.queue.len(), 1);
        assert_eq!(reloaded_room.playback.queue[0].requester_name, "Bàn 5");
        assert_eq!(reloaded_room.playback.queue[0].note, "Tặng cả quán buổi tối");
        assert_eq!(
            reloaded_room.playback.track.as_ref().unwrap()["note"].as_str(),
            Some("Tặng cả quán buổi tối")
        );

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn test_room_player_audit_previous_play_seek_and_membership_err_code() {
        // 1. Membership errors must classify as PermissionDenied (403), never Unauthenticated (401).
        let err_info = crate::connectors::ngc_from_domain_err(
            "Authentication required: device 'mobile-1' is not a member of room".to_string(),
        );
        assert_eq!(err_info.code, gap_core::error::NgcErrorCode::PermissionDenied);

        let err_tok = crate::connectors::ngc_from_domain_err(
            "Invalid or missing room member token".to_string(),
        );
        assert_eq!(err_tok.code, gap_core::error::NgcErrorCode::PermissionDenied);

        // 2. step_previous_track restarting current track (pos > 3.0) starts clock immediately.
        let state = RoomState::new();
        let ctx = RoomCtx::Headless {
            db: None,
            emit: None,
        };
        let created = room_create_ctx(
            ctx,
            &state,
            "Audit Room".into(),
            None,
            None,
            None,
            None,
            None,
            Some("owner-1".into()),
            Some("Host".into()),
            None,
            None,
            None,
            None,
            Some(false),
            None,
            None,
            None,
        )
        .await
        .unwrap();

        {
            let mut rooms = state.rooms.lock().unwrap();
            let room = rooms.get_mut(&created.room_id).unwrap();
            let dup = QueueEntry {
                id: "trk-1".into(),
                track_id: "trk-1".into(),
                position: 0,
                added_by: "guest".into(),
                added_at: 1000,
                requester_name: String::new(),
                note: String::new(),
                title: "Song 1".into(),
                artist: "Artist".into(),
                duration: 180,
                cover_url: String::new(),
                file_path: None,
                source_type: None,
                video_id: None,
            };
            room.playback.track = Some(RoomPlayback::track_json_from_entry(&dup));
            room.playback.queue = vec![dup];
            room.playback.preloaded_from_queue = false;
            room.playback.is_playing = true;
            room.playback.position_seconds = 10.0;
            room.playback.started_at = Some(Instant::now());
            room.playback.loading_deadline = None;

            room.step_previous_track(None);
            assert_eq!(room.playback.position_seconds, 0.0);
            assert!(
                room.playback.started_at.is_some(),
                "restarting active track must keep server clock running"
            );
            assert!(
                room.playback.loading_deadline.is_none(),
                "restarting active track must not freeze clock for 8s"
            );

            // Prepare for room_play_ctx duplicate queue[0] preservation test
            room.playback.is_playing = false;
            room.playback.started_at = None;
            room.playback.position_seconds = 0.0;
            room.playback.preloaded_from_queue = false;
        }

        // 3. room_play_ctx must NOT pop queue[0] when preloaded_from_queue == false.
        room_play_ctx(
            ctx,
            &state,
            created.room_id.clone(),
            Some("owner-1".into()),
            Some(created.member_token.clone()),
            None,
        )
        .await
        .unwrap();
        {
            let rooms = state.rooms.lock().unwrap();
            let room = rooms.get(&created.room_id).unwrap();
            assert_eq!(
                room.playback.queue.len(),
                1,
                "explicitly queued duplicate of active track must be preserved"
            );
        }

        // 4. room_seek_ctx rejects non-finite positions and clamps past duration.
        assert!(room_seek_ctx(
            ctx,
            &state,
            created.room_id.clone(),
            f64::NAN,
            Some("owner-1".into()),
            Some(created.member_token.clone()),
            None,
        )
        .await
        .is_err());
        assert!(room_seek_ctx(
            ctx,
            &state,
            created.room_id.clone(),
            f64::INFINITY,
            Some("owner-1".into()),
            Some(created.member_token.clone()),
            None,
        )
        .await
        .is_err());
        room_seek_ctx(
            ctx,
            &state,
            created.room_id.clone(),
            999.0,
            Some("owner-1".into()),
            Some(created.member_token.clone()),
            None,
        )
        .await
        .unwrap();
        {
            let rooms = state.rooms.lock().unwrap();
            let room = rooms.get(&created.room_id).unwrap();
            assert_eq!(room.playback.position_seconds, 180.0);
        }
    }
}
