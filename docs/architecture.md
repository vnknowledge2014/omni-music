# Omni Music Architecture Overview

This document describes the production architecture of **Omni Music** (`omni_spotify`, Rust crate `omni_music`), built on the **Graph Agent Protocol (`GAP 0.1.0-rc.1`)** unified semantic graph engine and covering its Dual-Host execution model (Desktop Tauri v2 + Embedded Axum Web/LAN server), Cedar authorization & Ed25519 `ApprovalGate`, **7 Native Graph Connectors (`139` GAP-QL operations)**, Dual-System 5-Meta-Tool AI Librarian, SQLite WAL `ReadOnlyPool` + isolated GAP stores, PAKE v2 mutual-auth pairing, native/web DSP pipelines, and the hardened 8-crate `Obscura` headless browser workspace.

---

## 1. High-Level Dual-Host & GAP Graph Architecture

Omni Music runs a single unified Svelte 5 frontend across two transport hosts via `src/lib/backend.ts` + `gapClient.ts` + `gapOperations.ts` (`131` domain ops), while exposing a unified Axum control plane on port `37711` serving native GAP endpoints (`/graphql`, `/graphql/stream`, `/mcp`, `/api/ag-ui/chat`, `/.well-known/agent-card.json`, `/healthz`, `/readyz`, `/metrics`), media/realtime routes (`/api/file`, `/api/stream`, `/api/events`, `/api/pairing/ws`), and the `POST /api/command/{cmd}` legacy compatibility bridge. **`OmniMusicCLI v0.4.0`** (`22` CLI subcommands including `omnimusic gap` & dual-mode `omnimusic mcp [--gap]`) communicates **100% natively over `POST /graphql` + `POST /mcp` + `/readyz` + `/.well-known/agent-card.json`** (zero legacy `/api/command/*` calls).

```mermaid
graph TD
    subgraph Clients [Clients & Agent Surfaces]
        DesktopUI[Desktop WebView<br/>Svelte 5 Runes + Tauri IPC]
        WebUI[LAN / Browser SPA<br/>Svelte 5 + WebAudioPlayer + SSE]
        CLI[OmniMusicCLI v0.4.0 / MCP --gap<br/>PAKE v2 Bearer Token + Pure GAP-QL / MCP]
        RemoteAI[External MCP / AG-UI / A2A Clients<br/>5 GAP Meta-Tools]
    end

    subgraph Transport [Unified GAP Transport & Auth Boundary]
        BackendTS[src/lib/backend.ts<br/>gapClient.ts + gapOperations.ts]
        TauriIPC[Tauri v2 gap_execute IPC<br/>132 Registered Commands]
        AxumServer[server.rs + gap_gateway/http.rs + server_dispatch.rs<br/>Axum :37711 GAP-QL / MCP / AG-UI / Compat REST / SSE / WS]
        Pairing[pairing.rs<br/>PAKE v2 HKDF + HMAC + AES-256-GCM]
    end

    subgraph GAP [GAP 0.1.0-rc.1 Engine & Policy — src-tauri/src/gap_gateway/ & crates/gap/]
        GapEngine[OmniGapEngine + OMNI_CALLER_CTX<br/>C1/C2 AST Sanitization + ApprovalGate Ed25519]
        CedarPolicy[policies/omni_music.cedar + OmniVisibility<br/>Default-Deny RBAC + T2 Spotlighting]
        GapStores[gap/*.db WAL Stores<br/>context.db, tasks.db, audit.db, idempotency.db]
    end

    subgraph Connectors [7 Native Graph Connectors — 139 GAP-QL Operations]
        ConnLib[library T0 41 ops]
        ConnAudio[audio T0 16 ops]
        ConnSync[sync T0 7 ops]
        ConnRooms[rooms T0 26 ops]
        ConnMedia[media T2 8 ops]
        ConnLibAI[librarian T0 15 ops]
        ConnSys[system T0 26 ops]
    end

    subgraph Core [Rust Core & Storage — src-tauri/src/]
        AudioEngine[audio_engine.rs + eq.rs<br/>rodio / cpal 10-Band DSP + 5s CoreAudio Hibernation]
        PlaybackSync[playback_sync.rs<br/>Single-Speaker Spotify Connect Sync]
        RoomEngine[room.rs<br/>Collaborative Listening Rooms + SSE Sync]
        SystemOne[system_one.rs + system_one_daemon.rs + s1_transport.rs<br/>Sub-1ms Calibrated Router + Laya Pre-Router]
        Agent[agent.rs + agent_gap.rs + llm_client.rs<br/>5 GAP Meta-Tools + GAP_RELEVANT_SCHEMA + T2 Quarantine]
        Streamer[streamer.rs + stream_buffer.rs<br/>yt-dlp + Managed ffmpeg Lifecycle]
        Scanner[scanner.rs + worker.rs<br/>lofty Tags + Chromaprint Upgrade]
        DB[db.rs<br/>library.db SQLite WAL + 4x ReadOnlyPool]
        Settings[app_settings.rs + secrets.rs<br/>settings.json + OS Keychain]
    end

    subgraph Obscura [Embedded Headless Browser — src-tauri/crates/obscura/]
        ObscuraSDK[obscura + obscura-browser + obscura-js<br/>V8 Isolate + SSRF / file:// Guards]
        ObscuraProto[obscura-cdp + obscura-mcp + obscura-net<br/>CDP WS + Bounded Console]
    end

    DesktopUI --> BackendTS
    WebUI --> BackendTS
    BackendTS -- Desktop gap_execute --> TauriIPC
    BackendTS -- Browser POST /graphql --> AxumServer
    CLI -- POST /graphql & POST /mcp --> AxumServer
    RemoteAI -- /mcp /ag-ui /graphql --> AxumServer
    AxumServer --> Pairing
    TauriIPC --> GapEngine
    AxumServer --> GapEngine

    GapEngine --> CedarPolicy
    GapEngine --> GapStores
    GapEngine --> ConnLib
    GapEngine --> ConnAudio
    GapEngine --> ConnSync
    GapEngine --> ConnRooms
    GapEngine --> ConnMedia
    GapEngine --> ConnLibAI
    GapEngine --> ConnSys

    ConnAudio --> AudioEngine
    ConnSync --> PlaybackSync
    ConnRooms --> RoomEngine
    ConnLib --> DB
    ConnMedia --> Streamer
    ConnLibAI --> Agent
    ConnSys --> Settings
    Agent --> GapEngine
    Agent --> SystemOne
    Agent --> ObscuraSDK
    Scanner --> DB
    Streamer --> AudioEngine
```

