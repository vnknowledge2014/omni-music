# Omni Music

**Omni Music** (`omni_spotify`) is a local-first, privacy-preserving hybrid desktop and LAN music hub built on the **Graph Agent Protocol (`GAP 0.1.0-rc.1` / `v1.3.0`, Milestone M16, commit `2b65265`)** and powered by a dual-system AI architecture. Built with **Tauri v2**, **Svelte 5 (Runes)**, and **Rust**, it unifies audiophile local playback, progressive YouTube streaming with automatic lossless upgrade, Spotify Connect-style multi-device LAN sync, Collaborative Listening Rooms, `7` Native Graph Connectors (`146` typed GAP-QL operations, `0` opaque `JSON` scalars anywhere) guarded by **Cedar** policy (`OPS-056` `TransportOrigin` provenance + live **`SessionRiskTracker`** Rule-of-Two) + **Ed25519** human approval, atomic BLAKE3-verified `SnapshotCache`, opt-in Cedar-scoped `ResponseCache`, `embed-ipc` local UDS/TransportModeController readiness, Child-Node `NgcPeerService` Federation, Dual-Mode A2A (`tasks.db` + `CMP-029`), and an autonomous **5-Meta-Tool GAP AI Librarian**.

## Key Features

- **Graph Agent Protocol (`GAP 0.1.0-rc.1` / `v1.3.0`, Milestone M16, `2b65265`) Semantic Control Plane (`src-tauri/crates/gap/`, `gap_gateway/`, `connectors/`, `omni_music.cedar`)**:
  - **7 In-Process Native Graph Connectors (`146` Typed GAP-QL Operations = `142` Query/Mutation + `4` live Subscriptions, `0` opaque `JSON` scalars, `7/7` idempotency)**: `library` (`35` ops incl. `libraryUpdated` sub, T0, SQL batch + `@join`), `audio` (`16` ops, T0), `sync` (`8` ops incl. `clientPlaybackAction` & `playbackStateChanged` sub, T0), `rooms` (`35` ops incl. `getRoomShareInfo` & `roomEvents` sub, T0), `media` (`13` ops incl. `downloadProgress` sub, `TrustTier::T2`), `librarian` (`15` ops, T0), and `system` (`24` ops incl. federation controls, T0), with `schema_projector.rs` Rust-layer field projection and `normalize_prost_json_value` preserving integer fidelity across protobuf structs.
  - **Option A Hybrid Track 2, M16 Multi-Mode Transport (`embed-ipc`), `SnapshotCache`, Opt-in `ResponseCache`, APQ, Signed Receipts, Live Rule-of-Two, `GQL-025` & Federation**: `GapHttpGateway` + `OmniGapEngine` (`InProcess<C>` + wait-free `ArcSwap<ConnectorRegistry>`) execute live traffic with atomic BLAKE3-verified `SnapshotCache` (`OPS-054`), opt-in Cedar-scoped `ResponseCache` (`RUN-097..099`, disabled by default unless `OMNI_GAP_RESPONSE_CACHE=1`, with branch invalidation & `gap_response_cache_total` Prometheus metrics), `TransportModeController` helpers (`OPS-050`/`OPS-055` `embed-ipc` local UDS), 3-state CAS `IdempotencyStore` (`RUN-094`), `EndpointUri` + hybrid PQC LAN TOFU pairing readiness (`FED-023..026`), APQ (`OmniPersistedOpStore`), W3C VC Ed25519 `ExecutionReceipt`, `OmniDecisionService` (`Query.gap.decide` + `Query.gap.pipeline`/`Mutation.gap.runPipeline`), `OmniDelegatedStepClient` (`submitTask(delegate)`), Child-Node `NgcPeerService` Federation (`/gap/ngc/v1/*`, fail-closed default + dedicated `0o600` peer token), and Dual-Mode A2A (`/a2a` & `/message:send` v1.0 + v0.2 aliases, `tasks.db`, shared `OmniA2aTaskBackend::handle_cmp029_text_message`), while `embedded_gateway()` / `embedded_routes_explicit()` provides the verified `EmbeddedGateway` v2 SDK composition bridge.
  - **Cedar Default-Deny Authorization, `OPS-056` Transport Provenance & Input Sanitization (`policies/omni_music.cedar`, `caller_ctx.rs`)**: Single-tenant `OMNI_TENANT_ID = "omni-music"` policy compiled against `omni_cedar_schema()` enforcing `read < playback < write`, `host:desktop`, `forbid-host-desktop-over-network-origin` (`OPS-056` `TransportOrigin` provenance barrier blocking `http_server`/`offline_lan_pqc` from `host:desktop`), `tasks:decide`, `guest:room`, `forbid-mutate-tainted-dataflow`, and live `SessionRiskTracker` Rule-of-Two (`riskScore >= 100`), while `OMNI_CALLER_CTX` + `sanitize_graphql_inputs` enforce C1 (`apiBaseUrl`/`apiKey` SSRF/secret guard) and C2 (`deviceId == "desktop"` anti-spoofing) across GraphQL AST args, variables, and defaults.
  - **Ed25519 `ApprovalGate` (`four_eyes = false`) & Isolated WAL Stores**: Destructive or high-risk mutations (`deleteTrack`, `deleteTrackPermanently`, `clearAgentMemories`) pause via `ErrorCode::ApprovalRequired` and resume cleanly upon Desktop confirmation signed with `{app_data_dir}/gap/approval_ed25519.key`. Protocol state is isolated into `context.db`, `tasks.db`, `audit.db`, and `idempotency.db` under `{app_data_dir}/gap/`.

