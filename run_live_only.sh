#!/usr/bin/env bash
# run_live_only.sh — Run only the live-server E2E suites.
# Use this after you have already started the Omni Music desktop app manually.
#
# Usage:
#   open "/Applications/Omni Music.app"
#   ./run_live_only.sh
#
# Or with a dev server already running:
#   SKIP_DESKTOP=1 ./run_live_only.sh
#
# Optional env overrides:
#   OMNI_HOST=127.0.0.1   # host where the desktop app is listening
#   OMNI_PORT=37711       # Omni Music HTTP/SSE/WebSocket control plane port

set -euo pipefail

OMNI_HOST="${OMNI_HOST:-127.0.0.1}"
OMNI_PORT="${OMNI_PORT:-37711}"
OMNI_SELF_TEST_PORT="${OMNI_SELF_TEST_PORT:-38712}"
export OMNI_HOST OMNI_PORT

ROOT="$(cd "$(dirname "$0")" && pwd)"
cd "$ROOT"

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

# Wait for the desktop server if we did not skip it
if [[ -z "${SKIP_DESKTOP:-}" ]]; then
    echo ""
    echo "▶ Waiting for Omni Music at http://$OMNI_HOST:$OMNI_PORT/api/health ..."
    for _ in $(seq 1 60); do
        if curl -fsS "http://$OMNI_HOST:$OMNI_PORT/api/health" >/dev/null 2>&1; then
            echo "   ✅ server is up"
            break
        fi
        sleep 1
    done
    if ! curl -fsS "http://$OMNI_HOST:$OMNI_PORT/api/health" >/dev/null 2>&1; then
        echo "   ❌ server not reachable at http://$OMNI_HOST:$OMNI_PORT/api/health"
        echo "   Start the desktop app first, or set SKIP_DESKTOP=1 if it is already running."
        exit 1
    fi
fi

# Offline PAKE verification + isolated self-test
run "Offline PAKE v2 cryptographic verification" "python3 tests/adversarial_pake_verification.py"
run "PAKE e2e self-test (mock server on :$OMNI_SELF_TEST_PORT)" "OMNI_DISABLE_KEYCHAIN=1 OMNI_PORT=$OMNI_SELF_TEST_PORT python3 tests/e2e_pairing.py --self-test"

# Live-server tests (respect OMNI_HOST and OMNI_PORT)
run "Adversarial challenge live suite" "OMNI_HOST=$OMNI_HOST OMNI_PORT=$OMNI_PORT python3 tests/adversarial_challenge.py"
run "Adversarial stress harness" "OMNI_HOST=$OMNI_HOST OMNI_PORT=$OMNI_PORT python3 tests/challenger_stress_harness.py"
run "M2-R2 empirical test" "OMNI_HOST=$OMNI_HOST OMNI_PORT=$OMNI_PORT python3 tests/challenger_m2_r2_empirical_test.py"
run "OmniMusicCLI adversarial suite" "OMNI_HOST=$OMNI_HOST OMNI_PORT=$OMNI_PORT python3 tests/test_omnimusic_cli_adversarial.py"

# Browser E2E
run "Playwright E2E" "OMNI_HOST=$OMNI_HOST OMNI_PORT=$OMNI_PORT npx playwright test"

echo ""
if [[ "$FAILED" -eq 0 ]]; then
    echo "=========================================="
    echo "🎉 ALL LIVE SUITES PASSED"
    echo "=========================================="
else
    echo "=========================================="
    echo "⚠️  SOME LIVE SUITE(S) FAILED"
    echo "=========================================="
fi
exit "$FAILED"
