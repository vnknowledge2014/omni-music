# Omni Music — End-to-End Verification Guide

This guide runs the full verification matrix that **cannot be executed inside a restricted coding-agent sandbox** because it needs to bind/listen on `localhost` ports and spawn the Omni Music desktop server.

Run this guide on the **host macOS machine** where the repo lives.

---

## Quick Start

```bash
cd <path-to>/omni_spotify
chmod +x run_e2e_tests.sh
./run_e2e_tests.sh
```

The script exits with code `0` when everything passes. If any suite fails, it exits `1` and prints `❌ FAIL` lines.

---

## What the Script Verifies

| Phase | Suite | Why it must run outside the sandbox |
|---|---|---|
| Static checks | `npm run check`, `npm run build` | Network/Tauri asset builds |
| Static checks | `cargo clippy` backend + Obscura | Full crate graph |
| Unit tests | `npm test` (693 Vitest across 50 suites, incl. `gap_protocol_e2e.test.ts`) | Already passes in sandbox too |
| Unit tests | `OMNI_DISABLE_KEYCHAIN=1 cargo test` backend (574 active tests + 1 `#[ignore]`) | Keychain timing/signature issues |
| Unit tests | `cargo test --manifest-path src-tauri/crates/obscura/Cargo.toml --workspace` (417 tests) | V8 isolate spawning |
| Self-test | `OMNI_DISABLE_KEYCHAIN=1 OMNI_PORT=38712 python3 tests/e2e_pairing.py --self-test` | Binds isolated mock server on `127.0.0.1:38712` (never collides with live `:37711`) |
| Offline PAKE | `python3 tests/adversarial_pake_verification.py` | Cryptographic & constant-time PAKE v2 verification |
| Live server | `python3 tests/adversarial_challenge.py` | Connects to `:37711` |
| Live server | `python3 tests/challenger_stress_harness.py` | Connects to `:37711` |
| Live server | `python3 tests/challenger_m2_r2_empirical_test.py` | Connects to `:37711` |
| CLI live | `python3 tests/test_omnimusic_cli_adversarial.py` (57 checks) | Spawns `omnimusic` + connects natively to `:37711/graphql`, `/mcp`, `/message:send`, `/readyz` |
| Browser E2E | `OMNI_HOST=127.0.0.1 OMNI_PORT=37711 npx playwright test` (96 tests across 14 spec files; 48 tests across 11 specs in mocked CI) | Binds `127.0.0.1:5180` + isolated test ports (`:38788`, `:38798`, `:38799`) and launches Chromium/WebKit |

---

## Environment Variables

| Variable | Default | Meaning |
|---|---|---|
| `OMNI_HOST` | `127.0.0.1` | Host where the desktop HTTP server listens |
| `OMNI_PORT` | `37711` | Omni Music control-plane port |
| `SKIP_BUILD` | unset | Set to `1` to skip `npm run build` and `cargo clippy` |
| `SKIP_DESKTOP` | unset | Set to `1` if you already started the desktop app manually |
| `SKIP_OBSCURA` | unset | Set to `1` to skip the Obscura workspace tests |

---

## Common Run Modes

### A. Full unattended run (script starts Tauri dev)

```bash
./run_e2e_tests.sh
```

Best for CI or a fresh checkout. The script waits up to **90 seconds** for the desktop server to be ready.

### B. Use an already-running release app

Build or install the release app first:

```bash
npm run build
npm run tauri build
# or
open src-tauri/target/release/bundle/macos/Omni\ Music.app
```

Then run only the live tests:

```bash
SKIP_DESKTOP=1 ./run_e2e_tests.sh
```

### C. Fast re-run after code changes

Skip the slow build and Obscura tests:

```bash
SKIP_BUILD=1 SKIP_OBSCURA=1 ./run_e2e_tests.sh
```

### D. Test against a different host/port

```bash
OMNI_HOST=192.168.1.50 OMNI_PORT=37711 SKIP_DESKTOP=1 ./run_e2e_tests.sh
```

---

## Manual Smoke Test for the Two Fixed Bugs

After the app is running, verify the two bugs we fixed:

### 1. AI Chat no longer reports 401 Unauthorized

1. Open **Settings → AI Librarian**.
2. Paste your **Ollama cloud API key**.
3. Click **Save**.
4. Open **Omni AI Chat** and send any message.

**Expected:** The chat responds normally. No `401 Unauthorized`, no `KeyStatus::NotConfigured` toast.

### 2. AI "play" command actually starts playback

1. Make sure no track is currently playing.
2. In **Omni AI Chat**, type:
   ```text
   Phát bài Nguồn cội của Phan Mạnh Quỳnh
   ```
   (or any track/artist you know exists in the library or YouTube catalog).
3. Press Enter.

**Expected:**
- The assistant replies that it is playing the track.
- The **PlayerBar** shows that track title/artist.
- The **progress bar begins to move** and the play button becomes a pause button.

If the assistant replies "playing" but the player stays silent, the `selfDeviceId` mismatch is still present — check that `src/lib/audio.svelte.ts` contains:

```ts
const selfDeviceId = isTauri() ? 'desktop' : deviceId()
```

---

## Troubleshooting

### `PermissionError: [Errno 1] Operation not permitted` when binding a port

You are still inside a sandbox. Run the script directly in the host Terminal app, not through an agent tool.

### `Connection refused` to `127.0.0.1:37711`

The desktop app did not start in time or is bound to a different port. Check both the legacy health route and GAP readiness endpoint:

```bash
curl http://127.0.0.1:37711/api/health
curl http://127.0.0.1:37711/readyz
```

If that fails, launch the app manually and use `SKIP_DESKTOP=1`.

### `tests/e2e/shared_room_invite_autoplay.spec.ts` autoplay test fails when run with `--trace=on`

Never pass `--trace=on` to `npx playwright test tests/e2e/shared_room_invite_autoplay.spec.ts`. Playwright CDP screencast tracing synthetically sets `navigator.userActivation = true` on the page, masking real browser `DOMException('NotAllowedError')` autoplay blocking.

### `npx playwright test` fails with `listen EPERM`

Playwright needs `localhost`. If the sandbox blocks `localhost` resolution, run the script outside the sandbox, or edit `playwright.config.ts` to use `127.0.0.1` explicitly (already done in this repo).

### `cargo test` in Obscura fails on `image_shim`

The `image_shim` tests need to spawn a V8 isolate. They can fail inside restricted environments. On the host machine they should pass. If they still fail, run with `SKIP_OBSCURA=1`.

### `omnimusic` commands fail with `no device token found`

The CLI is not paired. Open the desktop app → Settings → Remote agent pairing → copy the 8-character code, then:

```bash
omnimusic pair --host 127.0.0.1 --code ABCD-1234 --json
```

### AI Chat still says 401 after saving key

Check that `secrets.rs` honors the local `0600` mirror before returning `NotConfigured`:

```rust
if let Some(file_key) = read_secret_file() {
    guard.resolved = Some(Some(file_key.clone()));
    guard.inflight = false;
    return KeyStatus::Found(file_key);
}
if keychain_disabled() {
    return KeyStatus::NotConfigured;
}
```

Also verify the mirror file exists:

```bash
cat ~/Library/Application\ Support/com.omnimusic.desktop/llm_api_key
ls -l ~/Library/Application\ Support/com.omnimusic.desktop/llm_api_key
# should be -rw------- (0600)
```

---

## Full Verification Matrix

```bash
# 1. Static verification
npm run check
npm run build
cargo clippy --manifest-path src-tauri/Cargo.toml --all-targets -- -D warnings
cargo clippy --manifest-path src-tauri/crates/obscura/Cargo.toml --workspace --all-targets -- -D warnings

# 2. Unit / integration tests
npm test
OMNI_DISABLE_KEYCHAIN=1 cargo test --manifest-path src-tauri/Cargo.toml
cargo test --manifest-path src-tauri/crates/obscura/Cargo.toml --workspace

# 3. Start desktop app (if not already running)
npm run tauri dev &

# 4. Wait for health & GAP readiness endpoints
until curl -fsS http://127.0.0.1:37711/api/health && curl -fsS http://127.0.0.1:37711/readyz; do sleep 1; done

# 5. Live adversarial / pairing / CLI suites
python3 tests/e2e_pairing.py --self-test
python3 tests/adversarial_challenge.py
python3 tests/challenger_stress_harness.py
python3 tests/challenger_m2_r2_empirical_test.py
python3 tests/test_omnimusic_cli_adversarial.py

# 6. Browser E2E
npx playwright test
```

---

## Expected Results on a Healthy Host

```text
▶ Svelte + TypeScript type check
   ✅ PASS
▶ Vite production build
   ✅ PASS
▶ Rust backend clippy (zero warnings)
   ✅ PASS
▶ Obscura workspace clippy (zero warnings)
   ✅ PASS
▶ Frontend Vitest (50 files / 693 tests)
   ✅ PASS
▶ Rust backend tests (574 active tests + 1 ignored)
   ✅ PASS
▶ Obscura workspace tests (417 tests)
   ✅ PASS
▶ Offline PAKE v2 cryptographic verification
   ✅ PASS
▶ PAKE e2e self-test
   ✅ PASS
▶ Adversarial challenge live suite
   ✅ PASS
▶ Adversarial stress harness
   ✅ PASS
▶ M2-R2 empirical test
   ✅ PASS
▶ OmniMusicCLI adversarial suite (v0.4.0 GAP-native, 57/57 checks)
   ✅ PASS
▶ Playwright E2E (14 spec files / 96 tests; 11 files / 48 tests with CI filter)
   ✅ PASS

==========================================
🎉 ALL VERIFICATION SUITES PASSED
==========================================
```

---

## Reporting Failures

If a suite fails, please include in your report:

1. The exact command you ran.
2. The `❌ FAIL` section and the last 50 lines of output.
3. Whether the desktop app was already running or started by the script.
4. Output of `curl http://127.0.0.1:37711/api/health`.