- **Dual-Host Desktop & Web/LAN Hub (`:37711`)**:
  - **Pure-Browser GAP-QL Transport & Unified `:37711` Axum Router (`backend.ts`, `gapClient.ts`, `gapOperations.ts`, `server.rs`, `gap_gateway/http.rs`)**: Frontend `call()` / `callBatch()` maps all `142` Query/Mutation ops in `gapOperations.ts` (`93` HTTP-exposed commands: `45 read + 21 playback + 27 write`; `43` `DESKTOP_ONLY_COMMANDS` in `hostCapabilities.ts`; `8` agent-only ops) cleanly to Desktop `gap_execute` Tauri IPC (**only 1 registered Tauri command** in `lib.rs`) or HTTP `POST /graphql?op=<cmd>` & `POST /graphql?op=batch` (`Idempotency-Key` via `safeRandomUuid()`), and browser `OmniContextPane.svelte` chat streams over `POST /ag-ui` (`streamAgUiChat`). The single Axum router serves native GAP endpoints (`/graphql`, `/graphql/stream` live multi-branch SSE subscriptions, `/gap/ngc/v1/*`, `/a2a`, `/message:send`, `/message:stream`, `/tasks`, `/mcp`, `/ag-ui`, `/ag-ui/capabilities`, `/.well-known/agent-card.json`, `/healthz`, `/readyz`, `/metrics`) plus media/PAKE routes (`/api/file`, `/api/stream`, `/api/pairing/ws`); legacy REST compatibility routes return `404` JSON.
  - **Desktop Mode**: Native Tauri v2 app driving a dedicated **Dual-Channel** Rust DSP thread (`Personal` + `Room` independent `rodio` + `cpal` sinks with **On-Demand `OutputStream` opening + `5s` CoreAudio idle hibernation** for `0.0%` idle background CPU/audio-assertion usage and macOS App Nap prevention via `disable_macos_app_nap`) with a 10-band Biquad IIR Equalizer, automatic anti-clipping pre-gain, `0–12s` crossfade, instant `PlayerBar` **Phòng** / **Cá nhân** playback-source switching, responsive main window down to the `320×480` W3C WCAG 2.1 smartphone floor plus borderless `300×300` Mini-Player window, OS media keys, Shazam-like microphone recognition (`songrec-lib`; set `OMNI_SHAZAM_DEBUG=1` to log per-attempt network errors, `OMNI_SHAZAM_DURATION=8` to record longer samples when recognition is difficult), rapid-skip coalescing so fast “next” clicks only start the final selected track, and macOS Siri Shortcuts (`omnimusic://ai?text=...`).
  - **Web / LAN & Café Guest QR Mode**: Embedded Axum HTTP/SSE/WebSocket server (`127.0.0.1:37711` by default, or `0.0.0.0:37711` when LAN access is enabled) accessible from desktop/mobile browsers on LAN or over **Cloudflare Tunnel**, including rotatable **Café Guest Token (`guest_token`) QR** + **1-click Shareable Room Invite Links (`?token=...&room=...`)** with Shared SSE Leader election (`BroadcastChannel('omni_sse_v1')` + `sse-resync` recovery + `/graphql?op=get_auth_info` error probe), non-secure LAN HTTP UUID v4 fallback (`uuid.ts`), automatic browser autoplay `NotAllowedError` banner & 1-tap gesture unlock (`unlockRoomAudio()`), concurrent boot `401` race protection (`signalAuthFailure(failedToken)`), full online Guest Personal Player + AI Chat parity, matching Web Audio API 10-band EQ (`webAudio.ts` with `DynamicsCompressorNode` brick-wall limiter), and single-active-speaker Spotify Connect-style handoff (`playback_sync.rs` + `deviceSync.ts`).
