# Omni Music Feature Workflows & Security Flows

This document details the core runtime workflows, concurrency invariants, and security boundaries in **Omni Music**.

In addition to conversational AI turns, Omni Music features a **native GAP CLI control plane** (`OmniMusicCLI v0.4.1` / `omnimusic ... --json` with **22 subcommands** including `omnimusic gap` [7 actions incl. `decide`] and a dual-mode stdio MCP server via `omnimusic mcp [--gap]`): direct operational commands (`playback`, `queue`, `library`, `search`, `download`, `spaces`, `playlists`, `undo`, `analyze`, `lyrics`, `eq`, `rooms` [27 actions], `trajectory`, `sessions`, `memories`, `events`, `doctor`, `pair`, `unpair`, `chat`, `gap`) communicate directly over `POST /graphql?op=...` + `Idempotency-Key`, `POST /graphql/stream`, and `POST /mcp` (`< 5ms` deterministic execution), bypassing LLM turn generation and token consumption entirely.

---

## 1. 5-Meta-Tool GAP AI Librarian, Pre-Routed Schema Discovery, Cedar + ApprovalGate & Lock-Free Dream OCC

Omni Music pairs a sub-millisecond calibrated **System-1** router (`system_one.rs`, `s1_transport.rs`) backed by unified `OmniS1Backend` (`Ollama`, `Gemini Decision 1`, `Jev/OpenJev`, and `@receptron/laya`) — handling zero-LLM fast-paths (`playback`, `library_search`, `queue`, 14-tab `navigate_ui`, `sleep_timer`, `toggle_favorite`, `open_space`, EQ presets, `list_rooms`), Top-12->5 discovery reranking, lyrics picking, and Smart EQ/track scoring — with a **5-Meta-Tool GAP `0.1.0-rc.1` (`v1.4.0`, Milestone M17, `78d355d`) System-2 Agent** (`agent.rs`, `agent_gap.rs`) featuring true token streaming (`agent-chat-delta` + `/ag-ui`), KV/prompt-cache prefix ordering, `Query.gap.pipeline`/`Mutation.gap.runPipeline` chaining, tool payload compaction, opt-in `RUN-108` `ResponseCache`, and opt-in Two-Tier Fast/Strong LLM routing over **7 Native Graph Connectors (`146` typed GAP-QL operations, `0` `JSON` scalars anywhere, `7/7` idempotency)** guarded by `policies/omni_music.cedar` (`OPS-056` `TransportOrigin` provenance + `omni_cedar_schema()`) and live `SessionRiskTracker` Rule-of-Two. Instead of injecting a 39-tool flat JSON schema into every prompt, Turn 1 pre-injects Top-5 Cedar-visible operations via `[GAP_RELEVANT_SCHEMA]` and exposes only **`gap_search`**, **`gap_describe`**, **`gap_query`**, **`gap_mutate`**, and **`gap_task`** (`gap_task` hidden from `read`-tier guests).

