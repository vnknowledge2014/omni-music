# Omni Music

**Omni Music** (`omni_spotify`) is a local-first, privacy-preserving hybrid desktop and LAN music hub powered by a dual-system AI architecture. Built with **Tauri v2**, **Svelte 5 (Runes)**, and **Rust**, it unifies audiophile local playback, progressive YouTube streaming with automatic lossless upgrade, Spotify Connect-style multi-device LAN sync, Collaborative Listening Rooms, and an autonomous 39-tool AI Music Librarian.

## Key Features

- **Dual-Host Desktop & Web/LAN Hub (`:37711`)**:
  - **Desktop Mode**: Native Tauri v2 app driving a dedicated **Dual-Channel** Rust DSP thread (`Personal` + `Room` independent `rodio` + `cpal` sinks with **On-Demand `OutputStream` opening + `5s` CoreAudio idle hibernation** for `0.0%` idle background CPU/audio-assertion usage and macOS App Nap prevention via `disable_macos_app_nap`) with a 10-band Biquad IIR Equalizer, automatic anti-clipping pre-gain, `0–12s` crossfade, instant `PlayerBar` **Phòng** / **Cá nhân** playback-source switching, responsive main window down to the `320×480` W3C WCAG 2.1 smartphone floor plus borderless `300×300` Mini-Player window, OS media keys, Shazam-like microphone recognition (`songrec-lib`; set `OMNI_SHAZAM_DEBUG=1` to log per-attempt network errors, `OMNI_SHAZAM_DURATION=8` to record longer samples when recognition is difficult), rapid-skip coalescing so fast “next” clicks only start the final selected track, and macOS Siri Shortcuts (`omnimusic://ai?text=...`).
  - **Web / LAN & Café Guest QR Mode**: Embedded Axum HTTP/SSE/WebSocket server (`127.0.0.1:37711` by default, or `0.0.0.0:37711` when LAN access is enabled) exposing **93 RBAC-gated commands** (`45 read + 21 playback + 27 write`) to desktop/mobile browsers on LAN or over **Cloudflare Tunnel**, including rotatable **Café Guest Token (`guest_token`) QR** + **1-click Shareable Room Invite Links (`?token=...&room=...`)** with Shared SSE Leader election (`BroadcastChannel('omni_sse_v1')` + `sse-resync` recovery), non-secure LAN HTTP UUID v4 fallback (`uuid.ts`), automatic browser autoplay `NotAllowedError` banner & 1-tap gesture unlock (`unlockRoomAudio()`), concurrent boot `401` race protection (`signalAuthFailure(failedToken)`), full online Guest Personal Player + AI Chat parity, matching Web Audio API 10-band EQ (`webAudio.ts` with `DynamicsCompressorNode` brick-wall limiter), and single-active-speaker Spotify Connect-style handoff (`playback_sync.rs` + `deviceSync.ts`).
