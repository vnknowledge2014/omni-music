# TEST_INFRA.md — Omni Music E2E & Integration Test Infrastructure

> **Document Type**: Test Infrastructure Architecture & Execution Protocol  
> **Target Scope**: Bug Fixes (Wave B: B1–B14) & Room Multi-Client Feature (Wave R: R1–R7, Features 15–29)  
> **Standard**: 4-Tier Opaque-Box Requirement-Driven Verification Matrix  
> **Workspace**: Repository root (`omni_spotify`)

---

## 1. Overview & Test Philosophy

The Omni Music test suite provides automated, deterministic, and opaque-box verification across desktop (Tauri v2 + Rust) and web/LAN (Svelte 5 + WebAudio + SSE) environments. Tests validate behavior and interface contracts derived directly from `PROJECT.md` and `room_feature_master_plan.md`.

### Core Verification Principles
1. **Opaque-Box Requirement Validation**: Tests exercise functional contracts, boundary tolerances, and public APIs rather than internal implementation details.
2. **Deterministic Output Derivation**: Expected outputs for all 31 features are sourced from documented specifications, mathematical protocol properties, or reference oracles.
3. **Progressive Testability**: Tests execute cleanly in the current environment while dynamically asserting contracts for upcoming milestone components.
4. **Zero-Flake & Isolated State**: Each test sets up independent state, polyfills required browser/Tauri boundaries, and cleans up global singletons.

---

## 2. Test Architecture & Runner Setup

### Test Environment Stack
- **Test Runner**: Vitest 4.1.x (`vitest run`)
- **Runtime Environment**: Node.js v24.x (`environment: 'node'`)
- **Component System**: Svelte 5 with runes compiler support (`@sveltejs/vite-plugin-svelte`)
- **Global Setup File**: `src/test/setup.ts`
  - Tauri Core IPC mock (`invoke`, `convertFileSrc`)
  - Tauri Event system mock (`listen`, `emit`)
  - Tauri Dialog & Plugin FS mocks
  - Browser globals: `localStorage` store polyfill and `navigator.mediaSession` mock

### Directory Layout
```
src/test/
├── setup.ts                               # Vitest global environment bootstrap
├── e2e_rooms_and_bugs.test.ts             # 4-Tier E2E Master Test Suite (31 Features)
├── gap_protocol_e2e.test.ts               # GAP-QL 131-op catalog, batch & transport parity
├── backend.test.ts                        # GAP-QL / IPC transport layer tests
├── audio-utils.test.ts                    # Audio formatting and parsing tests
├── trackNormalize.adversarial.test.ts     # Fuzzing and duration healing tests
└── ...                                    # Additional unit and challenger suites (50 files / 693 tests)
```

---

## 3. 4-Tier Test Methodology

The master E2E suite (`src/test/e2e_rooms_and_bugs.test.ts`) organizes all 31 features into four distinct tiers:

```
┌──────────────────────────────────────────────────────────────┐
│ Tier 4: Real-World Scenarios                                 │
│  - Café room multi-client sync & drift compensation          │
│  - Cloudflare tunnel reconnection & state reconciliation     │
│  - Device playback handoff under concurrency                 │
└──────────────────────────────┬───────────────────────────────┘
                               │
┌──────────────────────────────┴───────────────────────────────┐
│ Tier 3: Cross-Feature Interactions                           │
│  - 4-Way mutual exclusion: Idle ↔ Personal ↔ Mirror ↔ Room   │
│  - Concurrent remote transfer races & token fencing          │
│  - MediaSession dispatch across operational modes            │
└──────────────────────────────┬───────────────────────────────┘
                               │
┌──────────────────────────────┴───────────────────────────────┐
│ Tier 2: Boundary & Corner Cases                              │
│  - Malformed lyrics fuzzing, million-line DOS resilience     │
│  - Rapid seek storms, zero/NaN duration clamping             │
│  - Reconnect exponential backoff sequences (1s..30s)         │
│  - Room password brute force, IP rate limits, capacity caps  │
└──────────────────────────────┬───────────────────────────────┘
                               │
┌──────────────────────────────┴───────────────────────────────┐
│ Tier 1: Feature Coverage                                     │
│  - 14 Bug Fixes (B1–B14)                                     │
│  - 15 Room Specifications (R-DB, R-State, R-Cmd, R-SSE, etc) │
└──────────────────────────────────────────────────────────────┘
```