### Runtime Context & Execution Protections
- **Requester Device Binding, Client Action Targeting & `member_token` Privacy (`agent_gap.rs`, `librarian.rs`, `sync.rs`)**: Binds `caller.paired_device_id` to the requesting chat client's `device_id`, routes playback/EQ actions (`sync.clientPlaybackAction` -> `"agent-audio-eq"`) to the requester first without disturbing the desktop host when a guest/browser chats, tracks single-use `record_agent_room_token_grant`, redacts raw `member_token` values from LLM text, and emits `"agent-room-action"` and `"agent-navigate"` live UI events.
- **Live Player Context Reconciliation & Authoritative Recency Anchor**: Cross-device playback state is actively reconciled (`reconcile_live_player_context`) across LAN snapshots. Before generating LLM turns, `attach_live_player_recency_anchor` prepends `[LIVE_PLAYER_CONTEXT — AUTHORITATIVE RIGHT NOW OVER OLDER CHAT HISTORY]` to the prompt, eliminating recency-bias hallucinations over 20-turn chat histories.
- **Cedar Default-Deny, C1/C2 Guards, `TrustTier::T2` Spotlighting & Ed25519 `ApprovalGate`**: `OmniGapEngine` enforces Cedar (`omni_music.cedar`), `sanitize_graphql_inputs` C1/C2 checks on inline AST args/variables/defaults, and `<gap:untrusted>` spotlighting on `TrustTier::T2` `media` responses plus `<<UNTRUSTED_DATA>>` wrapping. System-1 evaluates single-sample prompt injection risk (`inj_logit` starting at `-3.0`, pattern shifts `+3.5`, threshold `inj_prob >= 0.50`); when suspected, `try_system_one_fast_path` is bypassed and `gap_mutate` / `gap_task` / T2 egress operations are quarantined. Destructive mutations (`deleteTrack`, `deleteTrackPermanently`, `clearAgentMemories`) pause at `ErrorCode::ApprovalRequired` and resume cleanly once signed with `{app_data_dir}/gap/approval_ed25519.key`.
- **Zero-API-Key 3-Tier `web_search` Pipeline**: `perform_web_search` cascades gracefully without requiring external API keys:
  1. *Tier 1 (DuckDuckGo HTML)*: Scrapes search snippets from `html.duckduckgo.com/html/`.
  2. *Tier 2 (Wikipedia MediaWiki API)*: Queries `vi.wikipedia.org` and `en.wikipedia.org` REST APIs.
  3. *Tier 3 (Headless Obscura DOM Fallback)*: Loads search targets into a dedicated single-threaded V8 isolate via `scrape_search_url`.
- **Real-Time Telemetry Events**: Emits `agent-tool-status` events (`phase: "start"` and `phase: "done"`) over Tauri events and SSE to deliver real-time progress to clients.

```mermaid
sequenceDiagram
    participant User as Desktop UI / OmniMusicCLI
    participant S1 as System-1 (system_one.rs + laya_daemon)
    participant Agent as GAP Agent (agent.rs + agent_gap.rs)
    participant Engine as OmniGapEngine + Cedar + ApprovalGate
    participant LLM as LLM Provider (Ollama / OpenAI / Anthropic)
    participant Conn as 7 Native Connectors (146 typed ops) & DBs

    User->>Agent: Prompt (Tauri gap_execute / POST /graphql / POST /ag-ui)
    Agent->>Agent: Reconcile live player context, attach recency anchor & bind paired_device_id
    Agent->>S1: Classify intent, evaluate inj_prob (>= 0.50) & build Top-5 [GAP_RELEVANT_SCHEMA]
    Agent->>Conn: Recall FTS5 memories & context.db nodes via ReadOnlyPool (non-blocking)
    loop Multi-Turn ReAct (5 GAP Meta-Tools)
        Agent->>LLM: Context + [GAP_RELEVANT_SCHEMA] + gap_search/describe/query/mutate/task
        LLM-->>Agent: Meta-tool call(s)
        Agent->>Engine: Cedar eval + C1/C2 AST checks + T2 Quarantine + ApprovalGate
        alt Injection / Unauthorized / Host-Desktop Gate
            Engine-->>Agent: 403 Forbidden (Cedar / Quarantine)
        else ApprovalRequired (deleteTrack / clearAgentMemories)
            Engine-->>User: Pause task -> wait Ed25519 ApprovalProof -> resume via idempotency_key
        else Permitted
            Agent-->>User: Emit agent-tool-status { phase: "start", tool }
            Engine->>Conn: Execute connector op (@compensate Undo snapshot if mutating)
            Note over Engine,Agent: Spotlight T2 media via <gap:untrusted> & <<UNTRUSTED_DATA>>
            Agent-->>User: Emit agent-tool-status { phase: "done", tool }
        end
    end
    Agent-->>User: Final response + redacted member_tokens + trajectory events
```

### Session Isolation & Event Flow Invariant
- **Per-Device Multi-Tenant Chat Session Ownership (`chat_sessions.owner_device_id`)**:
  - Desktop Tauri IPC operates on `owner_device_id = "desktop"`, preserving complete compatibility with the café owner's personal Desktop chat history.
  - Web/Guest HTTP clients pass their unique `deviceId()` (`chatDeviceId = () => isTauri() ? 'desktop' : deviceId()`). `verify_chat_session_ownership`, `resolve_chat_caller_device`, and `resolve_list_chat_owner` strictly reject non-`"write"` HTTP callers attempting to access another device's session or spoof reserved `"desktop"` / blank `device_id` with `403 Forbidden`.
  - **Guest Chat IP Rate Limiting (`10 req / 60s`)**: `ServerState::chat_limiter` (`IpRateLimiter`) caps non-`"write"` HTTP `agent_chat` calls to `10` requests per `60s` per peer IP (`429 Too Many Requests`), while exempting `"write"` / Desktop sessions. Furthermore, when `caller_perm == "read"`, `agent_chat_with_permission` withholds the café host's global `sync_snapshot` from `reconcile_live_player_context` and attaches the patron's own `currentRoom` context (`members_count`, `current_track`, `pending_requests_count`).