- **Collaborative & Café Listening Rooms v2 (`Phòng nghe nhạc` — `room.rs` & `roomSync.svelte.ts`)**:
  - Server-authoritative synchronized multi-listener rooms (**33 `room_*` commands** including `room_playback_ready` + `get_room_share_info`) across Desktop (`rodio` IPC), Café Guest Wi-Fi browsers, and remote **Cloudflare Tunnel** clients (`1s` monotonic server ticker + 3-zone Web PLL drift controller — `<= 0.2s` no-op, `0.2s–3.0s` smooth `0.95x–1.05x` catch-up with cooldown, hard seek `> 3.0s` — over SSE `room-state`, independent headphone volume by default or optional shared `sync_volume`, and `yt:<video_id>` online streaming).
  - **Live Room Editing, Song Requests, Moderation & Pinned Café Rooms**: Owners (and Café Admins in pinned rooms) can edit room **Name**, **Description** (including clearing to `""`), **Public/Private visibility & password**, **Sync/Jukebox mode**, **max members**, and **cover URL** live via `<dialog closedby="any">` (`edit-room-dialog`) with real-time `room-meta-changed` SSE updates across active listeners and `RoomsView` cards; Add-to-Queue and Song Request modals support unified **Search Both (Local Library + YouTube)**; patrons can request tracks with notes, upvote (`room_requests`), and report inappropriate rooms (`room_report`) for Admin Moderator password-bypass inspection & verified dissolution (`admin_bypass`), while cafés can pin permanent rooms (`is_pinned = true`, `repeat_mode = all`) and guests can save 1-click room presets (`omni_saved_room_presets`).
  - **Anti-Spoofing, 90s Auto-Succession & 4-Way Mutual Exclusion**: Constant-time `member_token` anti-spoofing, `25s` heartbeats + `pagehide` leave beacons, `90s` stale-member reaper with deterministic `dj -> listener` auto-succession, manual host delegation (`room_transfer_ownership`), `bcrypt` `creator_token` ownership restoration, 4-way mutual exclusion across Personal Playback, LAN Mirroring, Remote Transfer, and Room Sync, plus AI `room_manage` (`list`, `create`, `update`, `join`, `leave`, `delete`, `request_song`, `approve_request`, `reject_request`).
- **PAKE v2 Zero-Cleartext Mutual-Auth Pairing & `OmniMusicCLI`**:
  - Random 8-character Crockford Base32 pairing codes (`300s` TTL, max `3` concurrent pending sessions with FIFO eviction) that are **never** sent in cleartext over HTTP URLs or WebSocket frames.
  - `HKDF-SHA256` key derivation + mutual `HMAC-SHA256` `client_proof` / `server_proof` verification + `AES-256-GCM` token wrapping over `/api/pairing/ws` (`#[serde(deny_unknown_fields)]`), constant-time candidate matching, per-IP rate limiting (`10/60s`), fail-closed 5-attempt lockout across all active pending sessions, and 3-tier token RBAC (`read < playback < write`).
  - Companion **`OmniMusicCLI` (`omnimusic` `v0.3.1`)** with a **CLI-first architecture featuring 21 subcommands** (`playback`, `queue`, `library`, `search`, `download`, `spaces`, `playlists`, `undo`, `analyze`, `lyrics`, `eq`, `rooms` [27 actions including `update`, `share-info`, `report`], `trajectory`, `sessions`, `memories`, `events`, `doctor`, `pair`, `unpair`, `chat`, `mcp`) supporting global `--json` output (`< 5ms` latency), and an expanded **15-tool stdio MCP server** (`omnimusic mcp`) for AI coding hosts.
- **Dual-System AI Music Librarian (System-1 + 39-Tool System-2 Agent)**:
  - **System-1 (`system_one.rs`)**: Sub-millisecond temperature-calibrated decision engine for multilingual (EN/VI) intent routing with diacritic folding (`fold_vi_to_ascii`), calibrated prompt-injection scoring (`inj_prob >= 0.50`), LRCLIB lyric candidate ranking with low-confidence abstention, 5-axis mood/focus/workout scoring, and Smart EQ curve synthesis.
  - **System-1 Fast Brain (Laya)**: Optional desktop-only `@receptron/laya` ONNX daemon (`127.0.0.1:8788/v1/systemone`) for zero-LLM playback/library commands in single-digit milliseconds; spawned non-blockingly on startup when enabled (local managed port only), killed cleanly when the main window closes, and falls back to the full System-2 LLM when confidence is low, the session is prompt-injection tainted, or the daemon is not installed. `@receptron/laya` is never installed automatically; once installed and enabled, its ~421 MB ONNX bundle is cached lazily into `{app_data_dir}/laya/model` on the first `/v1/systemone` inference.
  - **System-2 (`agent.rs`)**: Type-safe **39-tool `ToolId` registry** (including `room_manage`) supporting Ollama, OpenAI-compatible gateways, and native Anthropic APIs, with automatic Ollama Cloud (`api.ollama.ai`, `ollama.com`, `ollama.cloud`) OpenAI-compatible `/v1/chat/completions` detection so a pasted cloud URL + API key no longer returns 401. It also features live player & room context reconciliation (`reconcile_live_player_context`) with authoritative `[LIVE_PLAYER_CONTEXT]` recency anchor, zero-API-key 3-tier `web_search` pipeline (DuckDuckGo -> Wikipedia -> Obscura), real-time `agent-tool-status` telemetry, per-device multi-tenant chat session isolation (`chat_sessions.owner_device_id`, `10 req/60s` guest IP rate limit, and `omni-a2a-default-session` isolation), **Harness²** contextual tool gating, **Experience Reflector** error recovery, and **`<<UNTRUSTED_DATA>>` + `SAFE_READ_ONLY_TOOLS` network quarantine** against prompt injection.