---

## 2. Core Subsystems

### 2.1 Frontend Layer (`src/`)
- **`src/lib/backend.ts`, `src/lib/gapClient.ts`, `src/lib/gapOperations.ts`, `src/lib/hostCapabilities.ts`, `src/lib/authState.svelte.ts` & `src/lib/uuid.ts` (Dual-Host GAP-QL Transport & Client RBAC)**:
  - Maps all `131` domain operations declared in `gapOperations.ts` (`93` HTTP-exposed in `EXPOSED_COMMANDS` + `38` desktop-only domain ops; `DESKTOP_ONLY_COMMANDS` in `hostCapabilities.ts` enforces `39` desktop-only names including `gap_execute` itself) transparently across Desktop (`gap_execute` Tauri IPC) and Browser/LAN/Cloudflare Tunnel (`POST /graphql?op=<cmd>` and `POST /graphql?op=batch` for `callBatch()`), attaching automatic `Idempotency-Key` headers on mutations using `uuid.ts`'s `crypto.getRandomValues` fallback on non-secure LAN HTTP origins.
  - Subscribes to real-time updates via `@tauri-apps/api` inside Desktop WebView or Shared SSE Leader `GET /api/events` (`BroadcastChannel('omni_sse_v1')` + `sse-resync` recovery) in browsers, exposes reactive `authState` (`canWrite`, `canPlayback`) so read-only / Guest browsers hide mutating controls, probes `/graphql?op=get_auth_info` on SSE errors (with concurrent boot `401` race protection in `signalAuthFailure(failedToken)`) to immediately surface `TokenGate` when a token is rotated, and scopes destructive confirmation prompts (`dialogs.svelte.ts`) to the initiating host/device.