- **`A2A_DEFAULT_SESSION_ID = "omni-a2a-default-session"`**: All background CLI, external `"write"` HTTP, or un-sessioned admin AI turns are routed strictly into `omni-a2a-default-session` (whereas un-sessioned guest turns allocate a per-device UUID session owned by `caller_dev`). `omni-a2a-default-session` is hidden from the Desktop UI session switcher and filtered out of `get_latest_chat_session_id`.
- **Tool Event Session Contract**: Asynchronous tasks initiated by the AI (music downloading, Shazam recognition, metadata editing, delete confirmation, AI lyrics synchronization) explicitly attach `agent_session_id`. If `agent_session_id` is empty/missing (indicating manual user action on the UI), subsequent `[SYSTEM_EVENT]` follow-up LLM invocations are immediately aborted, preventing background LLM call storms and duplicate chat bubbles.
- **YouTube URL & Video ID Integrity Guard (`validate_download_url`)**:
  - Validates YouTube video ID regex `^[a-zA-Z0-9_-]{11}$` and playlist regex `^[a-zA-Z0-9_-]{12,}$`.
  - Detects and rejects placeholder tokens (`placeholder`, `fake_video_id`, `bittersweet_video_id`, `sample_id`), instructing the model to invoke `media.searchYoutube` first with the track title and artist.

### Lock-Free Optimistic Dream Consolidation
When `agent_memory` exceeds its consolidation threshold, a background Dream task compacts redundant memories without blocking playback or LAN requests:
1. Acquires a brief lock (<1 ms) to snapshot candidate rows and record their state, then **immediately drops the SQLite lock**. Transient UI state (current tab, repeat/shuffle mode, temporary empty lists) and test/probe artifacts (`Probe*`, `ClaudeTest`) are strictly filtered out during summarization and consolidation, preserving only durable user preferences and acoustic tastes.
2. Performs the slow `5–30s` LLM HTTP summarization call with **zero database locks held**.
3. Re-acquires the writer lock for `<1 ms` and commits the consolidated memory inside a transaction **only if** no concurrent memory mutations invalidated the snapshot (Optimistic Concurrency Control), pairing with `SqliteContextStore` (`{app_data_dir}/gap/context.db`) `SUPERSEDES` lineage edges.

---

## 2. PAKE v2 Zero-Cleartext Mutual-Auth WebSocket Pairing

Remote clients (`OmniMusicCLI`, LAN browsers) pair with the Desktop host using an 8-character Crockford Base32 secret code (`pairing.rs`) over `GET /api/pairing/ws` without ever transmitting any part of the pairing code over HTTP URLs or WebSocket frames.

```mermaid
sequenceDiagram
    participant Desktop as Desktop Host (Master Token)
    participant Server as pairing.rs (:37711)
    participant Client as OmniMusicCLI / LAN Client

    Desktop->>Server: POST /api/pairing/start (master server_token only)
    Server-->>Desktop: Return 8-char Crockford Base32 code (max 3 pending FIFO, 300s TTL)
    Note over Desktop,Client: User enters 8-char code into Client (hyphens stripped locally)

    Client->>Server: WS /api/pairing/ws -> Hello { client_nonce } (IpRateLimiter: 10 / 60s)
    Server-->>Client: Challenge { server_nonce }
    Note over Server,Client: Derive K = HKDF-SHA256("omnimusic-pair-v2", clean_code, "omnimusic-pair-v2|" || client_nonce || "|" || server_nonce)

    Client->>Server: Proof { client_proof: HMAC-SHA256(K, "client") } (deny_unknown_fields — ZERO cleartext code!)
    Server->>Server: Constant-time proof scan padded to 3 session slots
    alt Proof Invalid
        Server->>Server: record_failed_attempt() across ALL pending sessions (1..=3);<br/>immediately evict & lock any session reaching 5 failures
        Server-->>Client: Error { message, locked } (fail-closed)
    else Proof Valid
        Server->>Server: Issue scoped token (read | playback | write), store SHA-256 token_hash in paired_devices
        Server-->>Client: WrappedToken { server_proof: HMAC-SHA256(K, "server"), ciphertext, nonce, device_id, permission_level }
        Client->>Client: Constant-time verify server_proof & AES-256-GCM unwrap under HKDF("token-wrap", K)
    end
```

