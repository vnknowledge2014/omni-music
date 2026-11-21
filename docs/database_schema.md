# Omni Music Database & Persistence Schema

**Omni Music** (`src-tauri/src/db.rs`) uses a normalized **SQLite** database (`library.db`) running in **Write-Ahead Logging (`WAL`)** mode, paired with a concurrent **`ReadOnlyPool`** (`DEFAULT_READ_POOL_SIZE = 4`) and two **FTS5** full-text virtual tables. Alongside `library.db`, the **Graph Agent Protocol (`GAP 0.1.0-rc.1`)** gateway (`src-tauri/src/gap_gateway/stores.rs`) maintains **4 isolated SQLite WAL databases** in `{app_data_dir}/gap/` (`context.db`, `tasks.db`, `audit.db`, `idempotency.db`) so GAP engine mutations and audit trails never contend with audio library queries. Application-level preferences and secrets are stored alongside SQLite in `settings.json` (`src-tauri/src/app_settings.rs`), the OS Keychain (`src-tauri/src/secrets.rs`), and `{app_data_dir}/gap/approval_ed25519.key`.

---

## 1. Concurrency Model: WAL Writer + `ReadOnlyPool`

`DbState` (`src-tauri/src/db.rs`) separates write serialization from concurrent reads:
- **Primary Writer (`DbState::conn: Mutex<Connection>`)**: Configured with `PRAGMA journal_mode = WAL`, `PRAGMA foreign_keys = ON`, `PRAGMA synchronous = NORMAL`, `PRAGMA temp_store = MEMORY`, `PRAGMA cache_size = -20000` (~20 MB), and `PRAGMA wal_autocheckpoint = 1000`.
- **Concurrent Readers (`DbState::readers: ReadOnlyPool`)**: Pool of `4` connections opened with `SQLITE_OPEN_READ_ONLY | SQLITE_OPEN_URI`, `PRAGMA query_only = ON`, and `PRAGMA busy_timeout = 5000`. `ReadOnlyPool::acquire()` performs an opportunistic lock-free `try_lock()` scan before falling back to round-robin locking, ensuring background library scans, chromaprint workers, and AI writes never stall UI/LAN read queries.

---

## 2. Schema Inventory (22 Tables + 2 FTS5 Virtual Tables + 1 View)

### 2.1 Music Library, Deduplication & Playback Domain (10 Tables + 1 FTS5)

```mermaid
erDiagram
    ARTISTS {
        text id PK
        text name UK
    }

    ALBUMS {
        text id PK
        text title
        text artist_id FK
        integer year
        text cover_url
    }

    TRACKS {
        text id PK
        text title
        text album_id FK
        integer duration
        text file_path
        text cover_url
        text genre
        text source_type "file | stream"
        text video_id
        text fingerprint
        text fingerprint_status "pending | done | failed"
        integer is_favorite
        integer play_count
    }

    TRACK_LYRICS {
        text track_id PK
        text title
        text artist
        text lrc_content
        text source
        integer synced_at
    }

    TRACK_SOURCES {
        text track_id PK_FK
        text file_path PK_UK
    }

    TRACK_ARTISTS {
        text track_id PK_FK
        text artist_id PK_FK
    }

    PLAYLISTS {
        text id PK
        text name
        text description
        text cover_url
        integer created_at
    }

    PLAYLIST_TRACKS {
        text playlist_id PK_FK
        text track_id PK_FK
        integer position
    }

    PLAYBACK_HISTORY {
        integer id PK
        text track_id FK
        integer played_at
    }

    LIBRARY_FOLDERS {
        text id PK
        text path UK
    }

    ARTISTS ||--o{ ALBUMS : "artist_id"
    ALBUMS ||--o{ TRACKS : "album_id"
    TRACKS ||--o{ TRACK_ARTISTS : "track_id"
    ARTISTS ||--o{ TRACK_ARTISTS : "artist_id"
    TRACKS ||--o{ TRACK_SOURCES : "deduped files"
    PLAYLISTS ||--o{ PLAYLIST_TRACKS : "playlist_id"
    TRACKS ||--o{ PLAYLIST_TRACKS : "track_id"
    TRACKS ||--o{ PLAYBACK_HISTORY : "track_id"
    TRACKS ||--o| TRACK_LYRICS : "track_id"
```