- **Collaborative & Café Listening Rooms v2 (`Phòng nghe nhạc` — `room.rs` & `roomSync.svelte.ts`)**:
  - Server-authoritative synchronized multi-listener rooms (**33 `room_*` commands** including `room_playback_ready` + `get_room_share_info`) across Desktop (`rodio` IPC), Café Guest Wi-Fi browsers, and remote **Cloudflare Tunnel** clients (`1s` monotonic server ticker + 3-zone Web PLL drift controller — `<= 0.2s` no-op, `0.2s–3.0s` smooth `0.95x–1.05x` catch-up with cooldown, hard seek `> 3.0s` — over SSE `room-state`, independent headphone volume by default or optional shared `sync_volume`, and `yt:<video_id>` online streaming).
  - **Live Room Editing, Song Requests, Moderation & Pinned Café Rooms**: Owners (and Café Admins in pinned rooms) can edit room **Name**, **Description** (including clearing to `""`), **Public/Private visibility & password**, **Sync/Jukebox mode**, **max members**, and **cover URL** live via `<dialog closedby="any">` (`edit-room-dialog`) with real-time `room-meta-changed` SSE updates across active listeners and `RoomsView` cards; Add-to-Queue and Song Request modals support unified **Search Both (Local Library + YouTube)**; patrons can request tracks with notes, upvote (`room_requests`), and report inappropriate rooms (`room_report`) for Admin Moderator password-bypass inspection & verified dissolution (`admin_bypass`), while cafés can pin permanent rooms (`is_pinned = true`, `repeat_mode = all`) and guests can save 1-click room presets (`omni_saved_room_presets`).
  - **Anti-Spoofing, 90s Auto-Succession & 4-Way Mutual Exclusion**: Constant-time `member_token` anti-spoofing, `25s` heartbeats + `pagehide` leave beacons, `90s` stale-member reaper with deterministic `dj -> listener` auto-succession, manual host delegation (`room_transfer_ownership`), `bcrypt` `creator_token` ownership restoration, 4-way mutual exclusion across Personal Playback, LAN Mirroring, Remote Transfer, and Room Sync, plus AI `room_manage` (`list`, `create`, `update`, `join`, `leave`, `delete`, `request_song`, `approve_request`, `reject_request`).
