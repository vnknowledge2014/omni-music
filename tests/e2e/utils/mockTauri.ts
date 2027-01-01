export async function setupTauriMock(page) {
  page.on('console', msg => console.log(`[Browser] ${msg.type()}: ${msg.text()}`));
  page.on('pageerror', exception => console.log(`[Browser Exception] ${exception}`));

  await page.addInitScript(() => {
    localStorage.setItem('omni_tour_completed', 'true');
    window.__TAURI_INTERNALS__ = window.__TAURI_INTERNALS__ || {};
    (window as any).__TAURI_EVENT_PLUGIN_INTERNALS__ = (window as any).__TAURI_EVENT_PLUGIN_INTERNALS__ || {
      unregisterListener: () => {},
    };

    // Global state for mocks
    window.__mockState = {
      // Commands the app invoked that this mock does not implement. A test
      // asserts this stays empty, so the mock cannot silently drift away from
      // the real command set again.
      unhandledCommands: [],
      // Full log of invoked IPC commands + arguments for spec assertions.
      invokedCommands: [],
      /** Latest cross-device playback snapshot, as the real backend keeps. */
      playbackSnapshot: null,
      agentSettings: { agent_model: 'ollama/llama3', api_base_url: 'http://localhost:11434' },
      systemOneStatus: {
        enabled: false,
        installed: true,
        reachable: false,
        url: 'http://127.0.0.1:11434',
        provider: 'auto',
        effective_provider: 'ollama',
        model: '',
        effective_model: 'laya:322m-multilingual-bf16',
        has_api_key: false,
        ollama_reachable: false,
        ollama_decision_models: [],
        laya_daemon_installed: true,
        latency_ms: null,
        error_detail: null,
      },
      serverInfo: {
        port: 37711,
        token: 'mock-server-token',
        url: 'http://127.0.0.1:37711',
        lan: false,
        lanEnabled: false,
        lanPending: false,
        lanIp: null,
        guestEnabled: false,
        guestToken: 'mock-guest-token',
        guestLanUrl: null,
        lanUrl: null,
      },
      hasApiKey: false,
      federationStatus: {
        inbound_enabled: false,
        node_id: 'omni-music',
        max_hops: 4,
        http_path: '/gap/ngc/v1',
        grpc_path: '/gap.ngc.v1.Connector',
        peer_token_configured: false,
        peer_token: null,
      },
      pairedDevices: [],
      eqPresets: [],
      cachedTrackEq: {},
      lyricsByTrack: {},
      roomRequests: {},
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

    const emitMockEvent = (event, payload) => {
      const handlers = window.__mockListeners?.[event] || [];
      for (const h of handlers) {
        if (typeof window['_' + h] === 'function') {
          window['_' + h]({
            event,
            id: Math.floor(Math.random() * 10000000),
            payload,
          });
        }
      }
    };
    window.__emitMockEvent = emitMockEvent;

    async function dispatchMockCommand(cmd, args) {
      switch (cmd) {
        case 'get_tracks':
        case 'search_tracks':
        case 'get_tracks_by_genre':
          return window.__mockState.tracks;

        case 'get_artists':
          return window.__mockState.artists;

        case 'get_artist_tracks': {
          const artist = window.__mockState.artists.find(a => a.id === args?.artistId);
          return window.__mockState.tracks.filter(t => t.artist === artist?.name);
        }

        case 'get_albums':
        case 'get_album_tracks':
          return [];

        case 'get_playlists':
          return window.__mockState.playlists;

        case 'get_playlist_tracks': {
          const pTracks = window.__mockState.playlistTracks.filter(pt => pt.playlist_id === args?.playlistId);
          return pTracks.map(pt => window.__mockState.tracks.find(t => t.id === pt.track_id)).filter(Boolean);
        }

        case 'create_playlist': {
          const newPlaylist = {
            id: 'p-' + Math.floor(Math.random() * 100000),
            name: args?.name ?? 'New Playlist',
            track_count: 0,
          };
          window.__mockState.playlists.push(newPlaylist);
          return newPlaylist;
        }
        case 'update_playlist':
        case 'delete_playlist':
          return null;

        case 'audio_play':
          window.__mockState.isPlaying = true;
          return { success: true };

        case 'audio_pause':
        case 'audio_stop':
        case 'audio_resume':
        case 'audio_set_volume':
        case 'audio_set_eq_band':
        case 'audio_seek':
        case 'audio_switch_source':
        case 'prefetch_stream':
          if (cmd === 'audio_stop' || cmd === 'audio_pause') {
            window.__mockState.isPlaying = false;
          }
          return { success: true };

        case 'get_eq_presets':
          return window.__mockState.eqPresets;

        case 'save_eq_preset': {
          const presetName = args?.name ?? 'Custom';
          const bands = args?.gains ?? args?.bands ?? [0, 0, 0, 0, 0, 0, 0, 0, 0, 0];
          const existingIdx = window.__mockState.eqPresets.findIndex(p => p.name === presetName);
          const entry = { id: args?.id ?? `eq-${Date.now()}`, name: presetName, bands };
          if (existingIdx >= 0) {
            window.__mockState.eqPresets[existingIdx] = entry;
          } else {
            window.__mockState.eqPresets.push(entry);
          }
          return entry;
        }

        case 'delete_eq_preset':
          window.__mockState.eqPresets = window.__mockState.eqPresets.filter(
            p => p.id !== args?.id && p.name !== args?.name
          );
          return null;

        case 'get_cached_track_eq': {
          const tid = args?.trackId ?? args?.track_id;
          const entry = tid ? (window.__mockState.cachedTrackEq[tid] ?? null) : null;
          if (!entry) return null;
          return Array.isArray(entry) ? { track_id: tid, bands: entry } : { track_id: tid, ...entry };
        }

        case 'cache_track_eq': {
          const tid = args?.trackId ?? args?.track_id;
          if (tid) {
            window.__mockState.cachedTrackEq[tid] = {
              bands: args?.bands ?? [0, 0, 0, 0, 0, 0, 0, 0, 0, 0],
              reason: args?.reason ?? 'Cached Mock EQ',
            };
          }
          return null;
        }

        case 'delete_track': {
          // The app invokes this with { filePath }, matching tracks.file_path.
          const pathToRemove = args?.filePath;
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

        // ── shared agent & System-1 settings ──
        case 'get_agent_settings':
          return window.__mockState.agentSettings;
        case 'set_agent_settings':
          window.__mockState.agentSettings = {
            agent_model: args?.agentModel ?? window.__mockState.agentSettings.agent_model,
            api_base_url: args?.apiBaseUrl ?? window.__mockState.agentSettings.api_base_url,
          };
          return window.__mockState.agentSettings;

        case 'get_system_one_status':
          return window.__mockState.systemOneStatus;
        case 'set_system_one_enabled':
          window.__mockState.systemOneStatus = {
            ...window.__mockState.systemOneStatus,
            enabled: Boolean(args?.enabled),
            ...(args?.provider ? { provider: String(args.provider), effective_provider: String(args.provider) } : {}),
            ...(typeof args?.model === 'string' ? { model: args.model, effective_model: args.model || window.__mockState.systemOneStatus.effective_model } : {}),
            ...(typeof args?.systemOneUrl === 'string' && args.systemOneUrl ? { url: args.systemOneUrl } : {}),
          };
          return window.__mockState.systemOneStatus;

        // ── HTTP server, LAN, Guest mode & PAKE pairing settings ──
        case 'get_server_info':
          return window.__mockState.serverInfo;
        case 'get_federation_status':
          return window.__mockState.federationStatus;
        case 'set_federation_inbound_enabled': {
          const enabled = Boolean(args?.enabled ?? args?.allow);
          if (enabled && !window.__mockState.federationStatus.peer_token) {
            window.__mockState.federationStatus.peer_token =
              'mock-peer-token-' + Math.floor(Math.random() * 100000);
            window.__mockState.federationStatus.peer_token_configured = true;
          }
          window.__mockState.federationStatus.inbound_enabled = enabled;
          return { ...window.__mockState.federationStatus };
        }
        case 'rotate_federation_peer_token': {
          window.__mockState.federationStatus.peer_token =
            'mock-peer-token-' + Math.floor(Math.random() * 100000);
          window.__mockState.federationStatus.peer_token_configured = true;
          return { ...window.__mockState.federationStatus };
        }
        case 'get_room_share_info':
          return {
            baseUrl: window.__mockState.serverInfo.url,
            port: window.__mockState.serverInfo.port,
            lan: Boolean(window.__mockState.serverInfo.lan),
            lanIp: window.__mockState.serverInfo.lanIp ?? null,
            guestEnabled: Boolean(window.__mockState.serverInfo.guestEnabled),
            guestToken: window.__mockState.serverInfo.guestEnabled
              ? window.__mockState.serverInfo.guestToken
              : null,
          };
        case 'get_auth_info':
          return { permission: 'write', is_guest: false };
        case 'set_lan_access': {
          const enabled = Boolean(args?.allow ?? args?.enabled);
          window.__mockState.serverInfo.lanEnabled = enabled;
          window.__mockState.serverInfo.lanPending = enabled !== window.__mockState.serverInfo.lan;
          return null;
        }
        case 'set_guest_access':
          window.__mockState.serverInfo.guestEnabled = Boolean(args?.allow ?? args?.enabled);
          return null;
        case 'rotate_guest_token': {
          const nextTok = 'mock-guest-token-' + Math.floor(Math.random() * 100000);
          window.__mockState.serverInfo.guestToken = nextTok;
          return nextTok;
        }
        case 'open_web_ui':
          return null;

        case 'start_pairing_cmd':
          return {
            session_id: 'mock-pairing-session',
            code: 'ABCD1234',
            expires_in_seconds: 300,
          };
        case 'list_paired_devices_cmd':
          return { devices: window.__mockState.pairedDevices };
        case 'revoke_paired_device_cmd':
          window.__mockState.pairedDevices = window.__mockState.pairedDevices.filter(
            d => d.id !== args?.id
          );
          return null;

        // ── Lyrics commands ──
        case 'fetch_lyrics': {
          const tid = args?.trackId ?? args?.track_id;
          if (tid && window.__mockState.lyricsByTrack[tid]) {
            return window.__mockState.lyricsByTrack[tid];
          }
          return {
            syncedLyrics: '[00:00.00] Mock lyric line 1\n[00:05.00] Mock lyric line 2',
            plainLyrics: 'Mock lyric line 1\nMock lyric line 2',
            source: 'mock',
          };
        }
        case 'save_track_lyrics': {
          const tid = args?.trackId ?? args?.track_id;
          if (tid) {
            window.__mockState.lyricsByTrack[tid] = {
              syncedLyrics: args?.lrcContent ?? args?.lrc_content ?? '',
              plainLyrics: '',
              source: args?.source ?? 'manual',
            };
          }
          return { ok: true };
        }
        case 'align_lyrics_with_ai':
          return '[00:00.00] Mock aligned line 1\n[00:05.00] Mock aligned line 2';

        // ── cross-device playback (Spotify-Connect style) ──
        case 'get_playback_state':
          return window.__mockState.playbackSnapshot ?? null;
        case 'publish_playback_state':
          window.__mockState.playbackSnapshot = args?.snapshot ?? null;
          return null;
        case 'send_remote_command':
          return null;

        // ── collaborative listening rooms (v1 + v2: 31 commands) ──
        case 'room_list':
          return window.__mockState.rooms ?? [];
        case 'room_get': {
          const rid = args?.roomId ?? args?.room_id;
          return (window.__mockState.roomsData && window.__mockState.roomsData[rid]) ?? null;
        }
        case 'room_create': {
          const id = 'mock-room-' + Math.floor(Math.random() * 100000);
          const ownerId = args?.ownerDeviceId ?? args?.owner_device_id ?? 'desktop';
          const ownerName = args?.ownerName ?? args?.owner_name ?? 'Owner';
          const meta = {
            id,
            name: args?.name ?? 'Mock Room',
            description: args?.description ?? '',
            visibility: args?.visibility ?? 'public',
            has_password: Boolean(args?.password),
            owner_device_id: ownerId,
            owner_name: ownerName,
            cover_url: args?.coverUrl ?? args?.cover_url ?? '',
            max_members: args?.maxMembers ?? args?.max_members ?? 0,
            playback_mode: args?.playbackMode ?? args?.playback_mode ?? 'sync',
            created_at: Math.floor(Date.now() / 1000),
          };
          const roomData = {
            meta,
            members: {
              [ownerId]: {
                device_id: ownerId,
                device_name: ownerName,
                role: 'owner',
                joined_at: meta.created_at,
                last_seen_at: meta.created_at,
              },
            },
            playback: {
              track: null,
              position_seconds: 0,
              is_playing: false,
              volume: 80,
              repeat_mode: 'off',
              queue: [],
            },
          };
          window.__mockState.rooms = [...(window.__mockState.rooms ?? []), meta];
          window.__mockState.roomsData = { ...(window.__mockState.roomsData ?? {}), [id]: roomData };
          return {
            room: roomData,
            member_token: 'mock-member-token',
            creator_token: 'mock-creator-token',
            ...roomData,
          };
        }
        case 'room_join': {
          const rid = args?.roomId ?? args?.room_id;
          const roomData = (window.__mockState.roomsData && window.__mockState.roomsData[rid]) ?? {
            meta: {
              id: rid,
              name: 'Mock Room',
              description: '',
              visibility: 'public',
              has_password: false,
              owner_device_id: 'desktop',
              owner_name: 'Owner',
              cover_url: '',
              max_members: 0,
              playback_mode: 'sync',
              created_at: Math.floor(Date.now() / 1000),
            },
            members: {},
            playback: {
              track: null,
              position_seconds: 0,
              is_playing: false,
              volume: 80,
              repeat_mode: 'off',
              queue: [],
            },
          };
          return { role: 'owner', member_token: 'mock-member-token', room: roomData };
        }
        case 'room_request_list': {
          const rid = args?.roomId ?? args?.room_id;
          return (rid && window.__mockState.roomRequests[rid]) || [];
        }
        case 'room_save_as_playlist':
          return {
            ok: true,
            playlist_id: 'mock-room-playlist-' + Math.floor(Math.random() * 100000),
            count: 0,
          };
        case 'room_queue_add': {
          const rid = args?.roomId ?? args?.room_id;
          const tid = args?.trackId ?? args?.track_id;
          const r = rid && window.__mockState.roomsData?.[rid];
          const tr = window.__mockState.tracks.find(t => String(t.id) === String(tid));
          if (r && tr) {
            r.playback.queue.push({
              id: 'qe-' + Math.floor(Math.random() * 100000),
              track_id: tr.id,
              position: r.playback.queue.length,
              added_by: args?.deviceId ?? args?.device_id ?? 'desktop',
              added_at: Math.floor(Date.now() / 1000),
              title: tr.title,
              artist: tr.artist,
              duration: tr.duration,
              cover_url: tr.cover_url ?? '',
              file_path: tr.file_path,
            });
            emitMockEvent('room-queue-changed', { room_id: rid, queue: r.playback.queue });
          }
          return { ok: true };
        }
        case 'room_play': {
          const rid = args?.roomId ?? args?.room_id;
          const r = rid && window.__mockState.roomsData?.[rid];
          if (r) {
            if (!r.playback.track && r.playback.queue.length > 0) {
              const first = r.playback.queue.shift();
              r.playback.track = {
                id: first.track_id,
                title: first.title,
                artist: first.artist,
                duration: first.duration,
                cover_url: first.cover_url,
                file_path: first.file_path,
              };
              r.playback.position_seconds = 0;
              emitMockEvent('room-queue-changed', { room_id: rid, queue: r.playback.queue });
            }
            r.playback.is_playing = Boolean(r.playback.track);
            emitMockEvent('room-state', { room_id: rid, ...r.playback });
          }
          return { ok: true };
        }
        case 'room_pause': {
          const rid = args?.roomId ?? args?.room_id;
          const r = rid && window.__mockState.roomsData?.[rid];
          if (r) {
            r.playback.is_playing = false;
            emitMockEvent('room-state', { room_id: rid, ...r.playback });
          }
          return { ok: true };
        }
        case 'room_skip': {
          const rid = args?.roomId ?? args?.room_id;
          const r = rid && window.__mockState.roomsData?.[rid];
          if (r) {
            if (r.playback.queue.length > 0) {
              const next = r.playback.queue.shift();
              r.playback.track = {
                id: next.track_id,
                title: next.title,
                artist: next.artist,
                duration: next.duration,
                cover_url: next.cover_url,
                file_path: next.file_path,
              };
              r.playback.position_seconds = 0;
              r.playback.is_playing = true;
            } else {
              r.playback.track = null;
              r.playback.is_playing = false;
              r.playback.position_seconds = 0;
            }
            emitMockEvent('room-queue-changed', { room_id: rid, queue: r.playback.queue });
            emitMockEvent('room-state', { room_id: rid, ...r.playback });
          }
          return { ok: true };
        }
        case 'room_previous': {
          const rid = args?.roomId ?? args?.room_id;
          const r = rid && window.__mockState.roomsData?.[rid];
          if (r) {
            r.playback.position_seconds = 0;
            emitMockEvent('room-state', { room_id: rid, ...r.playback });
          }
          return { ok: true };
        }
        case 'room_seek': {
          const rid = args?.roomId ?? args?.room_id;
          const r = rid && window.__mockState.roomsData?.[rid];
          if (r && typeof args?.seconds === 'number') {
            r.playback.position_seconds = args.seconds;
            emitMockEvent('room-state', { room_id: rid, ...r.playback });
          }
          return { ok: true };
        }
        case 'room_playback_ready': {
          const rid = args?.roomId ?? args?.room_id;
          const r = rid && window.__mockState.roomsData?.[rid];
          if (r) {
            emitMockEvent('room-state', { room_id: rid, ...r.playback });
          }
          return { ok: true };
        }
        case 'room_set_repeat': {
          const rid = args?.roomId ?? args?.room_id;
          const r = rid && window.__mockState.roomsData?.[rid];
          const mode = args?.repeatMode ?? args?.repeat_mode ?? 'off';
          if (r) {
            r.meta.repeat_mode = mode;
            r.playback.repeat_mode = mode;
            emitMockEvent('room-meta-changed', { room_id: rid, meta: r.meta });
          }
          return { ok: true };
        }
        case 'room_set_volume': {
          const rid = args?.roomId ?? args?.room_id;
          const r = rid && window.__mockState.roomsData?.[rid];
          if (r && typeof args?.value === 'number') {
            r.playback.volume = args.value;
            emitMockEvent('room-state', { room_id: rid, ...r.playback });
          }
          return { ok: true };
        }
        case 'room_update': {
          const rid = args?.roomId ?? args?.room_id;
          const r = rid && window.__mockState.roomsData?.[rid];
          if (r) {
            if (typeof args?.name === 'string' && args.name.trim()) {
              r.meta.name = args.name.trim();
            }
            if (typeof args?.description === 'string') {
              r.meta.description = args.description.trim();
            }
            if (typeof args?.visibility === 'string') {
              r.meta.visibility = args.visibility;
              if (args.visibility === 'private' && typeof args?.password === 'string' && args.password.trim()) {
                r.meta.has_password = true;
              } else if (args.visibility === 'public') {
                r.meta.has_password = false;
              }
            }
            const pm = args?.playbackMode ?? args?.playback_mode;
            if (typeof pm === 'string') r.meta.playback_mode = pm;
            const mm = args?.maxMembers ?? args?.max_members;
            if (typeof mm === 'number') r.meta.max_members = mm;
            const cu = args?.coverUrl ?? args?.cover_url;
            if (typeof cu === 'string') r.meta.cover_url = cu;
            const rp = args?.requestPolicy ?? args?.request_policy;
            if (typeof rp === 'string') r.meta.request_policy = rp;
            const ip = args?.isPinned ?? args?.is_pinned;
            if (typeof ip === 'boolean') r.meta.is_pinned = ip;
            const sv = args?.syncVolume ?? args?.sync_volume;
            if (typeof sv === 'boolean') r.meta.sync_volume = sv;
            if (Array.isArray(window.__mockState.rooms)) {
              window.__mockState.rooms = window.__mockState.rooms.map((rm: any) =>
                rm.id === rid ? { ...rm, ...r.meta } : rm,
              );
            }
            emitMockEvent('room-meta-changed', { room_id: rid, meta: { ...r.meta } });
            return { ...r.meta };
          }
          return null;
        }
        case 'room_delete':
        case 'room_leave':
        case 'room_kick':
        case 'room_set_role':
        case 'room_queue_add_batch':
        case 'room_queue_remove':
        case 'room_queue_reorder':
        case 'room_queue_clear':
        case 'room_queue_add_playlist':
        case 'room_heartbeat':
        case 'room_transfer_ownership':
        case 'room_request_add': {
          const rid = args?.roomId ?? args?.room_id;
          const tid = args?.trackId ?? args?.track_id;
          const tr = window.__mockState.tracks.find(t => String(t.id) === String(tid));
          if (rid && tr) {
            const list = window.__mockState.roomRequests[rid] || [];
            const entry = {
              id: 'req-' + Math.floor(Math.random() * 100000),
              track_id: tr.id,
              title: tr.title,
              artist: tr.artist,
              duration: tr.duration,
              cover_url: tr.cover_url ?? '',
              requested_by: args?.deviceId ?? args?.device_id ?? 'desktop',
              requester_name: args?.requesterName ?? args?.requester_name ?? 'Guest',
              note: args?.note ?? '',
              upvotes: [],
              status: 'pending',
              created_at: Math.floor(Date.now() / 1000),
            };
            window.__mockState.roomRequests[rid] = [...list, entry];
            emitMockEvent('room-requests-changed', {
              room_id: rid,
              requests: window.__mockState.roomRequests[rid],
            });
            return entry;
          }
          return { ok: true };
        }
        case 'room_request_vote':
        case 'room_request_approve':
        case 'room_request_reject':
        case 'room_request_remove':
        case 'room_report':
          return { ok: true };

        // ── OS media & window controls: fire-and-forget in the real app ──
        case 'set_mini_player':
        case 'update_os_metadata':
        case 'update_os_playback_state':
          return null;

        // ── AI / network / streaming commands ──
        case 'analyze_track':
          return {
            suggestion: 'Mock: hợp với playlist tập trung.',
            vibe: '120 BPM • Mock • Chill',
            sentiment: 'Mock: giai điệu tươi sáng.',
          };
        case 'analyze_eq':
          return { bands: [0, 0, 0, 0, 0, 0, 0, 0, 0, 0], reason: 'Mock EQ' };
        case 'download_youtube': {
          const emit = (phase, percent, title) => {
            const handlers = window.__mockListeners?.['download_progress'] || [];
            for (const h of handlers) {
              if (typeof window['_' + h] === 'function') {
                window['_' + h]({
                  event: 'download_progress',
                  id: Math.floor(Math.random() * 10000000),
                  payload: { phase, percent, title }
                });
              }
            }
          };
          setTimeout(() => emit('downloading', 65, 'Mock Downloaded Track'), 50);
          return 'Mock: đã bắt đầu tải.';
        }
        case 'search_youtube':
        case 'stream_youtube_search':
        case 'youtube_mix':
        case 'youtube_playlist':
          return [];
        case 'resolve_stream_matches':
          return { matches: [] };
        case 'web_search':
          return { query: args?.query ?? '', results: [] };
        case 'image_search':
          return { query: args?.query ?? '', urls: [] };
        case 'search_headphone_eq':
          return { found: false, headphone: null, gains: [] };
        case 'client_playback_action':
          return { ok: true, event: 'omni-client-playback', targetDeviceId: args?.targetDeviceId ?? null, action: args?.action ?? null, target: args?.target ?? null, payload: null };
        case 'client_queue_action':
          return { ok: true, event: 'omni-client-queue', scope: null, targetDeviceId: args?.targetDeviceId ?? null, queue: [], payload: null };
        case 'client_navigate_ui':
          return { ok: true, event: 'omni-client-navigate', targetDeviceId: args?.targetDeviceId ?? null, tab: args?.tab ?? 'home' };
        case 'client_sleep_timer':
          return { ok: true, event: 'omni-client-sleep-timer', targetDeviceId: args?.targetDeviceId ?? null, minutes: args?.minutes ?? 0 };
        case 'learn_reasoning':
          return { ok: true, id: 'mock-reasoning-1', contextNodeId: null, text: '' };
        case 'insert_stream_track': {
          const st = args?.track;
          if (st?.video_id) {
            const existing = window.__mockState.tracks.find(
              t => t.video_id === st.video_id || t.file_path === `yt:${st.video_id}`
            );
            if (existing) return existing.id;
            const newId = `yt-stream-${st.video_id}`;
            window.__mockState.tracks.push({
              id: newId,
              title: st.title || 'YouTube Track',
              artist: st.artist || 'YouTube',
              file_path: `yt:${st.video_id}`,
              source_type: 'stream',
              video_id: st.video_id,
              duration: Number(st.duration) || 180,
              cover_url: st.thumbnail_url || '',
            });
            return newId;
          }
          return null;
        }
        case 'convert_stream_to_download':
          return null;
        case 'global_search': {
          const q = String(args?.query ?? '').trim().toLowerCase();
          const source = String(args?.source ?? 'both');
          const libMatches =
            source === 'library' || source === 'both'
              ? window.__mockState.tracks.filter(
                  t =>
                    !q ||
                    String(t.title).toLowerCase().includes(q) ||
                    String(t.artist).toLowerCase().includes(q)
                )
              : [];
          let ytMatches = [];
          if ((source === 'youtube' || source === 'both') && q.length >= 2) {
            const vid = 'ytMock_' + q.replace(/[^a-z0-9]/gi, '').slice(0, 8);
            let ytTrack = window.__mockState.tracks.find(t => t.video_id === vid);
            if (!ytTrack) {
              ytTrack = {
                id: `yt-${vid}`,
                title: `YouTube Live: ${args.query}`,
                artist: 'YouTube Artist',
                file_path: `yt:${vid}`,
                source_type: 'stream',
                video_id: vid,
                duration: 215,
                cover_url: '',
              };
              window.__mockState.tracks.push(ytTrack);
            }
            ytMatches = [ytTrack];
          }
          return { library_tracks: libMatches, youtube_tracks: ytMatches, youtube_collections: [] };
        }

        // ── secrets: the key lives in the OS keychain, never the WebView ──
        case 'has_api_key':
          return Boolean(window.__mockState.hasApiKey);
        case 'set_api_key':
          window.__mockState.hasApiKey = true;
          return null;
        case 'clear_api_key':
          window.__mockState.hasApiKey = false;
          return null;

        // ── library, agent & system mutations ──
        case 'scan_folder':
        case 'import_files':
        case 'remove_library_folder':
        case 'batch_edit_metadata':
        case 'fix_metadata':
        case 'increment_play_count':
        case 'toggle_favorite':
        case 'save_agent_message':
        case 'undo_last_agent_action':
        case 'process_download_followup':
        case 'add_agent_memory':
        case 'delete_agent_memory':
        case 'clear_agent_memories':
        case 'shazam_recognize':
        case 'shazam_stop':
        case 'install_siri_shortcut':
        case 'fingerprint_stream':
        case 'remove_track_from_playlist':
        case 'add_track_to_playlist':
          return null;

        case 'get_genres': return [];
        case 'get_favorite_tracks': return [];
        case 'get_workout_space': return [];
        case 'get_relax_space': return [];
        case 'get_similar_track': return null;
        case 'get_playback_history': return [];
        case 'get_agent_memories': return [];
        case 'get_library_folders': return [];
        case 'get_daily_mix': return [];
        case 'get_focus_space': return [];
        case 'get_chat_session': return [];
        case 'list_chat_sessions': return [];
        case 'get_session_trajectory': return [];
        case 'delete_chat_session': return null;
        case 'get_pending_deep_link': return null;
        case 'plugin:deep-link|on_open_url': return Math.floor(Math.random() * 1000000000);
        case 'plugin:event|listen': {
          const ev = args?.event;
          const handlerId = args?.handler;
          if (ev && handlerId !== undefined) {
            window.__mockListeners = window.__mockListeners || {};
            window.__mockListeners[ev] = window.__mockListeners[ev] || [];
            window.__mockListeners[ev].push(handlerId);
          }
          return Math.floor(Math.random() * 1000000000);
        }
        case 'plugin:event|unlisten':
          return null;
        case 'agent_chat': {
          const m = (args?.prompt || '') as string;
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
    }

    window.__TAURI_INTERNALS__.invoke = async function (cmd, args) {
      console.log(`[Tauri Mock] IPC Command: ${cmd}`, args);
      if (cmd === 'gap_execute') {
        const targetCmd = String(args?.operationName ?? args?.operation_name ?? '').trim();
        const rawVars = args?.variables;
        const targetArgs =
          rawVars && typeof rawVars === 'object' && Object.keys(rawVars).length > 0
            ? rawVars
            : null;
        if (targetCmd && !targetCmd.startsWith('plugin:')) {
          window.__mockState.invokedCommands.push({ cmd: targetCmd, args: targetArgs });
        }
        try {
          const result = await dispatchMockCommand(targetCmd, targetArgs ?? {});
          return { data: { res: result }, errors: [] };
        } catch (err) {
          return {
            data: null,
            errors: [
              {
                message:
                  err && typeof err === 'object' && 'message' in err
                    ? String(err.message)
                    : String(err),
                extensions: { code: 'GAP_BRANCH_ERROR' },
              },
            ],
          };
        }
      }
      if (!String(cmd).startsWith('plugin:')) {
        window.__mockState.invokedCommands.push({ cmd, args: args ?? null });
      }
      return dispatchMockCommand(cmd, args);
    };
  });
}
