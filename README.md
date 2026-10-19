# Omni Music

**Omni Music** is a modern, high-performance local desktop music player powered by AI. Built with **Tauri 2**, **Svelte 5**, and **Rust**, it offers a premium glassmorphism interface and seamless integration with AI models for organizing, analyzing, and syncing your local music library.

## ✨ Key Features

- **AI Music Librarian**: Automatically analyzes and categorizes downloaded tracks, fetching official metadata (title, artist, album, genre, release year) and cover art using AI (via the `omni` CLI).
- **YouTube Downloader**: Paste a YouTube URL to download audio directly into your library using `yt-dlp`.
- **AI Synced Lyrics**: Uses OpenAI Whisper (`stable-ts` via Python) for forced alignment, automatically syncing plain text lyrics to the audio track down to the millisecond.
- **Siri Voice Control**: Control Omni Music hands-free using Siri on macOS. Say *"Hey Siri, Omni Music"* to send voice commands directly to the AI assistant — search your library, play songs, create playlists, and more.
- **Shazam-like Recognition**: Identify any song playing around you using your Mac's microphone, powered by the native Rust audio engine.
- **Lightning Fast Search**: Full-text search (FTS5 with Porter Stemmer) powered by SQLite, enabling instant searches across tens of thousands of tracks.
- **Native Audio Engine**: High-performance Rust-based audio playback with a 10-band parametric EQ, crossfade support, and OS media controls integration (Now Playing, media keys).
- **High-Performance UI**: Custom Virtualized List implementation in Svelte 5 ensures 60FPS scrolling even with massive music libraries.
- **Premium Design**: Dark mode, glassmorphism aesthetics, dynamic hover micro-animations, and a fully responsive layout.
- **AI Chat Assistant**: Built-in conversational AI (Omni AI Context Pane) that can analyze tracks, manage playlists, search your library, and download music — all via natural language.
- **Multi-language Support**: Full i18n support for English, Vietnamese (Tiếng Việt), and Chinese (中文).

## 🛠 Tech Stack

- **Frontend**: Svelte 5 (Runes mode), TypeScript, Vanilla CSS (Design Tokens).
- **Backend**: Rust, Tauri 2.
- **Database**: SQLite (`rusqlite`) with FTS5 indexing and normalized schema.
- **Audio Playback**: Native Rust audio engine (`rodio` / `cpal`) with 10-band EQ.
- **AI Integration**: Ollama / OpenAI / Anthropic / Google Gemini APIs, `omni` CLI agents, `stable-ts` (Python).
- **Deep Linking**: `tauri-plugin-deep-link` for `omnimusic://` URL scheme, enabling Siri and Apple Shortcuts integration.
- **OS Integration**: macOS media controls, Shazam recognition, Apple Shortcuts.

## 🚀 Prerequisites

To fully utilize all features, ensure you have the following installed on your system:

1. **Node.js** (v18+) & **npm**
2. **Rust** & **Cargo** (latest stable)
3. **yt-dlp** (Required for YouTube downloads):
   - Preferred: `uv tool install yt-dlp`
   - Alternative: `pipx install yt-dlp`
   - Legacy: `brew install yt-dlp`
4. **Omni CLI** (Required for AI Metadata parsing)
5. **Python 3** (Required for AI Synced Lyrics): `python3` or `python3.11` must be in PATH.
6. **stable-ts & torch** (Required for AI Synced Lyrics): `pip install stable-ts torch`

## 📦 Setup & Development

1. **Install dependencies**:
   ```bash
   npm install
   ```

2. **Run Type-check**:
   ```bash
   npm run check
   ```

3. **Run Rust Linter**:
   ```bash
   cargo clippy --manifest-path src-tauri/Cargo.toml -- -D warnings
   ```

4. **Start Development Server**:
   ```bash
   npm run tauri dev
   ```

5. **Build for Production**:
   ```bash
   npm run build && npx tauri build
   ```
   Output: `src-tauri/target/release/bundle/dmg/Omni Music_0.1.0_x64.dmg`

## 🎙 Siri Voice Control

Omni Music supports hands-free voice control via Apple Siri on macOS.

### Quick Setup
1. Open Omni Music → **Settings** → **AI Librarian** section.
2. Click **"Install Siri Shortcut"** — macOS will prompt you to confirm.
3. Done! You can now use Siri.

### Usage
> **You:** *"Hey Siri, Omni Music"*
> **Siri:** *(Opens microphone to listen)*
> **You:** *"Play Love Me Like You Do"*
> **Omni Music:** *(AI processes your request automatically)*

### Example Commands
| Voice Command | What Happens |
|---|---|
| *"Play [song name]"* | Searches library and plays the song |
| *"Download [YouTube URL]"* | Downloads audio from YouTube |
| *"Create a chill playlist"* | Creates a new playlist via AI |
| *"What song is this?"* | Shows current track info |
| *"Find new songs"* | Searches your library |

## 🏗 Architecture

- **Frontend State**: The audio player state is globally managed via Svelte 5 runes in `src/lib/audio.svelte.ts`. This acts as the single source of truth for playback, volume, queue, and EQ settings.
- **Database**: The SQLite database uses a normalized schema (`artists` → `albums` → `tracks`) and relies on `WAL` mode for high-concurrency reads during background library scans. Cover art is stored as physical files in the `.covers` directory to keep the DB footprint small.
- **Native Audio Engine**: All audio playback and real-time EQ processing are handled by the Rust-based audio engine (`audio_engine.rs` + `eq.rs`). The frontend communicates via Tauri commands (`audio_play`, `audio_pause`, `audio_seek`, etc.) and events (`audio-position`, `audio-ended`).
- **Deep Linking**: The app registers the `omnimusic://` URL scheme via `tauri-plugin-deep-link` and `CFBundleURLTypes` in `Info.plist`. On cold start, URLs are captured at the Rust level (`PendingDeepLink` state) to avoid race conditions with the JS frontend.
- **Background Tasks**: Long-running operations like downloading tracks, analyzing metadata with AI, and library scanning are pushed to background threads (`std::thread::spawn` or `tauri::async_runtime`) to avoid blocking the Tauri event loop.
- **Agentic Skills**: Includes `.agents/` and `SKILL.md` configurations allowing AI coding assistants to automatically understand the project's conventions and workflows.