| Object | Type | Purpose & Key Constraints |
|---|---|---|
| `artists` | Table | Normalized canonical artist entities (`UNIQUE(name)`). |
| `albums` | Table | Normalized albums (`UNIQUE(title, artist_id)`, `year INTEGER` populated from physical tags via `scanner.rs`, `ON DELETE CASCADE`). |
| `tracks` | Table | Core track catalog supporting both local files (`source_type = 'file'`) and YouTube streams (`source_type = 'stream'`, `file_path = 'yt:<video_id>'`), plus Chromaprint `fingerprint` / `fingerprint_status`, `is_favorite`, and `play_count`. **Foreign Key Invariant**: Recommendation tracks returned by `youtube_mix` are explicitly persisted into `tracks` via `persist_mix_tracks` (`src-tauri/src/streamer.rs:841`) using `db::insert_track`, ensuring foreign-keyed features (`playback_history`, `favorites`, `playlist_tracks`, `convert_stream_to_download`) never suffer foreign-key constraint violations. |
| `track_lyrics` | Table | Persistent synced and AI-aligned LRC lyrics storage (`PRIMARY KEY (track_id)`). Schema: `track_id TEXT PRIMARY KEY`, `title TEXT`, `artist TEXT`, `lrc_content TEXT NOT NULL`, `source TEXT NOT NULL`, `synced_at INTEGER NOT NULL`. Indexed by `idx_track_lyrics_title_artist ON track_lyrics(title, artist)`. Atomic UPSERT preserves metadata via `COALESCE(excluded.title, track_lyrics.title)`. Guarantees lyrics survive "Clear Cache" operations, shares synchronized lyrics over LAN Web clients, and prioritizes local `.lrc` sidecar files in read-only mode without mutating user directories. |
| `track_sources` | Table | Maps acoustically identical local files (`UNIQUE(file_path)`) onto a single canonical `track_id`. |
| `track_artists` | Table | Many-to-many junction linking featured/collaborating artists to `tracks`. |
| `playlists` | Table | User and AI-curated playlists with `description`, `cover_url`, and Unix `created_at`. |
| `playlist_tracks` | Table | Ordered playlist membership (`PRIMARY KEY (playlist_id, track_id)`, `UNIQUE(playlist_id, position)`). |
| `playback_history` | Table | Chronological listening log indexed by `idx_playback_history_time (played_at DESC)`. |
| `library_folders` | Table | Watched local filesystem directories (`UNIQUE(path)`) enforced as canonical roots for `omni://` and `GET /api/file?path=...` serving. |
| `tracks_fts` | **FTS5** | Virtual full-text index over `(title, artist, album, genre)` using `porter unicode61 remove_diacritics 1`, kept in sync automatically via triggers `tracks_ai_fts`, `tracks_ad_fts`, and `tracks_au_fts`. |

---

### 2.2 AI Agent, Memory, Trajectory, Undo, EQ & Pairing Domain (9 Tables + 1 FTS5 + 1 View)

```mermaid
erDiagram
    CHAT_SESSIONS {
        text id PK
        text title
        integer updated_at
        text owner_device_id "default 'desktop'"
    }

    CHAT_MESSAGES {
        text id PK
        text session_id FK
        text role
        text content
        integer created_at
        text metadata_json
    }

    AGENT_MEMORY {
        text id PK
        text type "fact | preference | reasoning | tool_guidance | summary"
        text content
        integer created_at
    }

    AGENT_TRAJECTORY_EVENTS {
        integer id PK
        text session_id
        text turn_id
        integer seq
        text event_type
        text payload_json
        integer created_at
    }

    AGENT_UNDO_LOG {
        integer id PK
        text session_id
        text action_kind
        text description
        text undo_payload_json
        integer undone
        integer created_at
    }

    PAIRED_DEVICES {
        text id PK
        text name
        text token_hash
        text permission_level "read | playback | write"
        integer created_at
        integer last_seen_at
    }

    STREAM_MATCHES {
        text video_id PK
        text track_id FK
        real offset_seconds
        integer created_at
    }

    EQ_PRESETS {
        text id PK
        text name
        text gains "JSON [f32; 10]"
        integer is_custom
    }

    TRACK_EQ_CACHE {
        text track_id PK
        text bands "JSON [f32; 10]"
        integer created_at
    }

    CHAT_SESSIONS ||--o{ CHAT_MESSAGES : "session_id"
    CHAT_SESSIONS ||--o{ AGENT_TRAJECTORY_EVENTS : "session_id"
    CHAT_SESSIONS ||--o{ AGENT_UNDO_LOG : "session_id"
```