### Tier 1: Feature Coverage
- **B1**: `parseSyncedLyrics` null/non-string/empty guard and call site safety.
- **B2**: `createAudioBridge().stop()` method availability across web and native bridges.
- **B3**: `playTrack()` mutual exclusion sending `transfer` to active remote speaker.
- **B4**: `transfer` command handler triggering synchronous `audio.stop()` and engine reset.
- **B5**: Mirror mode entry invoking `audio.stop()` to release audio hardware.
- **B6**: AI Agent `agent-playback-control` mutual exclusion enforcement.
- **B7**: SSE exponential backoff reconnection and reset on successful `call()`.
- **B8**: `MediaSession` prev/next mirroring guard forwarding to remote owner.
- **B9**: `togglePlay()` race resolution when async `resume()` fails.
- **B10**: `playTrack()` preservation of deduped track reference in `currentTrack`.
- **B11**: Mini-player progress bar scrubbing and debounce state.
- **B12**: Seek duration fallback to `Infinity` when duration is 0/pending.
- **B13**: `WebAudioPlayer.destroy()` teardown of DOM element and `AudioContext`.
- **B14**: `mirrorWatchdog` interval handle tracking and cleanup.
- **R-DB to R-Clean (Features 15–29 + V2/V3 Hardening)**: SQLite schema validation (`rooms`, `room_queue`, `room_requests`), `RoomState` in-memory lifecycle, **33 `room_*` command contracts + `get_room_share_info`** (`93` total HTTP-exposed commands: `45 read + 21 playback + 27 write`), **11 room SSE broadcast events** (including `room-created`, `room-meta-changed`, `room-reported`, `room-reports-changed`), 5/min password rate limit (with tunnel-aware `{ip}:{dev_id}` keying), `roomSync` store state machine (with Shared SSE Leader & 3-zone PLL drift sync), Dual-Channel (`Personal` / `Room`) switcher, shared invite URL (`?token=...&room=...`) autoplay unlock, in-room Owner metadata edit (`edit-room-dialog`), **736-key** i18n symmetry across `28` Svelte components, and **2-hour (`7200s`) auto-cleanup** with `is_pinned` café room immunity.

### Tier 2: Boundary & Corner Cases
- **Fuzzing & Inputs**: Malformed LRC, surrogate pairs, null bytes, multi-timestamp lines.
- **Stress & Storms**: 50 rapid seek invocations within 5ms.
- **Timing & Backoff**: 20 consecutive SSE drops verifying progression: `1s, 2s, 4s, 8s, 16s, 30s...`
- **Security Boundaries**: Brute force room passwords triggering 429 after 5 failed attempts per IP.
- **Resource Limits**: 32 active rooms maximum (`MAX_ACTIVE_ROOMS = 32`, idle empty rooms excluded); 33rd creation rejected.

### Tier 3: Cross-Feature Interactions
- **4-Way Mutual Exclusion**: Transitions across Idle, Standalone Personal Playback, Remote Spotify-Connect Mirroring, and Collaborative/Café Room Sync.
- **Concurrent Races**: Simultaneous transfer requests with monotonic generation fencing.
- **Media Control Forwarding**: Key events routed correctly based on active mode (Local vs. Mirror vs. Room DJ vs. Room Listener).

### Tier 4: Real-World Scenarios
- **Scenario 1 (Café Multi-Client Sync)**: Quán A server broadcasts position; Quán B browser client via Cloudflare tunnel syncs playback with drift threshold (< 2.0s tolerance).
- **Scenario 2 (Tunnel Glitch & Recovery)**: 15-second tunnel outage during track change; reconnects with exponential backoff and jumps to current track without audio collision.
- **Scenario 3 (Device Handoff)**: Desktop native playback transfers cleanly to mobile web browser at exact millisecond timestamp.

---

## 4. Execution & Verification Commands

### Run Master E2E Suite
```bash
# Execute only the E2E rooms and bugs test suite
npx vitest run src/test/e2e_rooms_and_bugs.test.ts
```