- **`src/lib/trackNormalize.ts` (Track & Duration Normalization Leaf Helper)**: Zero-import leaf module (`parseDurationSeconds`, `formatDuration`, `normalizeTrack`) breaking circular dependency cycles with `audio.svelte.ts` and `deviceSync.ts`. Flexibly parses numbers, numeric strings, `"m:ss"`, and `"h:mm:ss"` (>1h mixes) while guaranteeing sanitized `Track` objects with formatted `"m:ss"` display strings and non-undefined string metadata down to UI components and LAN wire sync.
- **`src/lib/audio.svelte.ts` (Reactive Player Store & Guest Isolation)**: Svelte 5 Runes (`$state`, `$derived`) store coordinating queue management, crossfade, lyrics synchronization, two-phase Smart AI Auto-EQ (`get_cached_track_eq` + `analyze_eq`), and local vs. remote speaker state. On `!isTauri()` startup, awaits `get_auth_info` before `fetchSnapshot()` so Café Guest browsers (`is_guest === true` -> `setGuestMode(true)`) never mirror or publish to the café's main speaker (`applyRemoteSnapshot` and `shouldMirror()` return early), while calling `notifyPersonalPlaybackStarted()` whenever personal playback starts so active room audio yields cleanly.
- **`src/lib/roomSync.svelte.ts`, `src/lib/components/RoomsView.svelte`, `src/lib/components/RoomView.svelte`, `src/lib/components/PlayerBar.svelte`, `src/lib/webAudio.ts`, `src/lib/backend.ts` & `src/lib/uuid.ts` (Collaborative & Café Listening Rooms v2 + Dual-Channel Switcher + Shared SSE Leader)**: Reactive Svelte 5 Runes store (`roomSync`) and `RoomAudioEngine` managing all **33 `room_*` commands** (including `room_playback_ready`) + `get_room_share_info`, electing a Shared SSE Leader via `BroadcastChannel('omni_sse_v1')` (with `sse-resync` catch-up recovery and `uuid.ts` `crypto.getRandomValues` fallback for non-secure HTTP LAN origins), applying WebAudio `DynamicsCompressorNode` brick-wall limiting + 3-zone PLL drift synchronization (`<= 0.2s` no-op, `0.2s–3.0s` `0.95x–1.05x` smooth rate catch-up with cooldown, hard seek `> 3.0s`), driving dedicated `Personal` and `Room` audio channels (`playbackSource: 'room' | 'personal'` switcher on `PlayerBar`), handling shared invite URLs (`?token=...&room=...`) with `NotAllowedError` autoplay-blocked banner + 1-tap gesture unlock (`unlockRoomAudio()`), providing in-room Owner metadata editing (`edit-room-dialog` for `name`, `description` including clearing to `""`, `visibility`, `password`, `playback_mode`, `max_members`, `cover_url`), persisting `member_token` & `creator_token` in `localStorage`, sending `25s` heartbeats + `pagehide` leave beacons, handling live SSE events (`room-created`, `room-state`, `room-member-joined`, `room-member-left`, `room-queue-changed`, `room-requests-changed`, `room-owner-changed`, `room-meta-changed`, `room-reported`, `room-reports-changed`, `room-deleted`) across both `RoomView` and `RoomsView` cards, supporting unified **Search Both (Library + YouTube)** in Add-to-Queue & Song Request modals, guest room reporting (`room_report`) + Admin Moderator dissolve (`admin_bypass`), and synchronizing AI `"agent-room-action"` events.
- **`src/lib/omniContextHelpers.ts` & `src/lib/components/OmniContextPane.svelte` (Per-Device Multi-Tenant Agent Surface & A2A Isolation)**: `omniContextHelpers.ts` provides live player & room context serialization (`buildAgentContextPayload`, `attachRoomContextToPayload` with `members_count`, `current_track`, `pending_requests_count`), real-time tool localization (`formatActiveToolStatus`), and `A2A_DEFAULT_SESSION_ID = 'omni-a2a-default-session'` filtering. `OmniContextPane.svelte` scopes all session operations via `chatDeviceId = () => (isTauri() ? 'desktop' : deviceId())`, ensuring Desktop retains `'desktop'` sessions while every Web/Guest patron gets strictly isolated chat history.
- **`src/lib/webAudio.ts` & `src/lib/deviceSync.ts`**: Browser-native Web Audio API 10-band Biquad IIR Equalizer matching the Rust DSP filter topology, paired with Spotify Connect-style active-device arbitration ("Take Over" / remote control), `isGuestMode()` isolation, and `isRoomSyncActive()` coordination.
- **Offline Assets, Unified Design System & 100% 3-Locale UI Localization**: 7 static self-hosted `Inter` WOFF2 font weights (`public/fonts/Inter-*.woff2` via `@font-face` in `src/app.css` under `font-src 'self' data:` CSP) with zero external font telemetry, custom accessible WAI-ARIA `OmniSelect.svelte` listbox (zero native `<select>` elements and zero raw emoji pictographs across the UI), and **100% UI localization parity across English (`en`), Vietnamese (`vi`), and Chinese (`zh`)** with **736 symmetric keys** across all **28 Svelte components** in `src/lib/components/` + `App.svelte`, while strictly preserving canonical internal states (`'All' | 'Focus' | 'Workout' | 'Relax'`) for `activePill`.

