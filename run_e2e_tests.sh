#!/usr/bin/env bash
# run_e2e_tests.sh — Run the full Omni Music verification matrix outside the sandbox.
#
# This script must be executed on the host machine (not inside a restricted
# coding-agent sandbox) because it needs to bind localhost ports and spawn the
# Omni Music desktop server.
#
# Usage:
#   chmod +x run_e2e_tests.sh
#   ./run_e2e_tests.sh
#
# If you already have the release app, start it first and run:
#   SKIP_DESKTOP=1 ./run_e2e_tests.sh
#
# Optional env overrides:
#   OMNI_HOST=127.0.0.1   # host where the desktop app / mock server is listening
#   OMNI_PORT=37711       # Omni Music HTTP/SSE/WebSocket control plane port
#   SKIP_BUILD=1          # skip npm run build and cargo check
#   SKIP_DESKTOP=1        # skip starting the desktop app (assume it is already running)
#   SKIP_OBSCURA=1        # skip the obscura workspace tests

set -euo pipefail

OMNI_HOST="${OMNI_HOST:-127.0.0.1}"
OMNI_SELF_TEST_PORT="${OMNI_SELF_TEST_PORT:-38712}"
TEMP_OMNI_DATA_DIR=""
if [[ -z "${SKIP_DESKTOP:-}" ]]; then
    OMNI_PORT="${OMNI_PORT:-38711}"
    if [[ -z "${OMNI_DATA_DIR:-}" ]]; then
        TEMP_OMNI_DATA_DIR="$(mktemp -d "${TMPDIR:-/tmp}/omni_music_e2e_XXXXXX")"
        OMNI_DATA_DIR="$TEMP_OMNI_DATA_DIR"
    fi
    export OMNI_DISABLE_KEYCHAIN=1
else
    OMNI_PORT="${OMNI_PORT:-37711}"
fi
export OMNI_HOST OMNI_PORT
if [[ -n "${OMNI_DATA_DIR:-}" ]]; then
    export OMNI_DATA_DIR
fi

ROOT="$(cd "$(dirname "$0")" && pwd)"
cd "$ROOT"

TAURI_PID=""
CLEANED_UP=0
cleanup() {
    if [[ "$CLEANED_UP" -eq 1 ]]; then
        return
    fi
    CLEANED_UP=1
    if [[ -z "${SKIP_DESKTOP:-}" && -n "${TAURI_PID:-}" ]]; then
        echo ""
        echo "▶ Stopping desktop app process group (PGID $TAURI_PID)..."
        kill -TERM -- "-$TAURI_PID" 2>/dev/null || kill -TERM "$TAURI_PID" 2>/dev/null || true
        for _ in $(seq 1 30); do
            if ! kill -0 -- "-$TAURI_PID" 2>/dev/null && ! kill -0 "$TAURI_PID" 2>/dev/null; then
                break
            fi
            sleep 0.1
        done
        kill -KILL -- "-$TAURI_PID" 2>/dev/null || kill -KILL "$TAURI_PID" 2>/dev/null || true
        wait "$TAURI_PID" 2>/dev/null || true
        pkill -f "laya_daemon.mjs" 2>/dev/null || true
    fi
    if [[ -n "${TEMP_OMNI_DATA_DIR:-}" && -d "${TEMP_OMNI_DATA_DIR:-}" ]]; then
        rm -rf "$TEMP_OMNI_DATA_DIR"
    fi
}
trap cleanup EXIT
trap 'cleanup; exit 130' INT
trap 'cleanup; exit 143' TERM

FAILED=0
run() {
    echo ""
    echo "▶ $1"
    echo "   command: $2"
    if eval "$2"; then
        echo "   ✅ PASS"
    else
        echo "   ❌ FAIL"
        FAILED=1
    fi
}

# 1. Static / build verification
if [[ -z "${SKIP_BUILD:-}" ]]; then
    run "Svelte + TypeScript type check" "npm run check"
    run "Vite production build" "npm run build"
    run "Rust backend clippy (zero warnings)" "cargo clippy --manifest-path src-tauri/Cargo.toml --all-targets -- -D warnings"
    run "Obscura workspace clippy (zero warnings)" "cargo clippy --manifest-path src-tauri/crates/obscura/Cargo.toml --workspace --all-targets -- -D warnings"
