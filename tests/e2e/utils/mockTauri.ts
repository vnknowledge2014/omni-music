export async function setupTauriMock(page) {
  page.on('console', msg => console.log(`[Browser] ${msg.type()}: ${msg.text()}`));
  page.on('pageerror', exception => console.log(`[Browser Exception] ${exception}`));

  await page.addInitScript(() => {
    localStorage.setItem('omni_tour_completed', 'true');
    window.__TAURI_INTERNALS__ = window.__TAURI_INTERNALS__ || {};
    
    // Global state for mocks
    window.__mockState = {
      // Commands the app invoked that this mock does not implement. A test
      // asserts this stays empty, so the mock cannot silently drift away from
      // the real command set again.
      unhandledCommands: [],
      /** Latest cross-device playback snapshot, as the real backend keeps. */
      playbackSnapshot: null,
      agentSettings: { agent_model: 'ollama/llama3', api_base_url: 'http://localhost:11434' },
      queue: [],
      tracks: [
        { id: '1', title: 'Song 1', artist: 'Artist A', file_path: '/path/1.mp3', duration: 120 },
        { id: '2', title: 'Song 2', artist: 'Artist A', file_path: '/path/2.mp3', duration: 180 },
        { id: '3', title: 'Song 3', artist: 'Artist B', file_path: '/path/3.mp3', duration: 200 },
        { id: '4', title: 'Song 4', artist: 'Artist C', file_path: '/path/4.mp3', duration: 150 },
      ],
      artists: [
        { id: 'a1', name: 'Artist A', track_count: 2 },
        { id: 'a2', name: 'Artist B', track_count: 1 },
        { id: 'a3', name: 'Artist C', track_count: 1 },
      ],
      playlists: [
        { id: 'p1', name: 'Chill Playlist', track_count: 2 }
      ],
      playlistTracks: [
        { playlist_id: 'p1', track_id: '1', position: 0 },
        { playlist_id: 'p1', track_id: '3', position: 1 },
      ],
      currentTrack: null,
      isPlaying: false
    };

    window.__TAURI_INTERNALS__.transformCallback = function(callback, once) {
      const id = Math.floor(Math.random() * 1000000000);
      window[`_${id}`] = callback;
      return id;
    };

    window.__TAURI_INTERNALS__.invoke = async function (cmd, args) {
      console.log(`[Tauri Mock] IPC Command: ${cmd}`, args);
      
      switch (cmd) {
        case 'get_tracks':
          return window.__mockState.tracks;
          
        case 'get_artists':
          return window.__mockState.artists;
          
        case 'get_artist_tracks':
          const artist = window.__mockState.artists.find(a => a.id === args.artistId);
          return window.__mockState.tracks.filter(t => t.artist === artist?.name);
          
        case 'get_playlists':
          return window.__mockState.playlists;
          
        case 'get_playlist_tracks':
          const pTracks = window.__mockState.playlistTracks.filter(pt => pt.playlist_id === args.playlistId);
          return pTracks.map(pt => window.__mockState.tracks.find(t => t.id === pt.track_id)).filter(Boolean);
          
        case 'audio_play':
          window.__mockState.isPlaying = true;
          return { success: true };
          
        case 'audio_pause':
        case 'audio_resume':
        case 'audio_set_volume':
        case 'audio_set_eq_band':
        case 'audio_seek':
          return { success: true };
          
        case 'delete_track': {
          // The app invokes this with { filePath }, matching tracks.file_path.
          const pathToRemove = args.filePath;
          window.__mockState.tracks = window.__mockState.tracks.filter(
            t => t.file_path !== pathToRemove
          );
          window.dispatchEvent(new CustomEvent('tauri://event', {
            detail: {
              event: 'metadata_fixed',
              payload: { removed: [pathToRemove] }
            }
          }));
          return true;
        }

        // ── shared agent settings (backend-owned, not per-client) ──
        case 'get_agent_settings':
          return window.__mockState.agentSettings;
        case 'set_agent_settings':
          window.__mockState.agentSettings = {
            agent_model: args.agentModel ?? window.__mockState.agentSettings.agent_model,
            api_base_url: args.apiBaseUrl ?? window.__mockState.agentSettings.api_base_url,
          };
          return window.__mockState.agentSettings;

        // ── cross-device playback (Spotify-Connect style) ──
        case 'get_playback_state':
          return window.__mockState.playbackSnapshot ?? null;
        case 'publish_playback_state':
          window.__mockState.playbackSnapshot = args.snapshot ?? null;
          return null;
        case 'send_remote_command':
          return null;

        // ── OS media controls: fire-and-forget in the real app ──
        case 'update_os_metadata':
        case 'update_os_playback_state':
          return null;

        // ── AI / network commands ──
        case 'analyze_track':
          return {
            suggestion: 'Mock: hợp với playlist tập trung.',
            vibe: '120 BPM • Mock • Chill',
            sentiment: 'Mock: giai điệu tươi sáng.',
          };
        case 'analyze_eq':
          return { bands: [0, 0, 0, 0, 0, 0, 0, 0, 0, 0], reason: 'Mock EQ' };
        case 'download_youtube':
          return 'Mock: đã bắt đầu tải.';
        case 'search_youtube':
        case 'global_search':
          return cmd === 'global_search'
            ? { library_tracks: window.__mockState.tracks, youtube_tracks: [] }
            : [];

        // ── secrets: the key lives in the OS keychain, never the WebView ──
        case 'has_api_key': return false;
        case 'set_api_key':
        case 'clear_api_key': return null;

        // ── library mutations ──
        case 'increment_play_count':
        case 'toggle_favorite':
        case 'save_agent_message':
        case 'fingerprint_stream':
        case 'remove_track_from_playlist':
        case 'add_track_to_playlist':
          return null;

        case 'get_genres': return [];
        case 'get_albums': return [];
        case 'get_favorite_tracks': return [];
        case 'get_workout_space': return [];
        case 'get_relax_space': return [];
        case 'get_similar_track': return null;
        case 'get_eq_presets': return [];
        case 'get_playback_history': return [];
        case 'get_agent_memories': return [];
        case 'get_library_folders': return [];
        case 'get_daily_mix': return [];
        case 'get_focus_space': return [];
        case 'get_chat_session': return [];
        case 'get_pending_deep_link': return null;
        case 'plugin:deep-link|on_open_url': return Math.floor(Math.random() * 1000000000);
        case 'plugin:event|listen': return Math.floor(Math.random() * 1000000000);
        case 'agent_chat': {
          const m = (args.prompt || '') as string;
          if (m.includes('bao nhiêu')) {
            return `Thư viện hiện có ${window.__mockState.tracks.length} bài hát.`;
          }
          if (m.includes('Xoá') || m.includes('xoá')) {
            // Simulate deletion
            window.__mockState.tracks.splice(0, 1); // Delete first track
            return 'Tôi đã xoá bài hát đó khỏi thư viện.';
          }
          if (m.includes('mấy bài')) {
            return `Thư viện hiện có ${window.__mockState.tracks.length} bài hát.`;
          }
          return 'Mock AI response';
        }

        default:
          // Plugin channels are internal Tauri plumbing, not app commands.
          if (!String(cmd).startsWith('plugin:')) {
            window.__mockState.unhandledCommands.push(cmd);
          }
          console.warn(`[Tauri Mock] Unhandled command: ${cmd}`);
          return null;
      }
    };
  });
}