### 2.2 Unified `:37711` Axum Control Plane, GAP Gateway, Cedar Policy, Listening Rooms v2 & PAKE v2 (`server.rs`, `server_dispatch.rs`, `gap_gateway/`, `policies/omni_music.cedar`, `room.rs`, `pairing.rs`)
- **Unified Axum Router, Compatibility Bridge & Café Guest Token**: Binds `127.0.0.1:37711` by default (switching to `0.0.0.0:37711` when `lan_access` is enabled in `settings.json`) with a single Axum router preserving `ConnectInfo<SocketAddr>`. Serves native GAP endpoints (`/graphql`, `/graphql/stream`, `/mcp`, `/api/ag-ui/chat`, `/.well-known/agent-card.json`, `/healthz`, `/readyz`, `/metrics`), binary/realtime routes (`/api/file`, `/api/stream`, `/api/events`, `/api/pairing/ws`), and the `POST /api/command/{cmd}` compatibility bridge (`server_dispatch.rs::dispatch_via_gap()`). Supports master `server_token` (`"write"`), rotatable Café Guest QR `guest_token` (`"read"`, `is_guest = true`, toggleable via `set_guest_access`), one-time share-link guest tokens (`get_room_share_info`), and paired device tokens (`read < playback < write`) across **93 exposed commands** (`EXPOSED_COMMANDS` in `server.rs`), partitioned strictly into **45 read queries**, **21 playback controls**, and **27 write mutations**.
- **`OmniGapEngine`, Cedar Authorization, C1/C2 Guards & 7 Native Graph Connectors (`gap_gateway/`, `connectors/`, `policies/omni_music.cedar`)**:
  - **18 Vendored GAP `0.1.0-rc.1` Crates (`src-tauri/crates/gap/`)**: `gap-core`, `gap-proto`, `gap-ql`, `gap-index`, `gap-store` (omitting BSL-1.1 `store-surreal` to stay `AGPL-3.0-only`), `gap-sec`, `gap-balance`, `gap-route`, `gap-plan`, `gap-ngc-sdk`, `gap-snapshot`, `gap-exec`, `gap-s1`, `gap-transport`, `gap-testkit`, `gap-mcp`, `gap-agui`, `gap-a2a`.
  - **7 Native Graph Connectors (`139` operations = `131` domain + `8` agent-only)**: `library` (`41` ops, `T0`, SQL batch + `@join`), `audio` (`16` ops, `T0`), `sync` (`7` ops, `T0`, including `clientPlaybackAction` `agent-audio-eq`), `rooms` (`26` ops, `T0`), `media` (`8` ops, `T2`), `librarian` (`15` ops, `T0`), `system` (`26` ops, `T0`). `normalize_prost_json_value` in `connectors/mod.rs` preserves whole-number JSON integers across `prost_types::Struct`.
  - **Cedar Default-Deny & Ed25519 `ApprovalGate`**: `policies/omni_music.cedar` isolates single-tenant `OMNI_TENANT_ID = "omni-music"`, restricts `TrustTier::T2` strictly to `media` (`<gap:untrusted>` spotlighting via `OmniVisibility`), enforces `host:desktop`, and pauses destructive operations (`deleteTrack`, `deleteTrackPermanently`, `clearAgentMemories`) via `ErrorCode::ApprovalRequired` until signed with `{app_data_dir}/gap/approval_ed25519.key` (`four_eyes = false`).
  - **Caller Context, Input Sanitization & `INV-20` Hop/Loop Guards (`caller_ctx.rs`, `engine.rs`, `http.rs`)**: `OMNI_CALLER_CTX` (`tokio::task_local!`) + `sanitize_graphql_inputs` enforce C1 (`apiBaseUrl`/`apiKey` guard) and C2 (`deviceId == "desktop"` anti-spoofing) across GraphQL AST inline arguments, variables, and variable defaults before planning. `OMNI_NODE_ID = "omni-music-hub"` (`OMNI_MAX_HOPS = 4`) enforces `INV-20` via `apply_inbound_peer_hop_headers` (`x-gap-hop`, `x-gap-trace-path`), trace/hop propagation across `OmniA2aTaskBackend` and `BranchJoinFetcher`, and pre-execution abort in `OmniGapEngine` + `A2aPeerConnector` (`GAP_HOP_LIMIT` / `GAP_LOOP_DETECTED`, HTTP `508`).
