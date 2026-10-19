# Database Schema Overview

Omni Spotify uses a normalized SQLite database to manage its library, metadata, user preferences, and AI features. The database utilizes the **Write-Ahead Logging (WAL)** journaling mode for concurrent read-heavy operations with background inserts.

## Core Schema Structure

```mermaid
erDiagram
    ARTISTS {
        string id PK
        string name
        string cover_url
    }
    
    ALBUMS {
        string id PK
        string title
        string artist_id FK
        int year
        string cover_url
    }
    
    TRACKS {
        string id PK
        string title
        string album_id FK
        int duration
        string file_path
        string cover_url
        string genre
        string source_type "file | stream"
        string video_id
        bool is_favorite
        int play_count
    }
    
    TRACK_ARTISTS {
        string track_id FK
        string artist_id FK
    }

    TRACK_SOURCES {
        string track_id FK
        string file_path
    }

    PLAYLISTS {
        string id PK
        string name
        string description
        string cover_url
        int created_at
    }
    
    PLAYLIST_TRACKS {
        string playlist_id FK
        string track_id FK
        int position
    }

    ARTISTS ||--o{ ALBUMS : "creates"
    ALBUMS ||--o{ TRACKS : "contains"
    TRACKS ||--o{ TRACK_ARTISTS : "belongs to"
    TRACKS ||--o{ TRACK_SOURCES : "has multiple sources"
    PLAYLISTS ||--o{ PLAYLIST_TRACKS : "contains"
    TRACKS ||--o{ PLAYLIST_TRACKS : "included in"
```

### Full-Text Search (FTS5)

To ensure instant search performance, an SQLite `FTS5` virtual table (`tracks_fts`) indexes tracks.

- **Indexed fields**: `title`, `artist`, `album`, `genre`.
- **Triggers**: Database triggers (`tracks_ai_fts`, `tracks_ad_fts`, `tracks_au_fts`) automatically sync `tracks_fts` when rows are inserted, deleted, or updated in the `tracks` table.

## AI & RAG Memory Schema

The database also stores chat history and AI semantic memory for the built-in LLM agent.

```mermaid
erDiagram
    CHAT_SESSIONS {
        string id PK
        string title
        int updated_at
    }

    CHAT_MESSAGES {
        string id PK
        string session_id FK
        string role
        string content
        int created_at
    }

    AGENT_MEMORY {
        string id PK
        string type "fact | reasoning"
        string content
        int created_at
    }

    AGENT_MEMORY_FTS {
        string content
    }

    CHAT_SESSIONS ||--o{ CHAT_MESSAGES : "has"
    AGENT_MEMORY ||--o| AGENT_MEMORY_FTS : "indexed by"
```

- **Chat memory**: `chat_sessions` and `chat_messages` persist conversation history across restarts.
- **Agent memory**: `agent_memory` allows the AI agent to remember user preferences, previous debugging steps, and learned reasoning.
- `agent_memory_fts` ensures the agent can perform rapid similarity search on its long-term memory.