- **Two-Phase Cached Smart AI Auto-EQ & Headphone AutoEQ**:
  - Zero-latency Phase-1 tuning (`trackEqMemoryCache` + instant System-1 heuristic + SQLite `track_eq_cache` lookup via `ReadOnlyPool`), followed on cache miss by a `2.5s`-debounced Phase-2 `70/30` LLM + System-1 hybrid refinement persisted to `track_eq_cache` with smooth cosine interpolation, alongside Jaakko Pasanen's **AutoEQ** headphone database.
- **Lossless Physical Tag Undo (Cordis 2-Phase Undo)**:
  - Every destructive or mutating AI action snapshots original physical ID3/Vorbis/MP4 audio tags (including `year`, `title`, `artist`, `album`, `genre`) via `lofty` into `agent_undo_log` before writing, enabling exact restoration of both SQLite rows and on-disk files.
- **Progressive YouTube Streaming & Offline Chromaprint Upgrade**:
  - Instant progressive playback via `yt-dlp` + managed `ffmpeg` child processes (`StreamerState` tracks, kills, and reaps stale transcoders on track switch), bounded **64 KB** `ReaderStream` chunks and **1 MiB** (`MAX_MEDIA_RANGE_SLICE_SIZE`) `206 Partial Content` ranged slicing/relay (`relay_unranged_via_ranged_chunks`) on `/api/file` & `/api/stream`, **`StreamBuffer` `.mp3.part` `promoted_registry` handover** (`stream_buffer.rs`), and **4 MB** (`MAX_PARTIAL_SLICE_SIZE`) `206 Partial Content` slices on `omni://`.
  - Background `rusty-chromaprint` acoustic fingerprinting (`worker.rs`) deduplicates local files and hot-swaps active YouTube streams to matching local lossless tracks mid-playback (`stream_matches`).
- **High-Concurrency SQLite WAL + Lock-Free Dream Consolidation**:
  - Normalized **22-table** + 2-FTS5 + `VIEW devices` SQLite schema in `WAL` mode backed by a dedicated writer mutex and a 4-connection `ReadOnlyPool` (`PRAGMA query_only = ON`), including persistent `track_lyrics`, `rooms`, `room_queue`, and `room_requests` tables (with `room_members` kept intentionally ephemeral in RAM).
  - Background **Dream Consolidation** snapshots memory entries, drops all DB locks across LLM HTTP calls, and commits merged memories via Optimistic Concurrency Control (OCC).
- **Hardened 8-Crate Embedded `Obscura` Browser Engine**:
  - Built-in headless V8 + HTML5/DOM engine (`src-tauri/crates/obscura`) hardened with default-deny `allow_file_access = false`, SSRF `allow_private_network = false` across navigation, `fetch`/XHR, ES modules, stealth `wreq`, and CDP, lifetime-safe `Element<'page>` borrows, and bounded 500-entry MCP console capture.
