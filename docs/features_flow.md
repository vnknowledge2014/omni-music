# Feature Workflows and Logic

This document details the internal logic and workflows of key features in Omni Spotify.

## 1. AI Agent Workflow

The AI agent serves as an intelligent assistant capable of executing actions within the app.

```mermaid
sequenceDiagram
    participant User
    participant AgentPane as UI (OmniContextPane)
    participant Tauri as agent_chat Command
    participant LLM as External LLM (Ollama/OpenAI)
    participant Tool as Tool Executor
    participant AudioState as audio.svelte.ts
    
    User->>AgentPane: "Play some jazz"
    AgentPane->>Tauri: invoke('agent_chat', { prompt })
    Tauri->>LLM: Send context + tools
    LLM-->>Tauri: Returns tool_call: playback_control(play, query: "jazz")
    Tauri->>Tool: execute_tool("playback_control")
    Tool->>Database: Search "jazz" tracks
    Tool-->>Tauri: emit('agent-playback-control')
    Tauri->>LLM: Return tool output
    LLM-->>Tauri: Final response text
    Tauri-->>AgentPane: Update Chat UI
    Tauri->>AudioState: Event triggers playTrack()
```

### Agent Tooling Capabilities
- **`playback_control`**: Play, pause, next, prev, seek, volume control, and shuffle.
- **`search_youtube` / `library_search`**: Search for tracks online and locally.
- **`audio_eq`**: Modify real-time EQ presets.
- **`get_lyric` / `apply_lyric`**: Fetch lyrics from LRCLIB and sync them to the track.
- **`playlist_manage`**: Create, read, update, delete playlists, and add/remove tracks.
- **`remember_fact`**: Store memory constraints in the SQLite DB for future conversations.

## 2. Downloader & Streamer Workflow

Omni Spotify allows streaming audio instantly from YouTube while downloading the high-quality file in the background.

```mermaid
graph TD
    A[User requests Track/Search] --> B{Is Track in Local DB?}
    B -- Yes --> C[Play Local File]
    B -- No --> D[Search YouTube yt-dlp]
    D --> E[Start Streaming]
    E --> F[Play Stream audio_play URL]
    E --> G[Background: download_youtube]
    G --> H[Extract Metadata / Cover]
    H --> I[Insert to Local DB]
    I --> J[Emit 'stream-upgrade-available']
    J --> K[Seamless Engine switch_source]
```

- When a track is streamed, the frontend plays an intermediate stream file.
- The `downloader.rs` downloads the full track, applies ID3 metadata and cover art.
- Upon completion, it alerts the audio engine to swap the audio source (`switch_source`) without interrupting playback, calculating the offset in seconds.

## 3. Real-Time Audio Engine & EQ

The audio engine (`audio_engine.rs`) bypasses typical web audio APIs and processes sound natively using Rust.

```mermaid
graph LR
    Input[Audio File / Stream] --> Decoder[Symphonia Decoder]
    Decoder --> EQ[Biquad EQ Filter]
    EQ --> Sink[Rodio Sink]
    Sink --> Output[CPAL Audio Output]
    
    UI[Frontend EQ Sliders] -- Tauri Command --> State[SharedAudioState AtomicStore]
    State -. lock-free read .-> EQ
```

- **Lock-free design**: EQ changes in the frontend update an `AtomicU32` array in `SharedAudioState`.
- The audio decoding thread reads these atomics per-sample to avoid locking and audio dropouts.

## 4. Automatic Metadata Fixing

Users can request the agent to fix missing or incorrect metadata for downloaded tracks.

```mermaid
sequenceDiagram
    participant UI
    participant Agent as Downloader / Agent
    participant LLM
    participant DB
    
    UI->>Agent: invoke('fix_metadata')
    Agent->>LLM: Prompt with title & artist, allowing `web_search`
    LLM-->>Agent: JSON {title, artist, album, genre, year, cover_url}
    Agent->>DB: insert_track (UPSERT new metadata)
    Agent->>DB: delete_track_by_path (Remove old path entry)
    Agent-->>UI: emit('metadata_fixed')
    UI->>UI: Reload library
```