- **Collaborative & Café Listening Rooms v2 (`room.rs`)**: Server-authoritative room coordinator (`RoomState`, **33 `room_*` commands** mapped to `26` `rooms.*` GAP operations + `get_room_share_info`) supporting up to `MAX_ACTIVE_ROOMS = 32` concurrent active guest rooms (`MAX_EVENT_STREAMS = 256` SSE streams) with `1s` monotonic ticker, empty-room auto-pause (`pause_empty_room`), `repeat_mode` (`off | all | one`) with SQLite `room_queue` sync, `50`-entry `history` stack for `room_previous` (`<= 3.0s`), multi-artist `track_artists` SQL joins, constant-time `member_token` anti-spoofing + SHA-256/`bcrypt` `creator_secret_hash` ownership restoration, Table 22 `room_requests` (`approval | auto | off`, max 5 pending/user, upvote dedup), `15s` `sweep_stale_members` reaper (`MEMBER_STALE_TIMEOUT_SECS = 90`) with deterministic `dj -> listener` auto-succession, `EMPTY_ROOM_TIMEOUT = 7200s` (`2h`), and `is_pinned` café room immunity.
- **PAKE v2 Zero-Cleartext Mutual-Auth Pairing (`pairing.rs`)**:
  - Generates an 8-character Crockford Base32 secret code (`CODE_LENGTH = 8`, `PAIRING_TTL = 300s`, `MAX_PENDING_SESSIONS = 3` FIFO).
  - Over `GET /api/pairing/ws`, exchanges `Hello { client_nonce }` and `Challenge { server_nonce }`, derives `session_key = HKDF-SHA256("omnimusic-pair-v2", clean_code, "omnimusic-pair-v2|" || client_nonce || "|" || server_nonce)`, and verifies `PairingMessage::Proof { client_proof }` (`HMAC-SHA256(session_key, b"client")`, `#[serde(deny_unknown_fields)]` — zero cleartext code accepted or serialized on the wire).
  - Evaluates candidate sessions in constant time padded to 3 iterations with per-IP rate limiting (`10` attempts / `60s`), increments `failed_attempts` fail-closed across all active pending sessions (`1..=3`), and immediately destroys any session reaching `MAX_FAILED_ATTEMPTS` (`5`). On match, returns `WrappedToken` containing `server_proof` (`HMAC-SHA256(session_key, b"server")`) and the `AES-256-GCM`-encrypted bearer token.
- **Bounded Media Streaming (`lib.rs`, `server.rs`)**: `omni://` (`serve_local_file` in `lib.rs`) validates canonical paths against `omni_allowed_roots` and caps `206 Partial Content` slices to `4 MB` (`MAX_PARTIAL_SLICE_SIZE`), while `GET /api/file?path=...` and `GET /api/stream?videoId=...` enforce bounded `1 MiB` (`MAX_MEDIA_RANGE_SLICE_SIZE`) `206 Partial Content` slices (`relay_unranged_via_ranged_chunks` + `64 KB` `ReaderStream` chunks) alongside `StreamBuffer` `.mp3.part` `promoted_registry` handover so Safari/WebKit and LAN browsers stream with flat RAM usage.