| Object | Type | Purpose & Key Constraints |
|---|---|---|
| `chat_sessions` | Table | Persistent conversation threads across Desktop UI, Café Guest browsers, and `OmniMusicCLI`. **Invariants**: (1) *Per-device multi-tenant isolation (`owner_device_id`)*: `owner_device_id TEXT NOT NULL DEFAULT 'desktop'` scopes every session to its originating device (`'desktop'` for local Tauri IPC / admin default, or unique browser `deviceId()` for Web/Guest clients). `verify_chat_session_ownership` and `resolve_chat_caller_device` reject non-`write` HTTP callers attempting to access another device's session or spoof reserved `'desktop'` / empty `device_id` with `403 Forbidden`; (2) *Lazy creation*: Created on demand via `create_chat_session_scoped` / `save_chat_message_scoped`; (3) *A2A isolation*: `A2A_DEFAULT_SESSION_ID = "omni-a2a-default-session"` isolates automated CLI/A2A turns from personal UI chat histories; (4) *Auto-title*: `update_chat_session_title_if_default` extracts up to 48 characters from the first user prompt (skipping `[SYSTEM_EVENT]`) whenever `title` is NULL, empty, or `'New Session'`. |
| `chat_messages` | Table | Individual user/assistant/tool messages (`ON DELETE CASCADE`, optional `metadata_json`). **Invariants**: (1) *Sliding-window turn-pair pruning*: Pruned using even turn-pair window `keep_last = 6` via `delete_old_chat_messages` (`src-tauri/src/db.rs:1820`); (2) *Orphan agent cleanup*: In `delete_old_chat_messages` (`db.rs:1831–1861`), if the oldest remaining message in the retained window has `role == "agent"`, it is pruned to maintain strict alternating `user -> agent` context. |
| `agent_memory` | Table | Long-term vectorless RAG facts, user preferences, Experience Reflector lessons, and Dream Consolidation summaries. **Invariant**: Durable knowledge retention strictly discards transient UI state (current tab, repeat/shuffle mode, temporary empty lists) and test/probe artifacts (`Probe*`, `ClaudeTest`) during summarization (`agent.rs:5480–5501`) and Dream Consolidation (`agent.rs:5587–5642`), retaining only long-term user preferences, audio gear, and EQ tastes. |
| `agent_memory_fts` | **FTS5** | Virtual FTS5 index over `agent_memory(content)` (`porter unicode61 remove_diacritics 1`), maintained by `agent_memory_ai_fts`, `agent_memory_ad_fts`, and `agent_memory_au_fts`. |
| `agent_trajectory_events` | Table | Append-only per-turn execution log (`idx_trajectory_session (session_id, id ASC)`) mirroring tool calls and reasoning steps between `OmniMusicCLI` and Desktop UI. |
| `agent_undo_log` | Table | Cordis 2-phase reversible action journal (`idx_undo_log_active (undone, id DESC)`) storing pre-mutation SQLite + physical `lofty` audio tag snapshots (`undo_payload_json`). |
| `paired_devices` | Table | Authorized LAN / CLI / MCP clients storing SHA-256 `token_hash` (never raw bearer tokens) and RBAC `permission_level` (`read`, `playback`, `write`). |
| `devices` | **View** | Compatibility SQLite view (`SELECT id, name, name AS device_name, token_hash, permission_level, created_at, last_seen_at FROM paired_devices`). |
| `stream_matches` | Table | Persistent cache mapping YouTube `video_id` -> local `track_id` + `offset_seconds` so Chromaprint lossless hot-swaps do not re-fingerprint across restarts. |
| `eq_presets` | Table | Custom and imported AutoEQ 10-band gain profiles (`gains` JSON array). |
| `track_eq_cache` | Table | Cached per-track 10-band AI Smart EQ curves (`idx_track_eq_cache_created (created_at DESC)`). |

---

### 2.3 Collaborative Listening Rooms & Café Multi-Tenant Domain (3 Tables + Ephemeral In-Memory Membership)