fi

# 2. Unit / integration tests
run "Frontend Vitest unit suites" "npm test"
run "Rust backend tests (src-tauri unit + integration suites)" "OMNI_DISABLE_KEYCHAIN=1 cargo test --manifest-path src-tauri/Cargo.toml"
if [[ -z "${SKIP_OBSCURA:-}" ]]; then
    run "Obscura workspace tests" "cargo test --manifest-path src-tauri/crates/obscura/Cargo.toml --workspace"
fi

# 3. Offline PAKE verification + isolated mock self-test
run "Offline PAKE v2 cryptographic verification" "python3 tests/adversarial_pake_verification.py"
run "PAKE e2e self-test (mock server on :$OMNI_SELF_TEST_PORT)" "OMNI_DISABLE_KEYCHAIN=1 OMNI_PORT=$OMNI_SELF_TEST_PORT python3 tests/e2e_pairing.py --self-test"

# 4. Start the desktop app if requested
if [[ -z "${SKIP_DESKTOP:-}" ]]; then
    echo ""
    echo "▶ Starting Omni Music desktop app (isolated OMNI_DATA_DIR=$OMNI_DATA_DIR on :$OMNI_PORT)..."
    echo "   (this uses 'npm run tauri dev'; to use a release build, start it yourself and set SKIP_DESKTOP=1)"
    OMNI_DATA_DIR="$OMNI_DATA_DIR" OMNI_PORT="$OMNI_PORT" OMNI_DISABLE_KEYCHAIN=1 \
        python3 -c 'import os, sys; os.setsid(); os.execvp(sys.argv[1], sys.argv[1:])' npm run tauri dev &
    TAURI_PID=$!
    echo "   tauri dev PGID/PID: $TAURI_PID"

    echo "   waiting for http://$OMNI_HOST:$OMNI_PORT/api/health ..."
    for _ in $(seq 1 90); do
        if curl -fsS "http://$OMNI_HOST:$OMNI_PORT/api/health" >/dev/null 2>&1; then
            echo "   ✅ desktop server is up"
            break
        fi
        sleep 1
    done

    if ! curl -fsS "http://$OMNI_HOST:$OMNI_PORT/api/health" >/dev/null 2>&1; then
        echo "   ❌ desktop server did not start in time"
        exit 1
    fi
fi

# 5. Live-server tests (require the app to be running on $OMNI_HOST:$OMNI_PORT)
LIVE_TEST_ENV="OMNI_HOST=$OMNI_HOST OMNI_PORT=$OMNI_PORT"
if [[ -n "${OMNI_DATA_DIR:-}" ]]; then
    LIVE_TEST_ENV="$LIVE_TEST_ENV OMNI_DATA_DIR=\"$OMNI_DATA_DIR\""
fi
if [[ -n "${OMNI_ALLOW_PROD_LIVE_TESTS:-}" ]]; then
    LIVE_TEST_ENV="$LIVE_TEST_ENV OMNI_ALLOW_PROD_LIVE_TESTS=\"$OMNI_ALLOW_PROD_LIVE_TESTS\""
fi

run "Adversarial challenge live suite" "$LIVE_TEST_ENV python3 tests/adversarial_challenge.py"
run "Adversarial stress harness" "$LIVE_TEST_ENV python3 tests/challenger_stress_harness.py"
run "M2-R2 empirical test" "$LIVE_TEST_ENV python3 tests/challenger_m2_r2_empirical_test.py"
run "OmniMusicCLI adversarial suite" "$LIVE_TEST_ENV python3 tests/test_omnimusic_cli_adversarial.py"

# 6. Browser E2E (uses the Vite dev server on 127.0.0.1:5180 + live web_host on $OMNI_HOST:$OMNI_PORT)
run "Playwright E2E" "$LIVE_TEST_ENV npx playwright test"

# 7. Cleanup runs automatically via EXIT trap
cleanup

echo ""
if [[ "$FAILED" -eq 0 ]]; then
    echo "=========================================="
    echo "🎉 ALL VERIFICATION SUITES PASSED"
    echo "=========================================="
else
    echo "=========================================="
    echo "⚠️  SOME SUITE(S) FAILED — see output above"
    echo "=========================================="
fi
exit "$FAILED"
