# Omni Spotify Architecture Overview

This document provides a high-level overview of the Omni Spotify application architecture.

## High-Level Architecture

The application is built using the **Tauri v2** framework, combining a Rust backend for heavy processing (audio, database, system integration) and a Svelte 5 frontend for the user interface.

```mermaid
graph TD
    subgraph Frontend [Svelte 5 UI (Webview)]
        UI[UI Components]
        AudioState[audio.svelte.ts]
        AgentPane[OmniContextPane.svelte]
        
        UI --> AudioState
        UI --> AgentPane
    end

    subgraph Tauri IPC
        Commands[Tauri Commands]
        Events[Tauri Events]
    end

    subgraph Backend [Rust Core]
        AudioEngine[Audio Engine / rodio]
        Database[SQLite DB]
        Agent[Agent / LLM]
        Downloader[Downloader / yt-dlp]
        Scanner[Library Scanner]
    end

    AudioState -- Invoke --> Commands
    Commands -- Call --> AudioEngine
    Commands -- Call --> Database
    Commands -- Call --> Agent
    Commands -- Call --> Downloader
    
    AudioEngine -- Emit --> Events
    Agent -- Emit --> Events
    Scanner -- Emit --> Events
    Events -- Listen --> AudioState
    Events -- Listen --> AgentPane
```

## Core Modules

### 1. Frontend (Svelte 5)
- Uses modern Svelte 5 runes (`$state`, `$derived`, etc.) for reactivity.
- **`audio.svelte.ts`**: The central store managing audio playback state, queue, and syncing with the Rust engine.
- **Components**: Separated into semantic views (`MainView`, `SearchView`, `PlayerBar`, `OmniContextPane`).

### 2. Backend (Rust)
- **`audio_engine.rs`**: A custom audio engine using `rodio` and `cpal`. Runs in a dedicated background thread. Supports real-time 10-band EQ using biquad filters. Communicates with the main thread via `crossbeam_channel`.
- **`db.rs`**: SQLite based database for indexing tracks, albums, artists, playlists, and playback history.
- **`agent.rs`**: The AI assistant logic. It constructs LLM prompts and handles tool calling (e.g., `playback_control`, `search_youtube`, `get_lyric`).
- **`downloader.rs` / `streamer.rs`**: Handles downloading audio from YouTube via `yt-dlp` and extracting metadata. `streamer.rs` supports streaming directly before the download finishes.
- **`lyrics.rs`**: Fetches synced and plain lyrics from LRCLIB.

## Data Flow: Audio Playback

```mermaid
sequenceDiagram
    participant User
    participant App as Svelte UI
    participant AudioState as audio.svelte.ts
    participant Tauri as Tauri IPC
    participant Engine as AudioEngine (Rust)
    
    User->>App: Clicks Play
    App->>AudioState: playTrack(track)
    AudioState->>Tauri: invoke('audio_play', { filePath })
    Tauri->>Engine: crossbeam send(Play(filePath))
    Engine-->>Engine: Decode & Apply EQ
    Engine-->>AudioState: emit('audio-duration')
    loop Every 50ms
        Engine-->>AudioState: emit('audio-position', pos)
    end
    Engine-->>AudioState: emit('audio-ended')
    AudioState->>AudioState: playNext()
```