```mermaid
erDiagram
    ROOMS {
        text id PK
        text name
        text description
        text visibility "public | private"
        text password_hash "nullable bcrypt hash"
        text owner_device_id
        text owner_name
        text cover_url
        integer max_members "0 = unlimited"
        text playback_mode "sync | jukebox"
        integer created_at
        integer is_pinned "0 | 1 (write-only cafe rooms)"
        text repeat_mode "off | all | one"
        integer sync_volume "0 = independent headphone | 1 = shared"
        text request_policy "approval | auto | off"
        text creator_device_id
        text creator_secret_hash "nullable sha256/bcrypt hash"
        text linked_playlist_id
    }

    ROOM_QUEUE {
        text room_id PK_FK
        integer position PK
        text track_id FK
        text added_by
        integer added_at
    }

    ROOM_REQUESTS {
        text id PK
        text room_id FK
        text track_id FK
        text requested_by
        text requester_name
        text note
        text upvotes_json "JSON string[]"
        integer created_at
    }

    ROOMS ||--o{ ROOM_QUEUE : "room_id"
    TRACKS ||--o{ ROOM_QUEUE : "track_id"
    ROOMS ||--o{ ROOM_REQUESTS : "room_id"
    TRACKS ||--o{ ROOM_REQUESTS : "track_id"
```

| Object | Type | Purpose & Key Constraints |
|---|---|---|
| `rooms` (**Table 20**) | Table | Persistent collaborative & café listening room metadata (`id TEXT PRIMARY KEY`, `name`, `description`, `visibility`, `password_hash`, `owner_device_id`, `owner_name`, `cover_url`, `max_members`, `playback_mode`, `created_at`, plus Room v2 columns `is_pinned INTEGER NOT NULL DEFAULT 0`, `repeat_mode TEXT NOT NULL DEFAULT 'off'`, `sync_volume INTEGER NOT NULL DEFAULT 0`, `request_policy TEXT NOT NULL DEFAULT 'approval'`, `creator_device_id TEXT NOT NULL DEFAULT ''`, `creator_secret_hash TEXT`, `linked_playlist_id TEXT`). Private room `password_hash` is stored as a `bcrypt` hash and `creator_secret_hash` as `"sha256:<hex>"` (with legacy `bcrypt` fallback), both marked `#[serde(skip_serializing)]`. Mutable live via `room_update` (`room-meta-changed` SSE). Only `"write"` callers can create, modify, or delete `is_pinned = 1` rooms. |
| `room_queue` (**Table 21**) | Table | Ordered shared room playback queue (`PRIMARY KEY (room_id, position)`, `FOREIGN KEY (room_id) REFERENCES rooms(id) ON DELETE CASCADE`, `FOREIGN KEY (track_id) REFERENCES tracks(id) ON DELETE CASCADE`), indexed by `idx_room_queue_room ON room_queue(room_id)`. Rehydrated on startup via multi-artist `track_artists` + `artists` SQL join (`GROUP_CONCAT(a.name, ', ')` + `file_path`, `source_type`, `video_id`) and synchronized atomically across queue mutations, `repeat_mode = 'all'` cycling, `room_skip`, and `room_previous` history restoration. |
| `room_requests` (**Table 22**) | Table | Pending song request & patron upvote queue (`id TEXT PRIMARY KEY`, `room_id TEXT NOT NULL`, `track_id TEXT NOT NULL`, `requested_by TEXT NOT NULL`, `requester_name TEXT NOT NULL DEFAULT ''`, `note TEXT NOT NULL DEFAULT ''`, `upvotes_json TEXT NOT NULL DEFAULT '[]'`, `created_at INTEGER NOT NULL`, with `ON DELETE CASCADE` on `rooms(id)` and `tracks(id)` + `idx_room_requests_room`). Enforces `MAX_PENDING_REQUESTS_PER_USER = 5` spam protection, automatic upvote deduplication on duplicate `track_id`, and `(upvotes_count DESC, created_at ASC)` ordering. |
| `room_members` *(Ephemeral)* | **In-Memory Only** (`RoomState`) | **Intentionally ephemeral in-memory state** (`HashMap<String, RoomMember>` inside `src-tauri/src/room.rs`, **not** a SQLite table). Tracks live connected participants (`device_id`, `device_name`, `role: "owner" \| "dj" \| "listener"`, `joined_at`, `last_seen_at`, and `#[serde(skip_serializing)] member_secret: String` UUID v4 for constant-time anti-spoofing). Maintained via `25s` client heartbeats (`room_heartbeat`), `pagehide` keepalive leave beacons, and a `15s` `sweep_stale_members` reaper (`MEMBER_STALE_TIMEOUT_SECS = 90`) that triggers deterministic auto-succession for non-pinned rooms while keeping pinned café rooms immune to ownership transfer and `EMPTY_ROOM_TIMEOUT = 7200s` (`2h`) eviction. |