### 2.3 Audio Engine, Progressive Streaming & Acoustic Fingerprinting
- **`audio_engine.rs`, `eq.rs` & `lib.rs`**: Dedicated real-time OS thread decoding via Symphonia/`rodio`, applying 10 cascaded biquad filters (2 low-shelf, 6 peaking `Q = 1.41`, 2 high-shelf) with lock-free atomic gain updates, `audio_stop` teardown, **On-Demand `OutputStream` opening with `5s` CoreAudio idle hibernation** (eliminating background `coreaudiod` CPU and `NO_OMNI_AUDIO_ASSERTION` overhead), macOS App Nap prevention (`disable_macos_app_nap`), and automatic anti-clipping pre-gain attenuation.
- **`streamer.rs` & `stream_buffer.rs`**: Resolves YouTube audio URLs via `yt-dlp` and pipes `ffmpeg` progressive transcoding into `StreamBuffer`. Stores the active `ffmpeg` `Child` handle inside `StreamerState` (`active_ffmpeg`) so rapid track skips deterministically kill and reap the previous transcoder process, while `StreamBuffer` (`stream_buffer.rs`) maintains a `promoted_registry` for `.mp3.part` files completed into final `.mp3` artifacts so playback and mid-stream range seeks hand over seamlessly.
- **`scanner.rs` & `worker.rs`**: Extracts tags (including `albums.year`) and embedded cover art via `lofty`, computes offline Chromaprint fingerprints (`rusty-chromaprint`), merges duplicate sources into `track_sources`, and triggers seamless mid-stream upgrades (`stream-upgrade-available`) when a YouTube stream matches a local file.

### 2.4 Dual-System AI Architecture (`system_one.rs`, `s1_transport.rs`, `agent.rs`, `agent_gap.rs`, `llm_client.rs`, `commands/ai.rs`)
- **System-1 (`system_one.rs`, `s1_transport.rs`)**: Sub-1ms temperature-scaled classifier/ranker handling multilingual intent classification (aware of Vietnamese compound words and listening-room intents `"phòng nghe"`, `"tạo phòng"`, `"vào phòng"`, `"rời phòng"`), `[GAP_RELEVANT_SCHEMA]` pre-routing, LRCLIB lyric candidate scoring with abstention, 5-dimension acoustic mood profiling, heuristic Smart EQ curve generation (`compute_smart_eq_profile`), and Vietnamese NFC/NFD Unicode diacritic normalization (`fold_vi_to_ascii`). Calibrates single-sample prompt injection risk with a strict quarantine threshold crossing `>= 0.50` (`inj_prob >= 0.5`).
- **System-1 Fast Brain (Laya)**: Optional desktop-only `@receptron/laya` ONNX daemon (`127.0.0.1:8788/v1/systemone`, also serving `/systemone` and `/systemOne` via `laya_daemon.mjs`) managed by `system_one_daemon.rs` and `s1_transport.rs`. When enabled on a local managed port, it spawns on a background startup thread (`{app_data_dir}/laya/daemon.log`), stops cleanly when the `"main"` window closes, and executes high-confidence playback/library intents in single-digit milliseconds via `try_system_one_fast_path` (emitting `omni-agent-turn-meta` without duplicating synchronous RPC bubbles), falling back to System-2 when confidence is low, the session is prompt-injection tainted, or the daemon is not installed. `@receptron/laya` is never installed automatically; once installed and enabled, its ~421 MB ONNX bundle is cached lazily into `{app_data_dir}/laya/model` on first inference.
- **System-2 GAP Meta-Tool Librarian (`agent.rs`, `agent_gap.rs`)**:
  - **5 GAP Meta-Tools & Pre-Routed Schema Discovery**: Replaces the legacy flat 39-tool list with **5 GAP Meta-Tools** (`gap_search`, `gap_describe`, `gap_query`, `gap_mutate`, `gap_task`; `gap_task` omitted for `read` guests) backed by all **7 Native Graph Connectors (`139` operations)**, pre-injecting Top-5 Cedar-visible SDL + operations via `[GAP_RELEVANT_SCHEMA]` before Turn 1 so the model executes queries/mutations in minimal round-trips.
  - **Ollama Cloud Compatibility**: Detects `api.ollama.ai`, `ollama.com`, and `ollama.cloud` base URLs and automatically switches to the OpenAI-compatible `/v1/chat/completions` endpoint with the configured API key, eliminating 401 errors when users paste a cloud URL while keeping the default `ollama/` model prefix.
  - **Requester Device Binding, Room `member_token` Privacy & Client Action Targeting**: Binds `caller.paired_device_id` to `requester_device_id` (`librarian.rs`) so chat/CLI turns control the caller's own player/EQ without touching the desktop speaker; enforces single-use `record_agent_room_token_grant` + raw `member_token` redaction in `agent_gap.rs`; and dispatches `"agent-room-action"`, `"agent-navigate"`, and `"agent-audio-eq"` (`sync.clientPlaybackAction`) events cleanly to Browser/Guest clients.
  - **`TrustTier::T2` Spotlighting & Prompt-Injection Quarantine**: Untrusted external `media` results carry `<gap:untrusted>` spotlighting via `OmniVisibility` plus `<<UNTRUSTED_DATA>>` markers; once untrusted data or injection patterns are detected (`inj_prob >= 0.50`), `gap_mutate`, `gap_task`, and network-capable T2 operations are quarantined, leaving only safe read queries accessible.
  - **Live Player Context Reconciliation & Recency Anchor**: Reconciles live cross-device playback state (`reconcile_live_player_context`) and prepends the authoritative recency anchor `[LIVE_PLAYER_CONTEXT — AUTHORITATIVE RIGHT NOW OVER OLDER CHAT HISTORY]` via `attach_live_player_recency_anchor` to eliminate 20-turn chat history recency-bias hallucinations.
  - **Zero-API-Key 3-Tier `web_search` Pipeline**: `perform_web_search` cascades through Tier 1 DuckDuckGo HTML (`html.duckduckgo.com/html/`) -> Tier 2 Wikipedia MediaWiki Search API (`vi.wikipedia.org` + `en.wikipedia.org`) -> Tier 3 Headless `obscura` DOM scrape fallback (`scrape_search_url` running in a dedicated single-threaded V8 isolate).
  - **Lock-Free Optimistic Dream Consolidation**: Snapshots `agent_memory` rows via short-lived locks, drops all SQLite locks before invoking the LLM HTTP client, and commits consolidated memories only if the snapshot remains unmodified (OCC) alongside `SqliteContextStore` `SUPERSEDES` lineage edges. Discards transient UI state and probe artifacts during summarization and consolidation.
  - **Cordis 2-Phase Undo (`agent_undo_log` + `@compensate`)**: Captures pre-mutation snapshots directly from physical audio tags (`lofty`) and SQLite rows before applying edits, allowing deterministic rollback of both database state and on-disk ID3/Vorbis/MP4 tags.
  - **YouTube URL & Video ID Validation (`validate_download_url`)**: Enforces exact 11-character video ID regex (`^[a-zA-Z0-9_-]{11}$`) and playlist regex (`^[a-zA-Z0-9_-]{12,}$`), rejecting hallucinated placeholder tokens (`placeholder`, `fake_video_id`, `bittersweet_video_id`) and prompting the agent to invoke `media.searchYoutube` first with song title and artist.

