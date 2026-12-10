#!/bin/bash
set -e

BUNDLE_PATH="src-tauri/target/release/bundle/macos/Omni Music.app"
DEST_PATH="/Applications/Omni Music.app"

# Handle optional --build and --no-open flags
BUILD=0
NO_OPEN="${OMNI_NO_OPEN:-0}"
for arg in "$@"; do
  if [ "$arg" = "--build" ] || [ "$arg" = "-b" ]; then
    BUILD=1
  elif [ "$arg" = "--no-open" ]; then
    NO_OPEN=1
  fi
done

if [ "$BUILD" -eq 1 ]; then
  echo "Building release bundle with Tauri..."
  RUSTC_WRAPPER="" npm run tauri build -- --bundles app
fi

# Pre-check bundle existence BEFORE destructive operations
if [ ! -d "$BUNDLE_PATH" ]; then
  echo "Error: Release bundle not found at '$BUNDLE_PATH'." >&2
  echo "Run with './install.sh --build' or run 'npm run tauri build -- --bundles app' first." >&2
  exit 1
fi

# Gracefully quit if running (macOS binary name is omni_music, not "Omni Music")
if pgrep -x omni_music >/dev/null 2>&1; then
  echo "Stopping running Omni Music (omni_music)..."
  osascript -e 'quit app "Omni Music"' >/dev/null 2>&1 || true
  for _ in $(seq 1 20); do
    if ! pgrep -x omni_music >/dev/null 2>&1; then
      break
    fi
    sleep 0.1
  done
  if pgrep -x omni_music >/dev/null 2>&1; then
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
    for _ in $(seq 1 10); do
      if ! pgrep -x omni_music >/dev/null 2>&1; then
        break
      fi
      sleep 0.1
    done
  fi
fi
pkill -f "laya_daemon.mjs" 2>/dev/null || true

# Install using ditto for full macOS bundle fidelity (avoid root ownership when /Applications is writable)
echo "Installing to Applications via ditto..."
if [ -e "$HOME/Applications/Omni Music.app" ]; then
  echo "Removing stale '$HOME/Applications/Omni Music.app'..."
  rm -rf "$HOME/Applications/Omni Music.app"
fi
if [ -e "$DEST_PATH" ]; then
  if [ -O "$DEST_PATH" ] && [ -w "$DEST_PATH" ] && [ -w "/Applications" ]; then
    rm -rf "$DEST_PATH"
  else
    echo "Existing '$DEST_PATH' is not user-writable (e.g. owned by root from an older install); removing with sudo..."
    sudo rm -rf "$DEST_PATH"
  fi
fi

if [ -w "/Applications" ]; then
  ditto "$BUNDLE_PATH" "$DEST_PATH"
else
  echo "/Applications is not user-writable; copying bundle with sudo..."
  sudo ditto "$BUNDLE_PATH" "$DEST_PATH"
fi

# Remove quarantine attribute and apply ad-hoc signature so macOS Keychain/Gatekeeper recognize the bundle
xattr -rc "$DEST_PATH" 2>/dev/null || true
codesign --force --deep --sign - "$DEST_PATH"

# Avoid launching the GUI app with ephemeral agent-sandbox proxy env vars that die on shell exit.
EPHEMERAL_PROXY_CA="${SSL_CERT_FILE:-}${CURL_CA_BUNDLE:-}${REQUESTS_CA_BUNDLE:-}"
if [ "$NO_OPEN" = "1" ]; then
  echo "Installed at '$DEST_PATH' (skipped auto-open due to --no-open / OMNI_NO_OPEN=1)."
elif [[ "$EPHEMERAL_PROXY_CA" == *"proxy_cert_"* ]]; then
  echo "Installed at '$DEST_PATH' (skipped auto-open because an ephemeral proxy_cert_* shell proxy is active)."
  echo "Launch '$DEST_PATH' from Finder, Spotlight, or Dock so it does not inherit dead proxy env vars."
else
  echo "Opening app..."
  open "$DEST_PATH"
fi
echo "Done!"