---

## 3. Progressive YouTube Streaming, Managed `ffmpeg` Lifecycle & Bounded Range Serving

```mermaid
graph TD
    A[Play Track Request] --> B{Source Type?}
    B -- Local File --> C[Serve via omni:// (4 MB MAX_PARTIAL_SLICE_SIZE)<br/>or GET /api/file?path=... (1 MiB 206 slices & 64 KB chunks)<br/>with canonical library_folders validation]
    B -- YouTube Stream --> D[streamer.rs: Kill & reap any prior ffmpeg Child in StreamerState]
    D --> E[yt-dlp stream URL resolution]
    E --> F[Spawn ffmpeg progressive transcode -> StreamBuffer]
    F --> G[Immediate AudioEngine playback / GET /api/stream?videoId=... relay]
    F --> H[worker.rs: Offline Chromaprint fingerprint check]
    H --> I{Match in Local DB / stream_matches?}
    I -- Yes --> J[Persist stream_matches + emit stream-upgrade-available]
    J --> K[Seamless hot-swap to local lossless file at exact timestamp]
```

- **Zero Orphan Transcoders**: `StreamerState` retains the active `ffmpeg` `std::process::Child` handle (`active_ffmpeg`) and deterministically kills + waits on it whenever the user skips tracks or starts a new stream.
- **Bounded Memory Envelope & CoreAudio Hibernation**: `GET /api/file` and `/api/stream` enforce bounded `1 MiB` (`MAX_MEDIA_RANGE_SLICE_SIZE`) `206 Partial Content` slices (`relay_unranged_via_ranged_chunks` + `64 KB` `ReaderStream` chunks), `StreamBuffer` promotes completed `.mp3.part` downloads into `promoted_registry` for seamless seek/replay handover, and `omni://` (`serve_local_file` in `lib.rs`) caps open-ended `Range: bytes=0-` slices at `4 MB` (`MAX_PARTIAL_SLICE_SIZE`). On macOS Desktop, `AudioEngine` uses **On-Demand `OutputStream` opening with `5s` CoreAudio idle hibernation** (plus `disable_macos_app_nap` in `lib.rs`) so paused/idle states hold `0.0%` background CPU/audio assertions.
- **Foreign Key Preservation for YouTube Mix**: Recommendation tracks returned by `youtube_mix` are explicitly persisted into the `tracks` table via `persist_mix_tracks` (`src-tauri/src/streamer.rs:841`), ensuring downstream relational constraints (`playback_history`, `favorites`, `playlist_tracks`, `convert_stream_to_download`) remain fully referentially intact without foreign key errors.

---

## 4. Two-Phase Cached Smart AI Auto-EQ

When Smart AI Auto-EQ is enabled (`src/lib/audio.svelte.ts` -> `get_cached_track_eq` via GAP `audio` connector + `analyze_eq` via GAP `media` / `commands/ai.rs` + `system_one.rs`):

```mermaid
sequenceDiagram
    participant UI as audio.svelte.ts
    participant Cache as audio.getCachedTrackEq (ReadOnlyPool)
    participant AI as media.analyzeEq (commands/ai.rs)
    participant S1 as System-1 (system_one.rs)
    participant LLM as Configured LLM (app_settings.rs)

    Note over UI: Phase 1 — Instant Zero-Lag Tuning
    UI->>UI: Apply trackEqMemoryCache or computeSystemOneHeuristic() immediately
    UI->>Cache: call('get_cached_track_eq', { trackId })
    alt SQLite track_eq_cache Hit
        Cache-->>UI: Stored 10-band curve -> 300ms cosine interpolation (Done)
    else Cache Miss -> Phase 2 (after 2.5s debounce if still on same track)
        UI->>AI: call('analyze_eq', { trackId, title, artist, genre })
        AI->>LLM: Resolve model via app_settings.rs & request 10-band curve
        AI->>S1: Compute calibrated compute_smart_eq_profile()
        AI->>AI: Blend 70% System-2 LLM + 30% System-1 curve (clamped [-12, +12] dB)
        AI->>Cache: Persist blended 10-band JSON into track_eq_cache
        AI-->>UI: Return refined curve -> 600ms smooth cosine interpolation
    end
```

