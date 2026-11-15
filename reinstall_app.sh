#!/usr/bin/env bash
# reinstall_app.sh — Build and install the fixed Omni Music app on this Mac.
# Run this in the host macOS Terminal, NOT inside a coding-agent sandbox.
#
# Usage:
#   chmod +x reinstall_app.sh
#   ./reinstall_app.sh [--reset-data|--keep-data]
#
# The script will:
#   1. Gracefully quit any running omni_music + laya_daemon.mjs processes
#   2. Optionally reset app data once omni_music has fully exited
#   3. Run npm run tauri build -- --bundles app (beforeBuildCommand runs npm run build)
#   4. Install the new .app into /Applications via ditto + xattr -rc + ad-hoc codesign
#   5. Open the freshly installed app

set -euo pipefail

ROOT="$(cd "$(dirname "$0")" && pwd)"
cd "$ROOT"

APP_NAME="Omni Music"
APP_BUNDLE="$ROOT/src-tauri/target/release/bundle/macos/Omni Music.app"
APP_DEST="/Applications/Omni Music.app"

RESET_DATA=""
for arg in "$@"; do
    case "$arg" in
        --reset-data) RESET_DATA="yes" ;;
        --keep-data) RESET_DATA="no" ;;
    esac
done

echo "========================================"
echo " Omni Music Reinstall Script"
echo "========================================"

# 1. Gracefully quit running app (binary is omni_music, not "Omni Music")
echo ""
echo "▶ Checking if Omni Music (omni_music) is running..."
if pgrep -x omni_music >/dev/null 2>&1; then
    echo "   Omni Music is running. Requesting graceful quit..."
    osascript -e 'quit app "Omni Music"' >/dev/null 2>&1 || true
    for _ in $(seq 1 20); do
        if ! pgrep -x omni_music >/dev/null 2>&1; then
            break
        fi
        sleep 0.1
    done
    if pgrep -x omni_music >/dev/null 2>&1; then
        echo "   Still running after 2s; terminating omni_music..."
        killall omni_music 2>/dev/null || true
        for _ in $(seq 1 20); do
            if ! pgrep -x omni_music >/dev/null 2>&1; then
                break
            fi
            sleep 0.1
        done
    fi
    if pgrep -x omni_music >/dev/null 2>&1; then
        killall -9 omni_music 2>/dev/null || true
        for _ in $(seq 1 20); do
            if ! pgrep -x omni_music >/dev/null 2>&1; then
                break
            fi
            sleep 0.1
        done
    fi
    if pgrep -x omni_music >/dev/null 2>&1; then
        echo "❌ Could not stop omni_music; aborting to protect live SQLite database." >&2
        exit 1
    fi
    echo "   ✅ Stopped omni_music"
else
    echo "   Not running."
fi
pkill -f "laya_daemon.mjs" 2>/dev/null || true

# 2. Ask about app data reset (or use command-line flag) AFTER omni_music has exited
echo ""
echo "▶ App data location: ~/Library/Application Support/com.omnimusic.desktop"
echo "   Contains: library.db, chat sessions, agent memory, server_token, settings.json"
if [[ -z "$RESET_DATA" ]]; then
    read -p "   Do you want to reset all app data? [y/N]: " reset_data
    if [[ "$reset_data" =~ ^[Yy]$ ]]; then
        RESET_DATA="yes"
    else
        RESET_DATA="no"
    fi
fi
if [[ "$RESET_DATA" == "yes" ]]; then
    if pgrep -x omni_music >/dev/null 2>&1; then
        echo "❌ omni_music is still running; refusing to delete live SQLite WAL/SHM files." >&2
        exit 1
    fi
    rm -rf "$HOME/Library/Application Support/com.omnimusic.desktop"
    rm -f "$HOME/Library/Preferences/com.omnimusic.desktop.plist"
    rm -rf "$HOME/Library/Logs/com.omnimusic.desktop"
    echo "   ✅ App data reset"
else
    echo "   ℹ️  Keeping existing app data"
fi

# 3. Build Tauri release .app bundle (beforeBuildCommand in tauri.conf.json already runs npm run build)
echo ""
echo "▶ Building Tauri release app bundle (this may take a few minutes)..."
RUSTC_WRAPPER="" npm run tauri build -- --bundles app

# 4. Verify bundle exists
if [[ ! -d "$APP_BUNDLE" ]]; then
    echo ""
    echo "❌ Build failed: $APP_BUNDLE not found"
    exit 1
fi

# 5. Remove old app and install to /Applications via ditto + xattr + ad-hoc codesign
echo ""
echo "▶ Installing to /Applications..."
if [[ -e "$HOME/Applications/Omni Music.app" ]]; then
    rm -rf "$HOME/Applications/Omni Music.app"
    echo "   ✅ Removed stale $HOME/Applications/Omni Music.app"
fi
if [[ -e "$APP_DEST" ]]; then
    if [[ -O "$APP_DEST" && -w "$APP_DEST" && -w "/Applications" ]]; then
        rm -rf "$APP_DEST"
    else
        echo "   ℹ️  Existing $APP_DEST is owned by root / not user-writable; removing with sudo..."
        sudo rm -rf "$APP_DEST"
    fi
    echo "   ✅ Removed previous $APP_DEST"
fi

if [[ -w "/Applications" ]]; then
    ditto "$APP_BUNDLE" "$APP_DEST"
else
    sudo ditto "$APP_BUNDLE" "$APP_DEST"
fi

xattr -rc "$APP_DEST" 2>/dev/null || true
codesign --force --deep --sign - "$APP_DEST"
echo "   ✅ Installed and ad-hoc signed $APP_DEST"

# 6. Open app
echo ""
echo "▶ Opening Omni Music..."
open "$APP_DEST"

echo ""
echo "========================================"
echo "🎉 Installation complete"
echo "========================================"
echo ""
echo "Next steps:"
echo "  1. If macOS blocks the app, go to:"
echo "     System Settings → Privacy & Security → Open Anyway"
echo "  2. To verify the bug fixes, run:"
echo "     SKIP_DESKTOP=1 ./run_live_only.sh"
echo "  3. Or run the full matrix with:"
echo "     ./run_e2e_tests.sh"