- **100% Offline Privacy, Unified Design System & 3-Language Parity**:
  - 7 static self-hosted `Inter` WOFF2 weights (`public/fonts/Inter-*.woff2`, `font-src 'self' data:` CSP, zero external Google Fonts requests), custom accessible WAI-ARIA `OmniSelect.svelte` listbox (zero native `<select>` elements and zero raw emoji pictographs across the UI), OS Keychain secret storage (`3s` bounded read + `0600` local mirror; bypassed cleanly via `OMNI_DISABLE_KEYCHAIN=1` in CI), and complete localization parity across **English (`en`)**, **Vietnamese (`vi`)**, and **Chinese (`zh`)** with **736 symmetric keys across all 28 Svelte components** (+ `App.svelte`).

## Tech Stack

- **Frontend**: Svelte 5 (Runes), TypeScript, Vite, Vanilla CSS Design Tokens, Web Audio API (`webAudio.ts`), Vitest + Playwright.
- **Backend**: Rust (`omni_music`), Tauri v2, Axum (`server.rs` / `server_dispatch.rs`), Tokio, `rodio` + `cpal`, `lofty`, `rusty-chromaprint`, `songrec-lib`.
- **Database & Secrets**: SQLite (`rusqlite`, bundled) with WAL `ReadOnlyPool` & FTS5 (`porter unicode61 remove_diacritics 1`), OS Keychain (`keyring` + `secrets.rs`), JSON backend settings (`app_settings.rs`).
- **Embedded Web Engine**: `obscura` 8-crate workspace (`obscura`, `obscura-browser`, `obscura-js`, `obscura-dom`, `obscura-net`, `obscura-cdp`, `obscura-mcp`, `obscura-cli`).
- **Cryptography**: `hkdf` (`HKDF-SHA256`), `hmac` (`HMAC-SHA256`), `aes-gcm` (`AES-256-GCM`), `bcrypt`, `sha2`, `rand` (`pairing.rs`, `room.rs`).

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

2. **Type-check & Frontend Unit Tests (49 test suites / 688 tests)**:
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

5. **Run Rust, CLI, Browser E2E & Security Test Suites (Rust `src-tauri` [539 active + 1 ignored] + `Obscura` [417] + `OmniMusicCLI` [23] + Vitest [688] + 14 Playwright E2E specs [96; 48 mocked in CI] + Python adversarial suites)**:
   ```bash
   OMNI_DISABLE_KEYCHAIN=1 cargo test --manifest-path src-tauri/Cargo.toml
   cargo test --manifest-path src-tauri/crates/obscura/Cargo.toml --workspace
   OMNI_DISABLE_KEYCHAIN=1 OMNI_PORT=38712 python3 tests/e2e_pairing.py --self-test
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

- [`docs/architecture.md`](docs/architecture.md) — Dual-Host Tauri/Axum architecture, Collaborative Listening Rooms v2 (Café Multi-Tenant Security, `guest_token`, `member_token`, Pinned Rooms, Song Requests), 4-way mutual exclusion, PAKE v2, `ReadOnlyPool`, DSP/WebAudio, and `Obscura` crates.
- [`docs/database_schema.md`](docs/database_schema.md) — Full 22-table + 2-FTS5 + `VIEW devices` SQLite WAL schema (`room_requests`, per-device `chat_sessions.owner_device_id`), ephemeral `room_members`, `ReadOnlyPool`, and `settings.json` / Keychain storage.
- [`docs/features_flow.md`](docs/features_flow.md) — Detailed sequence & state flows for the 39-tool AI Agent (`room_manage` v2 + per-device chat isolation), Collaborative Listening Rooms v2, Café Guest QR access, 4-way mutual exclusion, PAKE v2 pairing, progressive streaming, two-phase Smart Auto-EQ, and Cordis Undo.
- [`PROJECT_ANALYSIS.md`](PROJECT_ANALYSIS.md) — Exhaustive file-by-file architectural dissection & G1–G19 + Phase 4 Rooms + Milestone V2 Café Multi-Tenant Hardening audit record.

## License

Licensed under the **GNU Affero General Public License v3.0 only (`AGPL-3.0-only`)**. See [`LICENSE`](LICENSE) and [`NOTICE`](NOTICE) for full license terms and third-party attributions.
