# Changelog

All notable changes to **Omni Music** (`omni_spotify`) are documented in this file.
Format follows [Keep a Changelog](https://keepachangelog.com/en/1.1.0/), and versions follow [Semantic Versioning](https://semver.org/).

## [0.1.0] - 2026-12-30

### Added
- **Desktop & LAN Music Hub (`Tauri v2` + `Svelte 5` + `Rust`)**: Dual-channel `rodio`/`cpal` audio engine with 10-band Biquad IIR Equalizer, anti-clipping pre-gain, `0-12s` crossfade, on-demand `OutputStream` with `5s` CoreAudio idle hibernation, `300x300` Mini-Player, Shazam-like microphone recognition (`songrec-lib`), and responsive layout down to `320x480`.
- **Graph Agent Protocol (`GAP 0.1.0-rc.1` / `v2.2.0`, Milestone M23 + M22 + `v2.1.1` parity, commit `cf8fba4`)**:
  - 22 zero-fork vendored GAP crates (`100% #![forbid(unsafe_code)]`) plus 5 stub adapters (`gap-ngc-browser`, `gap-ngc-computer`, `gap-ngc-docs`, `gap-ngc-lsp`, `gap-ngc-media`).
  - 7 Native Graph Connectors exposing `148` typed GAP-QL operations (`0` opaque `JSON` scalars) behind a single Tauri IPC command (`gap_execute`) and unified Axum router (`:37711`) plus `NGC-over-UDS` (`~/.gap/run/omni-music.sock`).
  - Default-deny Cedar RBAC (`TransportOrigin` provenance barrier, live `SessionRiskTracker` Rule-of-Two), Ed25519 `ApprovalGate` with tenant/branch/TTL proofs, Aho-Corasick redactor, `RotatingNegativeShield`, and `GAPB` v1 binary IPC with LMAX Disruptor rings.
  - A2A `RuntimeProfile` (`lite`, zero-fingerprint, `FleetIntrospectionPolicy::disabled()`), validated `A2aStreamEvent::ProgressUpdate`, dual-signed `/.well-known/agent-card.json`, and 5-Meta-Tool AI Librarian with optional System-1 fast brain (Laya ONNX, Gemini Decision, Jev).
- **Collaborative Listening Rooms v2**: Server-authoritative synchronized playback (`1s` monotonic ticker + 3-zone Web PLL drift controller), rotatable Café Guest QR codes, TV display layout, song request queue with voting, auto-play queue toggle, live room editing, `90s` stale-member auto-succession, and 4-way mutual exclusion.
- **Zero-Cleartext PAKE v2 & Companion CLI**: Crockford Base32 pairing (`HKDF-SHA256` + mutual `HMAC-SHA256` + `AES-256-GCM`) and `OmniMusicCLI` (`omnimusic`) with 22 subcommands and stdio MCP bridging.
- **Storage, Offline Privacy & Localization**: 22-table SQLite WAL `library.db` with `ReadOnlyPool` + 4 isolated GAP WAL stores (`context.db`, `tasks.db`, `audit.db`, `idempotency.db`), Cordis physical tag undo (`lofty`), `rusty-chromaprint` lossless stream upgrade, 7 self-hosted `Inter` WOFF2 weights, and `889` symmetric `en`/`vi`/`zh` locale keys.
- **GitHub Pages Site & Release Automation**: Bilingual EN/VI product site in `web/` (Graphite & orange equalizer-bar motif, interactive Dual-Channel/EQ control, GAP `v2.2.0` SVG architecture diagram, bandwidth slider, FAQ, setup checklist, `DESIGN.md`, `llms.txt`), upgraded CI, GitHub Pages deployment workflow, multi-OS Tauri v2 release workflow, and `scripts/bump-version.mjs`.
