#!/bin/bash
set -e

# Kill if running (binary name is omni_music, not the product name)
killall omni_music 2>/dev/null || true
killall "Omni Music" 2>/dev/null || true
sleep 1

# Copy to Applications
echo "Installing to Applications..."
rm -rf "/Applications/Omni Music.app"
cp -R "src-tauri/target/release/bundle/macos/Omni Music.app" /Applications/

# Remove quarantine attribute and apply ad-hoc signature so macOS Keychain/Gatekeeper recognize the bundle
xattr -rc "/Applications/Omni Music.app" || true
codesign --force --deep --sign - "/Applications/Omni Music.app" 2>/dev/null || true

# Open it
echo "Opening app..."
open "/Applications/Omni Music.app"
echo "Done!"