---

### 2.4 Graph Agent Protocol (`GAP 0.1.0-rc.1`) Durable Stores (`{app_data_dir}/gap/`)

Opened by `OmniGapStores` (`src-tauri/src/gap_gateway/stores.rs`), the GAP runtime isolates protocol bookkeeping across **4 separate SQLite WAL files** so independent writers never contend with each other or with `library.db`:

| Database File | Backing Store Type (`gap-store`) | Purpose & Key Invariants |
|---|---|---|
| `{app_data_dir}/gap/context.db` | `SqliteContextStore` | Semantic memory & context graph nodes supporting `SUPERSEDES` lineage edges for optimistic Dream consolidation alongside `agent_memory`. |
| `{app_data_dir}/gap/tasks.db` | `SqliteTaskStore` | Durable `TaskEngine` state (`Working`, `InputRequired` for human approval pauses, `Completed`, `Failed`, `Canceled`) for long-running background operations (scans, downloads, lyric alignment). |
| `{app_data_dir}/gap/audit.db` | `SqliteAuditLog` | Append-only GAP execution and Cedar authorization audit trail. |
| `{app_data_dir}/gap/idempotency.db` | `SqliteIdempotencyStore` | Mutation deduplication store preventing duplicate side effects across retries using request `Idempotency-Key` headers. |

---

## 3. Non-SQLite Configuration & Secret Storage (`app_settings`, Tokens, Ed25519 Key & Keychain)

To keep sensitive credentials out of SQLite dumps and FTS indexes, shared backend configuration, signing keys, and tokens are stored outside `library.db`:
- **`app_settings` (`{app_data_dir}/settings.json` via `src-tauri/src/app_settings.rs`)**: Persists shared `AgentSettings` (`agent_model`, `api_base_url`, `lan_access`, `guest_access_enabled` defaulting to `true`, `use_system_one` defaulting to `false`, and optional `system_one_url` defaulting to `http://127.0.0.1:8788/v1/systemone`) so both Desktop and Web/LAN hosts resolve identical LLM and network configuration. When local System-1 Laya is enabled, `system_one_daemon.rs` materializes `{app_data_dir}/laya/laya_daemon.mjs`, `daemon.log`, and the lazy ONNX cache directory `{app_data_dir}/laya/model/`. Per-client UI preferences (theme, locale, crossfade, Smart Auto-EQ toggle, room `member_token`/`creator_token`, and `omni_saved_room_presets`) are stored in client `localStorage`.
- **Master & Café Guest Bearer Tokens (`{app_data_dir}/server_token` & `{app_data_dir}/guest_token` via `src-tauri/src/server.rs`)**: Provisioned with `0600` POSIX permissions. `server_token` grants admin `"write"` access; `guest_token` (rotatable via Desktop-only `rotate_guest_token` and toggleable via `set_guest_access`) grants isolated `"read"` access + per-room Guest Room participation (`is_guest_room_command`) without touching café playlists or the main speaker.
- **GAP Ed25519 Approval Signing Key (`{app_data_dir}/gap/approval_ed25519.key` via `src-tauri/src/gap_gateway/stores.rs`)**: Persistent 32-byte Ed25519 signing seed (`0600` POSIX permissions) used by the single-owner Desktop `ApprovalGate` (`four_eyes = false`) to cryptographically sign human confirmations (`ApprovalProof`) for irreversible mutations (`deleteTrack`, `deleteTrackPermanently`, `clearAgentMemories`).
- **OS Keychain & `0600` Secret Mirror (`src-tauri/src/secrets.rs`)**: Stores `llm_api_key` in the platform credential store (macOS Keychain / Windows Credential Manager / Secret Service) bounded by a `3s` `READ_TIMEOUT` worker thread, mirroring resolved keys to a `0600`-permissioned local secret file so unsigned dev rebuilds do not hang on macOS `SecurityAgent`. Setting `OMNI_DISABLE_KEYCHAIN=1` cleanly bypasses keystore and secret-file reads (`KeyStatus::NotConfigured`) for deterministic headless CI/test execution.