- **PAKE v2 Zero-Cleartext Mutual-Auth Pairing & `OmniMusicCLI`**:
  - Random 8-character Crockford Base32 pairing codes (`300s` TTL, max `3` concurrent pending sessions with FIFO eviction) that are **never** sent in cleartext over HTTP URLs or WebSocket frames.
  - `HKDF-SHA256` key derivation + mutual `HMAC-SHA256` `client_proof` / `server_proof` verification + `AES-256-GCM` token wrapping over `/api/pairing/ws` (`#[serde(deny_unknown_fields)]`), constant-time candidate matching, per-IP rate limiting (`10/60s`), fail-closed 5-attempt lockout across all active pending sessions, and 3-tier token RBAC (`read < playback < write`).
  - Companion **`OmniMusicCLI` (`omnimusic` `v0.4.1`)** communicating **100% natively over Graph Agent Protocol (`GAP v1.3.0`, commit `2b65265`)** (`POST /graphql?op=<cmd>` with `Idempotency-Key` on mutations, `POST /graphql/stream` for `events`, `POST /mcp`, `/readyz`, `/healthz`, `/.well-known/agent-card.json`) with **22 subcommands** (`playback`, `queue`, `library`, `search`, `download`, `spaces`, `playlists`, `undo`, `analyze`, `lyrics`, `eq`, `rooms` [27 actions including `update`, `share-info`, `report`], `trajectory`, `sessions`, `memories`, `events`, `doctor`, `pair`, `unpair`, `chat`, **`gap`** [`status`, `search`, `describe`, `query`, `mutate`, `task`, `decide`], `mcp`) supporting global `--json` output (`< 5ms` latency) and a dual-mode stdio MCP server (`omnimusic mcp` with **15 domain tools** over GAP-QL, or `omnimusic mcp --gap` bridging the **5 GAP Meta-Tools** via `POST /mcp`).
- **Dual-System AI Music Librarian (System-1 + 5-Meta-Tool GAP System-2 Agent)**:
  - **System-1 (`system_one.rs`, `s1_transport.rs`)**: Sub-millisecond temperature-calibrated decision engine for multilingual (EN/VI) intent routing with diacritic folding (`fold_vi_to_ascii`), `[GAP_RELEVANT_SCHEMA]` pre-routing, calibrated prompt-injection scoring (`inj_prob >= 0.50`), LRCLIB lyric candidate ranking with low-confidence abstention, 5-axis mood/focus/workout scoring, and Smart EQ curve synthesis.
  - **System-1 Fast Brain (Laya)**: Optional desktop-only `@receptron/laya` ONNX daemon (`127.0.0.1:8788/v1/systemone`, also accepting `/systemone` and `/systemOne`) for zero-LLM playback/library commands in single-digit milliseconds; spawned non-blockingly on startup when enabled (local managed port only), killed cleanly when the main window closes, and falls back to the full System-2 LLM when confidence is low, the session is prompt-injection tainted, or the daemon is not installed. `@receptron/laya` is never installed automatically; once installed and enabled, its ~421 MB ONNX bundle is cached lazily into `{app_data_dir}/laya/model` on the first `/v1/systemone` inference.
  - **System-2 GAP Meta-Tool Agent (`agent.rs`, `agent_gap.rs`)**: Exposes **5 GAP Meta-Tools** (`gap_search`, `gap_describe`, `gap_query`, `gap_mutate`, `gap_task`; `gap_task` hidden from `read` guests) over the **7 Native Graph Connectors (`146` typed operations)**, pre-injecting Top-5 Cedar-visible SDL via `[GAP_RELEVANT_SCHEMA]` before Turn 1. Supports Ollama, OpenAI-compatible gateways, and native Anthropic APIs with automatic Ollama Cloud (`api.ollama.ai`, `ollama.com`, `ollama.cloud`) OpenAI-compatible `/v1/chat/completions` detection, requester `paired_device_id` binding, single-use `record_agent_room_token_grant` + `member_token` redaction, live player & room context reconciliation (`reconcile_live_player_context`) with `[LIVE_PLAYER_CONTEXT]` recency anchor, zero-API-key 3-tier `web_search` pipeline (DuckDuckGo -> Wikipedia -> Obscura), real-time `agent-tool-status` / `agent-audio-eq` / `agent-room-action` / `agent-navigate` telemetry, per-device multi-tenant chat session isolation (`chat_sessions.owner_device_id`, `10 req/60s` guest IP rate limit, and `omni-a2a-default-session` isolation), **`TrustTier::T2` `<gap:untrusted>` (`OmniVisibility`) + `<<UNTRUSTED_DATA>>`** prompt-injection quarantine + live `SessionRiskTracker` escalation, and Ed25519 `ApprovalGate` pause/resume.