### 2.5 Persistence, GAP Stores & Secrets (`db.rs`, `gap_gateway/stores.rs`, `app_settings.rs`, `secrets.rs`)
- **SQLite WAL + `ReadOnlyPool` (`db.rs`)**: `DbState` pairs 1 serialized writer `Mutex<Connection>` with `ReadOnlyPool` (`DEFAULT_READ_POOL_SIZE = 4` `SQLITE_OPEN_READ_ONLY` connections with `PRAGMA query_only = ON`) across **22 normalized physical tables** (including `track_lyrics`, `rooms`, `room_queue`, and `room_requests`, plus `chat_sessions.owner_device_id` per-device isolation), **2 FTS5 virtual tables**, and **1 compatibility VIEW**, eliminating UI/API read stalls during background library scans, lyrics persistence, room queue/request updates, or agent writes.
- **Isolated GAP Durable Stores (`{app_data_dir}/gap/`)**: `OmniGapStores` maintains **4 independent SQLite WAL databases** (`context.db`, `tasks.db`, `audit.db`, `idempotency.db`) and the local `0600` Ed25519 signing key `approval_ed25519.key` cleanly isolated from `library.db`.
- **Settings, Guest Token & Keychain (`app_settings.rs`, `server.rs`, `secrets.rs`)**: Shared backend settings (`AgentSettings`: `agent_model`, `api_base_url`, `lan_access`, `guest_access_enabled`, `system_one_url`, `use_system_one`) live in `{app_data_dir}/settings.json`, `server_token` and rotatable `guest_token` live in `{app_data_dir}/` (`0600`), while `llm_api_key` is stored in the OS Keychain bounded by a `3s` `READ_TIMEOUT` thread and mirrored to a `0600` local secret file (with `OMNI_DISABLE_KEYCHAIN=1` cleanly bypassing keystore/file reads as `KeyStatus::NotConfigured` in headless CI/tests).

