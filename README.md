# Omni Music

[![CI](https://github.com/vnknowledge2014/omni-music/actions/workflows/ci.yml/badge.svg)](https://github.com/vnknowledge2014/omni-music/actions/workflows/ci.yml)
[![Pages](https://github.com/vnknowledge2014/omni-music/actions/workflows/pages.yml/badge.svg)](https://vnknowledge2014.github.io/omni-music/)
[![Release](https://github.com/vnknowledge2014/omni-music/actions/workflows/release.yml/badge.svg)](https://github.com/vnknowledge2014/omni-music/releases)
[![License: PolyForm Noncommercial 1.0.0](https://img.shields.io/badge/license-PolyForm--Noncommercial--1.0.0-ff4a1f)](LICENSE)
[![Disclaimer](https://img.shields.io/badge/status-demo%20%7C%20non--commercial-18191b)](DISCLAIMER.md)

**Product Website:** [https://vnknowledge2014.github.io/omni-music/](https://vnknowledge2014.github.io/omni-music/)

> [!IMPORTANT]
> **Omni Ecosystem Demo · Infinite Agent Labs — Non-Commercial & Non-Production Notice**
>
> **Omni Music** is a technical demonstration showcase of the **Omni Ecosystem**, developed by **Infinite Agent Labs**. This repository is licensed strictly under **[`PolyForm-Noncommercial-1.0.0`](LICENSE)** for **personal research, study, evaluation, and non-commercial demonstration only**.
>
> - **No commercial or production use:** Commercial use, production deployment, hosted services, monetization, or business operations competing directly with official music/streaming platforms are strictly prohibited.
> - **Future paid data commitment:** If **Omni Music** ever becomes an official commercial or production product, Infinite Agent Labs will exclusively use **official paid, commercially licensed APIs and data channels**.
> - **Brand reservation & non-affiliation:** All rights to the **"Omni Music"**, **"Omni"**, and **"Infinite Agent Labs"** names and marks are reserved — no trademark license is granted by `LICENSE`. Independent demo; not affiliated with or endorsed by any third-party platform.
> - **Disclaimer:** Provided **"AS IS"** without warranty or liability. See [`DISCLAIMER.md`](DISCLAIMER.md) (English & Tiếng Việt) for complete terms.

**Omni Music** is a local-first, privacy-preserving hybrid desktop and LAN music hub built on the **Graph Agent Protocol (`GAP 0.1.0-rc.1` / `v2.2.0`, Milestone M23 + M22 + `v2.1.1` cross-platform parity, commit `cf8fba4`)** and powered by a dual-system AI architecture. Built with **Tauri v2**, **Svelte 5 (Runes)**, and **Rust**, it unifies audiophile local playback, progressive YouTube streaming with automatic lossless upgrade, Connect-style multi-device LAN sync, Collaborative Listening Rooms v2, `7` Native Graph Connectors (`148` typed GAP-QL operations, `0` opaque `JSON` scalars anywhere) guarded by **Cedar** policy (`OPS-056` `TransportOrigin` provenance + live **`SessionRiskTracker`** Rule-of-Two) + **Ed25519** human approval, LMAX Disruptor wait-free rings & `GAPB` v1 binary IPC, `NGC-over-UDS` (`~/.gap/run/omni-music.sock`), A2A `RuntimeProfile` (`lite`, zero-fingerprint, `FleetIntrospectionPolicy::disabled()`), and an autonomous **5-Meta-Tool GAP AI Librarian**.

## Download & Releases

- Prebuilt desktop bundles for **macOS** (`arm64` / `x64` `.dmg`), **Linux** (`.deb`, `.AppImage`), and **Windows** (`.msi`, `.exe`) plus `SHA256SUMS.txt` are published automatically on [GitHub Releases](https://github.com/vnknowledge2014/omni-music/releases) whenever a `v*.*.*` tag is pushed.
- **NixOS**: Run the `.AppImage` with `appimage-run` (or enable `programs.appimage.enable = true;`), or build from source inside the repo's reproducible `nix develop` shell ([`flake.nix`](flake.nix)).
- Release notes are maintained in [`CHANGELOG.md`](CHANGELOG.md).
- To bump versions across `package.json`, `src-tauri/tauri.conf.json`, `src-tauri/Cargo.toml`, `web/index.html`, and `web/app.js`:
  ```bash
  node scripts/bump-version.mjs 0.2.0
  node scripts/bump-version.mjs --check
  ```

## Key Features

- **Graph Agent Protocol (`GAP 0.1.0-rc.1` / `v2.2.0`, Milestone M23 + M22 + `v2.1.1`, `cf8fba4`) Semantic Control Plane (`src-tauri/crates/gap/`, `gap_gateway/`, `connectors/`, `omni_music.cedar`)**:
  - **22 Zero-Fork Vendored Crates (`100% #![forbid(unsafe_code)]`) + 5 Stubs**: `gap-core`, `gap-proto`, `gap-ql`, `gap-index`, `gap-ingest`, `gap-store`, `gap-sec` (`fips204 0.5.2`), `gap-balance`, `gap-route`, `gap-plan`, `gap-ngc-sdk`, `gap-snapshot`, `gap-exec`, `gap-s1`, `gap-transport`, `gap-net`, `gap-models`, `gap-server`, `gap-testkit`, `gap-mcp`, `gap-agui`, `gap-a2a` (plus stubs `gap-ngc-browser`, `gap-ngc-computer`, `gap-ngc-docs`, `gap-ngc-lsp`, `gap-ngc-media`).
  - **7 In-Process Native Graph Connectors (`148` Typed GAP-QL Operations, `0` opaque `JSON` scalars, `7/7` idempotency)**: `library`, `audio`, `sync` (incl. remote `clientRoomAction`), `rooms`, `media` (`TrustTier::T2`), `librarian`, and `system`, with batch `addTracksToPlaylist`, self-describing `Describe` annotations/examples, and Rust-layer field projection.
  - **Adaptive Hardware-Symbiotic Engine & Hardened Security**: `HardwareProfile`, `AdaptiveEngineConfig`, Aho-Corasick `Redactor`, Cedar equivalence-class bitset evaluator, `RotatingNegativeShield`, `gap-approval-v2` tenant/branch/TTL proofs, `0o700`/`0o600` `gap-store` permissions, IMDS `EgressGuard` hardening, `RUN-108` Pre-Parse `ResponseCache` Fast-Path, Diamond `NonBlockingAuditSequencer`, `DisruptorSubscriptionHub`, `MicroBatchCoalescer`, `SnapshotCache`, 3-state CAS `IdempotencyStore`, `GAPB` v1 binary IPC, and `NGC-over-UDS` (`~/.gap/run/omni-music.sock`).
  - **A2A `RuntimeProfile::lite()` & Dual-Signed Agent Card**: Zero-fingerprint `lite` profile (`LocalOnly`, `Free`, `Hybrid`), `FleetIntrospectionPolicy::disabled()` (`/a2a/v1/fleet/runtime` returns `404`), validated `A2aStreamEvent::ProgressUpdate`, dual-signed `/.well-known/agent-card.json`, and `/readyz` reporting `gapVersion: "2.2.0"` and `a2aRuntimeProfile: "lite"`.
  - **Cedar Default-Deny Authorization & Input Sanitization (`policies/omni_music.cedar`, `caller_ctx.rs`)**: Single-tenant `OMNI_TENANT_ID = "omni-music"` policy enforcing `read < playback < write`, `host:desktop`, `OPS-056` `TransportOrigin` provenance barrier, `forbid-mutate-tainted-dataflow`, live `SessionRiskTracker` Rule-of-Two (`riskScore >= 100`), SSRF/secret guards (C1), and `deviceId` anti-spoofing (C2).
  - **Ed25519 `ApprovalGate` & Isolated WAL Stores**: Destructive mutations pause via `ErrorCode::ApprovalRequired` and resume upon Desktop confirmation signed with `{app_data_dir}/gap/approval_ed25519.key`. Protocol state lives in 4 isolated WAL DBs (`context.db`, `tasks.db`, `audit.db`, `idempotency.db`) under `{app_data_dir}/gap/`.

- **Dual-Host Desktop & Web/LAN Hub (`:37711`)**:
  - **Single Tauri IPC Command (`gap_execute`)**: Frontend `call()` / `callBatch()` maps all operations cleanly to Desktop `gap_execute` or HTTP `POST /graphql?op=<cmd>`, with live subscriptions over `POST /graphql/stream` and streaming AI chat over `POST /ag-ui`.
  - **Desktop Mode**: Dedicated **Dual-Channel** Rust DSP thread (`Personal` + `Room` independent `rodio` + `cpal` sinks with on-demand `OutputStream` and `5s` CoreAudio idle hibernation), 10-band Biquad IIR Equalizer with anti-clipping pre-gain, `0-12s` crossfade, instant `PlayerBar` source switching, `320x480` responsive minimum floor, `300x300` Mini-Player, OS media keys, acoustic-fingerprint mic recognition (`songrec-lib`), rapid-skip coalescing, and macOS Siri Shortcuts (`omnimusic://ai?text=...`).
  - **Web / LAN & Café Guest QR Mode**: Embedded Axum server (`127.0.0.1:37711` default, `0.0.0.0:37711` LAN) with rotatable Café Guest QR codes, TV display view, shareable room links (`?token=...&room=...`), Shared SSE Leader election (`BroadcastChannel`), autoplay unlock banner, Web Audio API 10-band EQ (`webAudio.ts`), and single-active-speaker handoff.

- **Collaborative & Café Listening Rooms v2 (`room.rs` & `roomSync.svelte.ts`)**:
  - Server-authoritative synchronized rooms (`1s` monotonic ticker + 3-zone Web PLL drift controller), live room editing, unified local + YouTube song requests with voting, auto-play queue toggle, room presets, pinned café rooms, moderation reporting, constant-time `member_token` protection, `90s` auto-succession, and 4-way mutual exclusion.

- **PAKE v2 Zero-Cleartext Pairing & `OmniMusicCLI`**:
  - Random 8-char Crockford Base32 pairing codes (`HKDF-SHA256` + mutual `HMAC-SHA256` + `AES-256-GCM` over `/api/pairing/ws`), per-IP rate limiting, and fail-closed lockout.
  - Companion **`OmniMusicCLI` (`omnimusic`)** with 22 subcommands, global `--json` output, and dual-mode stdio MCP server (`omnimusic mcp` / `omnimusic mcp --gap`).

- **Dual-System AI Librarian, Smart Auto-EQ, Chromaprint Upgrade & Cordis Undo**:
  - **System-1 Fast Brain** (`Ollama`, `Gemini Decision 2`, `Jev/OpenJev`, optional `@receptron/laya` ONNX on `:8788`) for millisecond zero-LLM routing, prompt-injection scoring, and lyric candidate ranking.
  - **System-2 5-Meta-Tool GAP Agent** (`gap_search`, `gap_describe`, `gap_query`, `gap_mutate`, `gap_task`) with token streaming, Ollama Cloud/OpenAI/Anthropic support, multi-tenant chat session isolation, and `<gap:untrusted>` quarantine.
  - **Two-Phase Cached Smart Auto-EQ** (`track_eq_cache` + AutoEQ headphone profiles), **`rusty-chromaprint`** automatic lossless upgrade from YouTube streams, **Cordis Physical Tag Undo** (`lofty` snapshots in `agent_undo_log`), **22-table SQLite WAL `library.db`** with `ReadOnlyPool`, **7 self-hosted `Inter` WOFF2 weights**, and **`889` symmetric `en`/`vi`/`zh` locale keys**.

## Tech Stack

- **Frontend**: Svelte 5 (Runes), TypeScript, Vite 8, Vanilla CSS Design Tokens, GAP-QL Client (`gapClient.ts` / `gapOperations.ts`), Web Audio API (`webAudio.ts`), Vitest + Playwright.
- **Backend**: Rust (`1.98.1` for vendored GAP `edition = "2024"` crates), Tauri v2, unified Axum (`server.rs` / `gap_gateway/`), Tokio, `rodio` + `cpal`, `lofty`, `rusty-chromaprint`, `songrec-lib`.
- **Database & Secrets**: SQLite (`rusqlite 0.43.0` bundled) WAL `ReadOnlyPool` + FTS5 (`library.db`) + 4 isolated GAP WAL stores, OS Keychain (`OMNI_DISABLE_KEYCHAIN=1` in CI).
- **Embedded Web Engine**: Hardened 8-crate `obscura` headless browser workspace (`src-tauri/crates/obscura`).

## Prerequisites

1. **Node.js** (`22+`, Vite 8 requirement) & **npm**
2. **Rust** (`1.98.1+` stable, with `clippy`)
3. **`ffmpeg`** & **`yt-dlp`** in `PATH`
4. **Optional**: Python `3.10+` (`stable-ts`, `torch`) for AI synced lyrics; `@receptron/laya` (`npm install --no-save @receptron/laya`) for local System-1 ONNX; `OmniMusicCLI` (`omnimusic`).

### NixOS Setup

1. **Run a prebuilt `.AppImage` release**:
   ```nix
   # /etc/nixos/configuration.nix
   programs.appimage.enable = true;
   programs.appimage.binfmt = true;
   environment.systemPackages = with pkgs; [ ffmpeg yt-dlp appimage-run ];
   ```
   ```bash
   appimage-run ./Omni\ Music_*.AppImage
   ```
2. **Develop or build from source via [`flake.nix`](flake.nix)**:
   ```bash
   nix develop
   npm install
   WEBKIT_DISABLE_DMABUF_RENDERER=1 npm run tauri dev
   ```
   *(Set `WEBKIT_DISABLE_DMABUF_RENDERER=1` on Wayland or NVIDIA if WebKit renders blank. Vendored GAP crates require `rustc >= 1.98.1`.)*

## Setup, Verification & Build

1. **Install dependencies**:
   ```bash
   npm install
   ```

2. **Type-check & Frontend Unit Tests (59 suites / 773 tests)**:
   ```bash
   npm run check
   npm test
   ```

3. **Lint Rust Backend & Embedded `Obscura` Workspace**:
   ```bash
   OMNI_DISABLE_KEYCHAIN=1 cargo clippy --manifest-path src-tauri/Cargo.toml --all-targets -- -D warnings
   cargo clippy --manifest-path src-tauri/crates/obscura/Cargo.toml --workspace --all-targets -- -D warnings
   ```

4. **Run Rust Library Tests (540 passed, 0 failed, 1 ignored) & PAKE Self-Tests**:
   ```bash
   OMNI_DISABLE_KEYCHAIN=1 cargo test --manifest-path src-tauri/Cargo.toml --lib
   OMNI_DISABLE_KEYCHAIN=1 OMNI_PORT=38712 python3 tests/e2e_pairing.py --self-test
   ```

5. **Run in Development Mode or Build macOS `.app` Bundle**:
   ```bash
   npm run tauri dev
   ./install.sh --build
   ```

## Documentation

- [`flake.nix`](flake.nix) — Reproducible NixOS `devShell` with WebKitGTK, GTK3, ALSA, D-Bus, OpenSSL, Node 22, Rust, `ffmpeg`, and `yt-dlp`.
- [`web/`](web/) — Static bilingual GitHub Pages product website (`DESIGN.md`, `llms.txt`, Apple-style keynote commercial & 3-chapter demo videos, interactive DSP showcase, GAP `v2.2.0` SVG architecture diagram).
- [`docs/architecture.md`](docs/architecture.md) — Architecture reference for GAP gateway, Cedar RBAC, Dual-Channel DSP, Listening Rooms v2, and `Obscura`.
- [`docs/database_schema.md`](docs/database_schema.md) — `library.db` schema and the 4 isolated `{app_data_dir}/gap/` WAL stores.
- [`docs/features_flow.md`](docs/features_flow.md) — End-to-end sequence flows for the AI Librarian, Rooms v2, PAKE v2, Smart Auto-EQ, and Cordis Undo.
- [`CHANGELOG.md`](CHANGELOG.md) — Version history and release notes.

## License & Disclaimer

Licensed strictly for **non-commercial purposes** under the **PolyForm Noncommercial License 1.0.0 (`PolyForm-Noncommercial-1.0.0`)**.

- **Omni Music**, **Omni**, and **Infinite Agent Labs** names and marks are reserved — no trademark license is granted.
- See [`LICENSE`](LICENSE), [`DISCLAIMER.md`](DISCLAIMER.md) (English & Tiếng Việt), and [`NOTICE`](NOTICE) for full non-commercial terms, future paid-data commitment, warranty disclaimer, and third-party attributions (`Obscura` `Apache-2.0`, `GAP` `Apache-2.0`, `Inter` `OFL-1.1`).