---

## 5. Physical `lofty` Tag Snapshot & Cordis 2-Phase Undo

Mutating metadata tools (`fix_metadata`, `update_track_metadata`, batch tag cleanups) protect user files against irreversible tag loss via a two-phase snapshot-and-restore protocol:

```mermaid
sequenceDiagram
    participant Agent as Agent / Metadata Command
    participant Disk as Physical Audio File (lofty)
    participant Undo as agent_undo_log (SQLite)
    participant DB as tracks / albums / artists

    Agent->>Disk: Phase 1 — Read raw physical tags (title, artist, album, genre, year)
    Agent->>DB: Read current normalized row snapshot
    Agent->>Undo: Insert UndoLogEntry { undo_payload_json: physical + DB snapshot, undone: 0 }
    Agent->>Disk: Phase 2 — Write updated tags via lofty
    Agent->>DB: Update normalized tables (including albums.year) & FTS5

    Note over Agent,DB: On User / Agent Undo (undo_last_action)
    Agent->>Undo: Pop latest active UndoLogEntry (undone = 0)
    Agent->>Disk: Restore exact original physical tags (including original year / empty state)
    Agent->>DB: Restore normalized SQLite rows & mark UndoLogEntry undone = 1
```

---

## 6. Multi-Tier Lyrics Persistence & Web-Host Capability Guards

### 6.1 Multi-Tier Lyrics Engine Flow
1. **Tier 1 (Read-Only Sidecar `.lrc`)**: Inspects local filesystem alongside local audio file for matching `.lrc` or `.LRC`. Read-only operation — never writes foreign files into user music folders.
2. **Tier 2 (SQLite `track_lyrics` Table)**: Queries `get_track_lyrics(track_id)` or falls back to `get_track_lyrics_by_title_artist(title, artist)`. Persists AI-synced or manually edited lyrics via `save_track_lyrics` with atomic `COALESCE` metadata preservation. Survives Settings "Clear Cache" actions and is exposed over HTTP (`save_track_lyrics` permission `"write"`).
3. **Tier 3 (Online LRCLIB API & AI Alignment)**: Fetches synced LRC from LRCLIB; if missing, falls back to Whisper AI forced alignment (`stable-ts`) on Desktop.

### 6.2 Web-Host (`!isTauri()`) Capability Guards
- **Mini Player**: Gated behind `isTauri()`; hidden from `PlayerBar.svelte` and guarded in `App.svelte`.
- **Batch Delete**: Batch file deletion from disk is hidden from `MainView.svelte` on Web LAN.
- **Shazam Recognition**: Microphone Shazam recognition is hidden from sidebar navigation, tour steps, and settings order on Web LAN.
- **Lyrics Action Prompt**: Un-synced lyrics advisory banner is hidden on Web LAN when no actionable button is available.
- **SettingsView Lifecycle**: Moves initial loaders from top-level `$effect` to `onMount` and debounces `saveAgentSettings` only on actual user input modification, eliminating initial load request storms.

---

## 7. Collaborative Listening Rooms v2, Café Multi-Tenant Security & 4-Way Mutual Exclusion

Omni Music supports multi-listener **Collaborative & Café Listening Rooms** (`src-tauri/src/room.rs` + `src/lib/roomSync.svelte.ts`) across Desktop Tauri IPC, Café Guest QR Wi-Fi browsers (`:37711`), and remote HTTPS tunnels (**Cloudflare Tunnel**).