- **Two-Phase Cached Smart AI Auto-EQ & Headphone AutoEQ**:
  - Zero-latency Phase-1 tuning (`trackEqMemoryCache` + instant System-1 heuristic + SQLite `track_eq_cache` lookup via `ReadOnlyPool`), followed on cache miss by a `2.5s`-debounced Phase-2 `70/30` LLM + System-1 hybrid refinement persisted to `track_eq_cache` with smooth cosine interpolation, alongside Jaakko Pasanen's **AutoEQ** headphone database.
- **Lossless Physical Tag Undo (Cordis 2-Phase Undo + `@compensate` Saga)**:
  - Every destructive or mutating AI action snapshots original physical ID3/Vorbis/MP4 audio tags (including `year`, `title`, `artist`, `album`, `genre`) via `lofty` into `agent_undo_log` before writing, enabling exact restoration of both SQLite rows and on-disk files.
- **Progressive YouTube Streaming & Offline Chromaprint Upgrade**:
  - Instant progressive playback via `yt-dlp` + managed `ffmpeg` child processes (`StreamerState` tracks, kills, and reaps stale transcoders on track switch), bounded **64 KB** `ReaderStream` chunks and **1 MiB** (`MAX_MEDIA_RANGE_SLICE_SIZE`) `206 Partial Content` ranged slicing/relay (`relay_unranged_via_ranged_chunks`) on `/api/file` & `/api/stream`, **`StreamBuffer` `.mp3.part` `promoted_registry` handover** (`stream_buffer.rs`), and **4 MB** (`MAX_PARTIAL_SLICE_SIZE`) `206 Partial Content` slices on `omni://`.
  - Background `rusty-chromaprint` acoustic fingerprinting (`worker.rs`) deduplicates local files and hot-swaps active YouTube streams to matching local lossless tracks mid-playback (`stream_matches`).
- **High-Concurrency SQLite WAL + Isolated GAP Stores + Lock-Free Dream Consolidation**:
  - Normalized **22-table** + 2-FTS5 + `VIEW devices` SQLite `library.db` schema in `WAL` mode backed by a dedicated writer mutex and a 4-connection `ReadOnlyPool` (`PRAGMA query_only = ON`), paired with **4 isolated GAP SQLite WAL stores** in `{app_data_dir}/gap/` (`context.db`, `tasks.db`, `audit.db`, `idempotency.db`) so GAP engine mutations/audit logs never contend with audio library queries.
  - Background **Dream Consolidation** snapshots memory entries, drops all DB locks across LLM HTTP calls, and commits merged memories via Optimistic Concurrency Control (OCC) + `SqliteContextStore` `SUPERSEDES` lineage edges.
- **Hardened 8-Crate Embedded `Obscura` Browser Engine**:
  - Built-in headless V8 + HTML5/DOM engine (`src-tauri/crates/obscura`) hardened with default-deny `allow_file_access = false`, SSRF `allow_private_network = false` across navigation, `fetch`/XHR, ES modules, stealth `wreq`, and CDP, lifetime-safe `Element<'page>` borrows, and bounded 500-entry MCP console capture.