### 2.6 Embedded `Obscura` Headless Browser (`src-tauri/crates/obscura/`)
An 8-crate Rust workspace (`obscura`, `obscura-browser`, `obscura-js`, `obscura-dom`, `obscura-net`, `obscura-cdp`, `obscura-mcp`, `obscura-cli`) providing headless V8 execution and web extraction for the AI agent:
- **Defense-in-Depth Network & File Guards**: Default-deny `allow_file_access = false` and SSRF `allow_private_network = false` (`SsrfGuardResolver` + `validate_fetch_url`) enforced uniformly across `Page::navigate_single`, `ObscuraHttpClient`, `op_fetch_url`, `ObscuraModuleLoader` (ES modules), `StealthHttpClient` (`wreq`), and CDP `DOM.setFileInputFiles`.
- **Memory & Type Safety**: Lifetime-bound `Element<'page>` references (no raw pointer aliasing), JSON-escaped JS evaluation preserving multi-statement completion values, parsed JSON-RPC method dispatch in CDP, `checked_sub(1970)` cookie date arithmetic, and a 500-entry ring buffer bridging `op_console_msg` -> `ObscuraJsRuntime` -> `Page` -> `obscura-mcp` (`browser_console_messages` across `[log]`, `[info]`, `[warn]`, `[error]`, `[debug]`).

---

## 3. Data Flow: Dual-Host Playback, Server-Authoritative Rooms & 4-Way Mutual Exclusion

### 3.1 Single-Speaker Personal Playback & Spotify-Connect Sync

```mermaid
sequenceDiagram
    participant User
    participant UI as Svelte 5 UI
    participant Adapter as backend.ts + gapClient.ts
    participant GAP as OmniGapEngine + Cedar (:37711 / IPC)
    participant Sync as playback_sync.rs
    participant Engine as AudioEngine (Rust) / WebAudioPlayer

    User->>UI: Clicks Play(track)
    alt Active Speaker is Desktop Host
        UI->>Adapter: call('audio_play', { filePath, trackId, seekSeconds })
        Adapter->>GAP: Tauri invoke('gap_execute', audioPlay GraphQL mutation + Idempotency-Key)
        GAP->>Engine: Cedar permit -> audio connector -> crossbeam send(Play)
        Engine-->>Sync: Update canonical PlaybackSnapshot + emit('audio-position')
        Sync-->>UI: Broadcast state via Tauri Event & /api/events SSE
    else Active Speaker is Browser Tab
        UI->>Engine: WebAudioPlayer.play('/api/file?path=...' or '/api/stream?videoId=...')
        UI->>Adapter: POST /graphql?op=publish_playback_state (+ Idempotency-Key)
        GAP->>Sync: Cedar permit -> sync.publishPlaybackState
        Sync-->>UI: Mirror Now Playing to passive devices via SSE
    end
```

### 3.2 Server-Authoritative Room Sync & 4-Way Playback Mutual Exclusion

Unlike Spotify-Connect personal sync (where **one** speaker plays and passive devices mirror UI state), **Collaborative Listening Rooms** (`room.rs` + `roomSync.svelte.ts`) play synchronized audio simultaneously on **every** joined member's device (Desktop `rodio` and LAN / Cloudflare Tunnel `WebAudioPlayer`), governed by a server-authoritative clock (`1s` ticker + `2.0s` client drift tolerance) and strict **4-way mutual exclusion**:
1. **Personal Local Playback (`audioState`) → Room Sync (`roomSync`)**: Starting a personal track calls `notifyPersonalPlaybackStarted()`, stopping local `RoomAudioEngine` output (and pausing the room if the user is `owner`/`dj`).
2. **Room Sync (`roomSync`) → Personal Local Playback & LAN Mirror**: Joining a room (`joinRoom` or AI `agent-room-action: sync_joined`) or pressing Room Play calls `audioState.stop()` (`audio_stop`) and sets `setRoomSyncActive(true)`, suppressing `publishSnapshot()` and ignoring incoming personal `playback-sync` mirror events (`shouldMirror()` returns `false` while `isRoomSyncActive()` is `true`).
3. **LAN Mirror (`isMirroring`) ↔ Remote Transfer (`takeOverPlayback`)**: Passive devices mirror the active personal speaker without outputting duplicate local audio until the user clicks **Take Over**, which atomically pauses the previous speaker (`TAKEOVER_GRACE_MS`) and resumes at the exact timestamp locally.
4. **Room Exit (`leaveRoom` / `room-deleted` / `sync_left`) → Normal Mode**: Leaving or deleting the active room stops `RoomAudioEngine` and resets `setRoomSyncActive(false)`, cleanly re-enabling personal playback and Spotify-Connect mirroring.