### 7.1 Café Guest Token QR, `member_token` Anti-Spoofing & Per-Room RBAC
- **Café Guest Token (`guest_token` + `SettingsView.svelte` Guest QR)**:
  - Stored in `{app_data_dir}/guest_token` (`0600`), toggleable via Desktop-only `set_guest_access` and rotatable via `rotate_guest_token` (guarded by `askHuman` confirmation).
  - Grants `"read"` permission (`get_auth_info` returns `{ permission: "read", is_guest: true }`) plus `is_guest_room_command` access to per-room `room_*` endpoints (excluding `room_save_as_playlist`).
  - On startup, `!isTauri()` awaits `get_auth_info` **before** calling `fetchSnapshot()`: when `is_guest === true`, `setGuestMode(true)` disables personal Spotify-Connect mirroring (`shouldMirror() == false`, `applyRemoteSnapshot` early-returns) and suppresses `publishSnapshot()`, ensuring café patrons listen on personal headphones independently without ever touching the café's main speaker or playlists.
- **Constant-Time `member_token` & `creator_token` Anti-Spoofing**:
  - `room_create` issues both a random UUID v4 `member_token` and a `creator_token` (stored only as a `bcrypt` `creator_secret_hash`); `room_join` issues a fresh `member_token`.
  - Every room mutation, queue/request action, heartbeat, and leave command validates `verify_member_token` via constant-time `member_secret_matches` (with `"write"` / Desktop IPC bypass), blocking public Wi-Fi `device_id` spoofing with `403 Forbidden`.
- **Song Requests, Patron Upvotes & Host Approval (`room_requests` — Table 22)**:
  - Rooms support `request_policy: 'approval' | 'auto' | 'off'` (broadcast live via `"room-meta-changed"`).
  - Under `'approval'`, `room_request_add` enforces `MAX_PENDING_REQUESTS_PER_USER = 5`, auto-deduplicates existing `track_id` requests into upvotes, and sorts by `(upvotes.len() DESC, created_at ASC)` (`"room-requests-changed"`).
  - `owner` / `dj` can approve (`room_request_approve` with `mode: "play_next" | "add_last"` and optional `"write"`-gated `save_to_playlist_id`) or reject (`room_request_reject`), while requesters can withdraw (`room_request_remove`) and vote (`room_request_vote`).
- **Pinned Café Rooms vs. 2-Hour Guest Rooms & Saved Presets**:
  - **Pinned Café Rooms (`is_pinned = true`, `"write"`-only)**: Immune to `EMPTY_ROOM_TIMEOUT = 7200s` (`2h`) cleanup and immune to guest ownership transfer; support `repeat_mode = 'all'` continuous all-day queue cycling (persisted to SQLite `room_queue`) and `room_previous` `50`-entry history stack (`position <= 3.0s`).
  - **Guest Rooms (`is_pinned = false`)**: Evicted after `2h` empty; patrons can save room presets (`localStorage['omni_saved_room_presets']`) and reopen them in 1 click (`reopenSavedPreset` -> `room_create` + `room_join` + `room_queue_add_batch`).
  - **Independent Headphone Volume (`sync_volume = false` default)**: Every member controls their own `localHeadphoneVolume` unless the host explicitly enables `sync_volume = true` (`"room-meta-changed"`). Online YouTube tracks (`video_id`) stream seamlessly via `yt:<video_id>` -> `/api/stream`.
- **25s Heartbeat, 90s Auto-Succession, Manual Transfer & Creator Return**:
  - Joined clients send `room_heartbeat` every `25s` and fire a `fetch(..., { keepalive: true })` `room_leave` beacon on `pagehide`.
  - `sweep_stale_members` runs every `15s` (`MEMBER_STALE_TIMEOUT_SECS = 90`). When a non-pinned room's owner leaves or times out, ownership deterministically succeeds to the earliest `(joined_at, device_id)` `dj`, or earliest `listener` (`"room-owner-changed"`, `reason: "auto_succession"`). Hosts can also manually delegate via `room_transfer_ownership` (`reason: "manual_transfer"`), and the original creator rejoining a non-pinned room with a valid `creator_token` automatically reclaims `"owner"` while demoting the acting host to `"dj"` (`reason: "creator_returned"`).