### Run Full Frontend Test Suite
```bash
# Execute all unit, challenger, and E2E vitest files
npx vitest run
```

### Verify TypeScript & Svelte Types
```bash
# Verify zero errors in type checking
npm run check
```

### Run Backend Rust Tests
```bash
# Verify Rust unit and integration tests (574 active tests in src-tauri + 1 #[ignore])
OMNI_DISABLE_KEYCHAIN=1 cargo test --manifest-path src-tauri/Cargo.toml
```

---

## 5. Traceability Matrix

| Feature ID | Scope | Inventory Feature | E2E Test Suite Section |
|------------|-------|-------------------|------------------------|
| 1 | M1 | B1: Lyrics TypeError Guard | Tier 1: Feature Coverage §B1 |
| 2 | M1 | B2: Audio Bridge `stop()` | Tier 1: Feature Coverage §B2 |
| 3 | M1 | B3: PlayTrack Mutual Exclusion | Tier 1: Feature Coverage §B3 |
| 4 | M1 | B4: Transfer Handler Stop | Tier 1: Feature Coverage §B4 |
| 5 | M1 | B5: Mirror Entry Stop | Tier 1: Feature Coverage §B5 |
| 6 | M1 | B6: Agent Playback Mutual Exclusion | Tier 1: Feature Coverage §B6 |
| 7 | M1 | B7: SSE Exponential Backoff | Tier 1: Feature Coverage §B7 |
| 8 | M1 | B8: MediaSession Mirror Guard | Tier 1: Feature Coverage §B8 |
| 9 | M1 | B9: `togglePlay()` Race Fix | Tier 1: Feature Coverage §B9 |
| 10 | M1 | B10: `playTrack()` Dedup Preservation | Tier 1: Feature Coverage §B10 |
| 11 | M1 | B11: Mini-Player Seek Scrubbing | Tier 1: Feature Coverage §B11 |
| 12 | M1 | B12: Seek Duration Clamp Fix | Tier 1: Feature Coverage §B12 |
| 13 | M1 | B13: `WebAudioPlayer` Teardown | Tier 1: Feature Coverage §B13 |
| 14 | M1 | B14: `mirrorWatchdog` Teardown | Tier 1: Feature Coverage §B14 |
| 15 | M2 | R-DB: Room Database Migrations | Tier 1: Feature Coverage §R-DB |
| 16 | M2 | R-State: Backend Room State | Tier 1: Feature Coverage §R-State |
| 17 | M2 | R-Cmd: Room Backend Commands | Tier 1: Feature Coverage §R-Cmd |
| 18 | M2 | R-Disp: Server Command Dispatch | Tier 1: Feature Coverage §R-Disp |
| 19 | M2 | R-SSE: Room SSE Events | Tier 1: Feature Coverage §R-SSE |
| 20 | M2 | R-Sec: Rate Limiting & Room Limit | Tier 1: Feature Coverage §R-Sec |
| 21 | M3 | R-Store: `roomSync.svelte.ts` | Tier 1: Feature Coverage §R-Store |
| 22 | M3 | R-UI-Rooms: `RoomsView.svelte` | Tier 1: Feature Coverage §R-UI-Rooms |
| 23 | M3 | R-UI-Room: `RoomView.svelte` | Tier 1: Feature Coverage §R-UI-Room |
| 24 | M3 | R-Nav: Navigation & Routing | Tier 1: Feature Coverage §R-Nav |
| 25 | M3 | R-i18n: Locale Symmetry | Tier 1: Feature Coverage §R-i18n |
| 26 | M3 | R-Cap: Host Capabilities Parity | Tier 1: Feature Coverage §R-Cap |
| 27 | M4 | R-MutEx: Room ↔ Device Sync Exclusivity | Tier 1: Feature Coverage §R-MutEx |
| 28 | M4 | R-Agent: Agent Room Integration | Tier 1: Feature Coverage §R-Agent |
| 29 | M4 | R-Clean: Auto Cleanup Daemon | Tier 1: Feature Coverage §R-Clean |
| 30 | M-E2E | E2E-Suite: Requirements Test Suite | Full E2E Test Suite (Tiers 1–4) |
| 31 | M5 | Final-Harden: Adversarial Verification | Tier 2 Fuzzing & Tier 5 Invariants |