- **100% Offline Privacy, Unified Design System & 3-Language Parity**:
  - 7 static self-hosted `Inter` WOFF2 weights (`public/fonts/Inter-*.woff2`, `font-src 'self' data:` CSP, zero external Google Fonts requests), custom accessible WAI-ARIA `OmniSelect.svelte` listbox (zero native `<select>` elements and zero raw emoji pictographs across the UI), isolated DOMPurify HTML/SVG sanitization (`sanitizeQrSvg`, `sanitizeLocaleHtml`, `sanitizeMarkdownHtml`), OS Keychain secret storage (`3s` bounded read + `SEC-040` `0o600` non-symlink local mirror; bypassed cleanly via `OMNI_DISABLE_KEYCHAIN=1` in CI), and complete localization parity across **English (`en`)**, **Vietnamese (`vi`)**, and **Chinese (`zh`)** with **796 symmetric keys across all 28 Svelte components** (+ `App.svelte`).

## Tech Stack

- **Frontend**: Svelte 5 (Runes), TypeScript, Vite, Vanilla CSS Design Tokens, GAP-QL Client (`gapClient.ts` / `gapOperations.ts`), Web Audio API (`webAudio.ts`), Vitest + Playwright.
- **Backend**: Rust (`omni_music`), Tauri v2, unified Axum (`server.rs` / `gap_gateway/`), Tokio, `rodio` + `cpal`, `lofty`, `rusty-chromaprint`, `songrec-lib`.
- **Graph Agent Protocol (`GAP 0.1.0-rc.1` / `v1.3.0`, Milestone M16, `2b65265`)**: 22 zero-fork vendored GAP crates (`src-tauri/crates/gap/`: `gap-core`, `gap-proto`, `gap-ql`, `gap-index`, `gap-ingest`, `gap-store`, `gap-sec`, `gap-balance`, `gap-route`, `gap-plan`, `gap-ngc-sdk`, `gap-snapshot`, `gap-exec`, `gap-s1`, `gap-transport` [`embed-ipc`], `gap-net`, `gap-models`, `gap-server` [`embed-minimal`, `embed-ipc`, `s1`], `gap-testkit`, `gap-mcp`, `gap-agui`, `gap-a2a`, excluding BSL-1.1 `store-surreal`), Cedar policy (`policies/omni_music.cedar` + `omni_cedar_schema()`), and `ed25519-dalek` local `ApprovalGate`.
- **Database & Secrets**: SQLite (`rusqlite = "0.43.0"` `bundled`) with WAL `ReadOnlyPool` & FTS5 (`library.db`) + 4 isolated GAP WAL DBs (`{app_data_dir}/gap/*.db`), OS Keychain (`keyring` + `secrets.rs` + `secret_io.rs`), JSON backend settings (`app_settings.rs`).
- **Embedded Web Engine**: `obscura` 8-crate workspace (`obscura`, `obscura-browser`, `obscura-js`, `obscura-dom`, `obscura-net`, `obscura-cdp`, `obscura-mcp`, `obscura-cli`).
- **Cryptography**: `ed25519-dalek` (GAP `ApprovalGate`), `hkdf` (`HKDF-SHA256`), `hmac` (`HMAC-SHA256`), `aes-gcm` (`AES-256-GCM`), `bcrypt`, `sha2`, `rand` (`pairing.rs`, `room.rs`).

## Prerequisites

1. **Node.js** (`v20+`) & **npm**
2. **Rust** & **Cargo** (`1.85+` stable, with `clippy`)
3. **`ffmpeg`** & **`yt-dlp`** in `PATH` (required for YouTube progressive streaming & downloads):
   ```bash
   uv tool install yt-dlp   # or: pipx install yt-dlp / brew install yt-dlp ffmpeg
   ```
4. **Optional AI Synced Lyrics**: Python `3.10+` with `pip install stable-ts torch` for millisecond Whisper forced alignment.
5. **Optional System-1 (Laya) Fast Brain**: `npm install --no-save @receptron/laya` in the project root, then enable in Settings. Defaults to off and never auto-downloads.
6. **Optional Companion CLI / MCP**: `OmniMusicCLI` (`omnimusic`) for terminal and MCP stdio integration.