- **AI Agent Room Management (`rooms.*` GAP Connector) & Live UI Editing (`edit-room-dialog`)**: Through the 5 GAP Meta-Tools (`gap_query` / `gap_mutate` over the `rooms` connector), the AI Librarian executes `rooms.*` operations (`roomList`, `roomCreate`, `roomUpdate`, `roomJoin`, `roomLeave`, `roomDelete`, `roomRequestAdd`, `roomRequestApprove`, `roomRequestReject`, etc.) with Cedar action-level RBAC, single-use `record_agent_room_token_grant` + raw `member_token` redaction, live `"agent-room-action"` synchronization, and live room context injection (`OmniContextPane.svelte`). Inside `RoomView.svelte`, Room Owners (and Store Admins in pinned rooms) can open `<dialog closedby="any">` (`edit-room-dialog`) to edit `name`, `description` (including clearing to `""`), `visibility`, `password`, `playback_mode`, `max_members`, and `cover_url`, broadcasting `"room-meta-changed"` SSE updates live to all active room listeners and `RoomsView.svelte` directory cards.
- **Shareable Room Invite Links (`?token=...&room=...`), Browser Autoplay Recovery & Moderation**: `get_room_share_info` constructs full LAN invite links (`http://<lan_ip>:37711/?token=<guest_token>&room=<room_id>`). When a guest browser opens a shared link cold without prior interaction, `backend.ts` promotes the URL token atomically (`signalAuthFailure(failedToken)` ignores stale concurrent `401` responses from previous `localStorage` tokens), joins the room immediately, catches `DOMException('NotAllowedError')` without tearing down the room stream, surfaces a 1-tap `room-unlock-audio-btn` banner, and unlocks `AudioContext` + seeks to live server position on the very first tap/keypress anywhere in the page. Guests can also submit room reports (`room_report`), enabling Admin Moderators to inspect private rooms without passwords and dissolve violating rooms (`admin_bypass`).

```mermaid
sequenceDiagram
    participant Host as Owner / DJ / AI Agent
    participant Room as room.rs (Server Clock)
    participant DB as SQLite (rooms + room_queue)
    participant Listeners as Joined Clients (Desktop rodio & Web/Tunnel WebAudioPlayer)

    Host->>Room: room_create / room_join (bcrypt verify + IP rate limit 5/60s)
    Room->>DB: Persist rooms / room_queue (room_members kept ephemeral in RAM)
    Room-->>Listeners: Emit room-member-joined / agent-room-action (sync_joined)
    Listeners->>Listeners: audioState.stop() + setRoomSyncActive(true) + hydrate room_get

    Host->>Room: room_play / room_pause / room_seek / room_queue_add / room_playback_ready (Owner/DJ RBAC; Listener HTTP 403)
    loop Server-Authoritative 1s Ticker & Shared SSE Leader (BroadcastChannel)
        Room-->>Listeners: Broadcast room-state { track, position_seconds, is_playing, volume, queue }
        Listeners->>Listeners: RoomAudioEngine (DynamicsCompressorNode limiter + 3-zone PLL: <=0.2s no-op, 0.2-3.0s 0.95x-1.05x, >3.0s seek)
    end
```

### 7.2 4-Way Playback Mutual Exclusion Flow

Omni Music coordinates **4 distinct audio/session modes** so a device never outputs overlapping audio streams or leaks room playback into personal Spotify-Connect state:

```mermaid
stateDiagram-v2
    [*] --> PersonalPlayback: Play local / YouTube track
    PersonalPlayback --> LanMirror: Remote device publishes active PlaybackSnapshot
    LanMirror --> RemoteTransfer: User clicks "Take Over" (pause remote + local resume)
    RemoteTransfer --> PersonalPlayback: Local engine owns speaker

    PersonalPlayback --> RoomSync: joinRoom() / switch PlayerBar to Room / agent sync_joined<br/>(audioState.stop() or suspendForRoom() + setRoomSyncActive(true))
    LanMirror --> RoomSync: joinRoom() / agent sync_joined<br/>(setRoomSyncActive(true) suppresses shouldMirror())
    RoomSync --> PersonalPlayback: User plays personal track or switches PlayerBar to Personal<br/>(RoomAudioEngine.suspend() + pause room if solo Owner/DJ)
    RoomSync --> [*]: leaveRoom() / room-deleted / agent sync_left<br/>(RoomAudioEngine.stop() + setRoomSyncActive(false))
```