## Setup, Verification & Build

1. **Install frontend dependencies**:
   ```bash
   npm install
   ```

2. **Type-check & Frontend Unit Tests (52 test suites / 712 tests)**:
   ```bash
   npm run check
   npm test
   ```

3. **Optional: Install System-1 (Laya) fast brain**:
   ```bash
   npm install --no-save @receptron/laya
   ```

4. **Lint Rust Backend & Embedded `Obscura` Workspace (Zero Warnings)**:
   ```bash
   OMNI_DISABLE_KEYCHAIN=1 cargo clippy --manifest-path src-tauri/Cargo.toml --all-targets -- -D warnings
   cargo clippy --manifest-path src-tauri/crates/obscura/Cargo.toml --workspace --all-targets -- -D warnings
   ```

5. **Run Rust, CLI, Browser E2E & Security Test Suites (Rust `src-tauri` [578 active + 1 ignored] + `Obscura` + `OmniMusicCLI` [28 unit + 58 live adversarial] + Vitest [712] + 14 Playwright E2E specs [98])**:
   ```bash
   OMNI_DISABLE_KEYCHAIN=1 cargo test --manifest-path src-tauri/Cargo.toml
   cargo test --manifest-path src-tauri/crates/obscura/Cargo.toml --workspace
   OMNI_DISABLE_KEYCHAIN=1 OMNI_PORT=38712 python3 tests/e2e_pairing.py --self-test
   OMNI_HOST=127.0.0.1 OMNI_PORT=37711 python3 tests/test_omnimusic_cli_adversarial.py
   OMNI_HOST=127.0.0.1 OMNI_PORT=37711 npx playwright test
   ```

6. **Run in Development Mode**:
   ```bash
   npm run tauri dev
   ```

7. **Clean Reinstall Production `.app` Bundle on macOS** (gracefully stops running app, cleans stale `~/Applications/Omni Music.app` & `/Applications/Omni Music.app`, builds, ad-hoc signs, and launches):
   ```bash
   ./install.sh --build
   ```

## Documentation

- [`docs/architecture.md`](docs/architecture.md) — Graph Agent Protocol (`GAP 0.1.0-rc.1`) gateway, Cedar authorization, Dual-Host GAP-QL/Axum architecture, Collaborative Listening Rooms v2, 4-way mutual exclusion, PAKE v2, `ReadOnlyPool`, DSP/WebAudio, and `Obscura` crates.
- [`docs/database_schema.md`](docs/database_schema.md) — Full 22-table + 2-FTS5 + `VIEW devices` `library.db` schema alongside the 4 isolated `{app_data_dir}/gap/` WAL stores (`context.db`, `tasks.db`, `audit.db`, `idempotency.db`), ephemeral `room_members`, `settings.json`, and Keychain/Ed25519 key storage.
- [`docs/features_flow.md`](docs/features_flow.md) — Detailed sequence & state flows for the 5-Meta-Tool GAP AI Librarian (`gap_search`..`gap_task`, `[GAP_RELEVANT_SCHEMA]`, Cedar + `ApprovalGate`), Collaborative Listening Rooms v2, Café Guest QR access, 4-way mutual exclusion, PAKE v2 pairing, progressive streaming, two-phase Smart Auto-EQ, and Cordis Undo.
- [`PROJECT_ANALYSIS.md`](PROJECT_ANALYSIS.md) — Exhaustive file-by-file architectural dissection & G1–G19 + Phase 4 Rooms + Milestone V2 Café Multi-Tenant Hardening + GAP `0.1.0-rc.1` rewrite record.

## License

Licensed under the **GNU Affero General Public License v3.0 only (`AGPL-3.0-only`)**. See [`LICENSE`](LICENSE) and [`NOTICE`](NOTICE) for full license terms and third-party attributions.
