<script lang="ts">
  import {
    call,
    subscribe,
    isTauri,
    needsToken,
    AUTH_FAILED_EVENT,
    consumePendingAuthFailure,
    peekPendingRoomId,
    consumePendingRoomId,
    setPendingRoomId,
    parseRoomIdFromInput,
  } from './lib/backend'
  import TokenGate from './lib/components/TokenGate.svelte'
  import { onMount } from 'svelte'
  import { safeLocalGet, safeLocalSet } from './lib/storage'
  import { Home, Search, Library, Music, Download, ListMusic, Disc, Users, Heart, Mic, Radio } from '@lucide/svelte'
  import Sidebar, { type MenuItem } from './lib/components/Sidebar.svelte'
  import HomeView from './lib/components/HomeView.svelte'
  import MainView from './lib/components/MainView.svelte'
  import SearchView from './lib/components/SearchView.svelte'
  import DownloadView from './lib/components/DownloadView.svelte'
  import LyricsView from './lib/components/LyricsView.svelte'
  import EqualizerView from './lib/components/EqualizerView.svelte'
  import SettingsView from './lib/components/SettingsView.svelte'
  import AlbumsView from './lib/components/AlbumsView.svelte'
  import ArtistsView from './lib/components/ArtistsView.svelte'
  import { onOpenUrl } from '@tauri-apps/plugin-deep-link'
  import PlaylistsView from './lib/components/PlaylistsView.svelte'
  import RoomsView from './lib/components/RoomsView.svelte'
  import RoomView from './lib/components/RoomView.svelte'
  import { roomSync } from './lib/roomSync.svelte.ts'
  import QueueView from './lib/components/QueueView.svelte'
  import FavoritesView from './lib/components/FavoritesView.svelte'
  import ShazamView from './lib/components/ShazamView.svelte'
  import PlayerBar from './lib/components/PlayerBar.svelte'
  import OmniContextPane from './lib/components/OmniContextPane.svelte'
  import ContextMenu from './lib/components/ContextMenu.svelte'
  import ConfirmDialog from './lib/components/ConfirmDialog.svelte'
  import ToastHost from './lib/components/ToastHost.svelte'
  import SpaceView from './lib/components/SpaceView.svelte'
  import FingerprintProgress from './lib/components/FingerprintProgress.svelte'
  import { audioState, formatDuration, mapRustTrack, type Track } from './lib/audio.svelte.ts'
  import { authState } from './lib/authState.svelte'
  import { i18n } from './lib/i18n/index.svelte.ts'
  import { settingsState, setDownloadQuality, setAutoFixMetadata, DEFAULT_MENU_IDS } from './lib/settingsState.svelte.ts'
  import { deviceId, isGuestMode } from './lib/deviceSync'
  import { toasts } from './lib/toastState.svelte.ts'
  import { stopListening } from './lib/events'
  import { resolveAgentNavigateTab } from './lib/omniContextHelpers'
  import { registerOmniWebMcp } from './lib/webMcp'
  import { SlidersHorizontal, Settings as SettingsIcon } from '@lucide/svelte'

  const rawMenuItems: MenuItem[] = $derived([
    { id: 'home', label: i18n.t('sidebar.home'), icon: Home },
    { id: 'search', label: i18n.t('sidebar.search'), icon: Search },
    { id: 'favorites', label: i18n.t('sidebar.favorites'), icon: Heart },
    { id: 'library', label: i18n.t('sidebar.all_tracks'), icon: Library },
    { id: 'playlists', label: i18n.t('sidebar.playlists'), icon: ListMusic },
    { id: 'rooms', label: i18n.t('sidebar.rooms'), icon: Radio },
    { id: 'albums', label: i18n.t('sidebar.albums'), icon: Disc },
    { id: 'artists', label: i18n.t('sidebar.artists'), icon: Users },
    ...(canAccessDownloadTab() ? [{ id: 'download', label: i18n.t('sidebar.download'), icon: Download }] : []),
    // Shazam needs the native mic + songrec pipeline, so it is desktop-only.
    ...(isTauri() ? [{ id: 'shazam', label: i18n.t('sidebar.shazam'), icon: Mic }] : []),
    { id: 'lyrics', label: i18n.t('sidebar.lyrics'), icon: Music },
    { id: 'eq', label: i18n.t('sidebar.equalizer'), icon: SlidersHorizontal },
    { id: 'settings', label: i18n.t('sidebar.settings'), icon: SettingsIcon }
  ])

  const menuItems: MenuItem[] = $derived((() => {
    const order = settingsState.sidebarOrder;
    if (!order || order.length === 0) return rawMenuItems;
    
    const sorted: MenuItem[] = [];
    const available = [...rawMenuItems];
    
    for (const id of order) {
      const idx = available.findIndex(i => i.id === id);
      if (idx !== -1) {
        sorted.push(available[idx]);
        available.splice(idx, 1);
      }
    }
    sorted.push(...available);
    return sorted;
  })())

  let activeId = $state(!needsToken() && peekPendingRoomId() ? 'rooms' : 'home')
  let activePill = $state('All')
  let tracks: Track[] = $state([])
  let status = $state('')
  let showContextPane = $state(typeof window !== 'undefined' ? window.innerWidth > 1100 : true)
  let isMiniPlayer = $state(false)
  let isDraggingFile = $state(false)

  /**
   * Browser hosts must authenticate before any API call works. Without this the
   * app rendered an empty library plus "missing or invalid bearer token", which
   * told the user nothing about what to do.
   */
  let awaitingToken = $state(needsToken())
  /** Desktop-only features (disk scan, import, Shazam, Siri, mini player). */
  const isDesktop = isTauri()
  const initiallyNeedsToken = needsToken()
  let tracksLoading = $state(!initiallyNeedsToken)
  let hasLoadedTracksOnce = $state(false)
  let tracksError = $state('')
  let inviteConnecting = $state(!initiallyNeedsToken && Boolean(peekPendingRoomId()))
  let inviteJoinError = $state('')

  function canAccessDownloadTab(): boolean {
    return authState.canWrite && (isDesktop || authState.loaded)
  }

  function getErrorStatus(err: unknown): number | undefined {
    if (err && typeof err === 'object' && 'status' in err) {
      const code = (err as { status?: unknown }).status
      if (typeof code === 'number') return code
    }
    return undefined
  }

  async function loadTracks() {
    tracksLoading = true
    tracksError = ''
    try {
      const result = (await call('get_tracks')) as any[]
      hasLoadedTracksOnce = true
      tracks = result.map(mapRustTrack)
      
      // Keep the audio queue synchronized with the database
      audioState.purgeMissingTracks(tracks)
      status = ''
    } catch (err) {
      const errMsg = err instanceof Error ? err.message : String(err || '')
      tracksError = errMsg || i18n.t('home.connect_failed')
      status = i18n.t('app.load_failed', { error: errMsg })
      console.error(err)
    } finally {
      tracksLoading = false
    }
  }

  async function handleScan() {
    try {
      status = i18n.t('app.scanning')
      const count = (await call('scan_folder')) as number
      status = i18n.t('app.scanned', { count })
      await loadTracks()
    } catch (err) {
      status = i18n.t('app.scan_failed', { error: String(err) })
      console.error(err)
    }
  }

  interface RustTrack {
    id: string
    title: string
    artist: string
    album: string
    duration: number
    cover_url: string
    file_path: string
  }

  import { initTour } from './lib/tour';
  import WelcomeModal from './lib/components/WelcomeModal.svelte';
  let showWelcomeModal = $state(false);

  $effect(() => {
    if (activeId === 'download' && !canAccessDownloadTab()) {
      activeId = 'home'
    }
  })

  let joiningInviteInFlight = false

  function isTransientInviteError(statusCode: number | undefined, msgLower: string): boolean {
    if (msgLower.includes('403') || msgLower.includes('password')) return false
    return (
      statusCode === 408 ||
      statusCode === 502 ||
      statusCode === 503 ||
      statusCode === 504 ||
      statusCode === undefined
    )
  }

  async function processPendingRoomInvite() {
    const pendingRoomId = peekPendingRoomId()
    if (!pendingRoomId || awaitingToken || joiningInviteInFlight) {
      if (!pendingRoomId) inviteConnecting = false
      return
    }
    joiningInviteInFlight = true
    inviteConnecting = true
    inviteJoinError = ''
    try {
      // Skip onboarding tour overlay when entering straight via a shared room link
      showWelcomeModal = false
      safeLocalSet('omni_tour_completed', 'true')
      activeId = 'rooms'

      if (roomSync.currentRoom?.meta.id === pendingRoomId) {
        consumePendingRoomId()
        return
      }

      await roomSync.joinRoom(pendingRoomId)
      consumePendingRoomId()
      toasts.success(i18n.t('rooms.syncing') || 'Đã vào phòng')
    } catch (err: unknown) {
      const statusCode = getErrorStatus(err)
      const rawMsg = err instanceof Error ? err.message : String(err || '')
      const msgLower = rawMsg.toLowerCase()
      if (statusCode === 401 || awaitingToken) {
        // Keep pendingRoomId until the guest re-authorizes via TokenGate.
        activeId = 'rooms'
      } else if (statusCode === 403 || msgLower.includes('403') || msgLower.includes('password')) {
        // Keep pendingRoomId so RoomsView auto-opens the password prompt for this private room!
        activeId = 'rooms'
      } else if (isTransientInviteError(statusCode, msgLower)) {
        // Preserve pendingRoomId on timeout/network failure so Retry works without re-opening the link.
        activeId = 'rooms'
        inviteJoinError = rawMsg || i18n.t('home.connect_failed')
      } else {
        consumePendingRoomId()
        toasts.error(rawMsg)
      }
    } finally {
      joiningInviteInFlight = false
      inviteConnecting = false
    }
  }

  function bootstrapInitialConnection() {
    if (awaitingToken) return
    const hasPendingInvite = Boolean(peekPendingRoomId())
    if (hasPendingInvite) {
      showWelcomeModal = false
      safeLocalSet('omni_tour_completed', 'true')
      activeId = 'rooms'
      inviteConnecting = true
      inviteJoinError = ''
    }
    void authState.refreshAuthInfo()
    void loadTracks()
    if (hasPendingInvite) {
      void processPendingRoomInvite()
    }
  }

  function retryInitialConnection() {
    if (awaitingToken) return
    tracksError = ''
    inviteJoinError = ''
    bootstrapInitialConnection()
  }

  onMount(() => {
    i18n.init()
    const onAuthFailed = () => {
      awaitingToken = true
      inviteConnecting = false
      tracksLoading = false
      hasLoadedTracksOnce = false
    }
    window.addEventListener(AUTH_FAILED_EVENT, onAuthFailed)
    if (consumePendingAuthFailure()) {
      onAuthFailed()
    }

    const hasPendingInvite = Boolean(peekPendingRoomId())
    if (!awaitingToken) {
      bootstrapInitialConnection()
    }

    const tourCompleted = Boolean(safeLocalGet('omni_tour_completed'))
    if (!hasPendingInvite && !tourCompleted) {
      showWelcomeModal = true
    }

    let cancelled = false
    const extraUnlisteners: Array<() => void> = []

    let lastDeepLinkUrl = '';
    let lastDeepLinkTime = 0;

    const handleDeepLink = (urlStr: string) => {
      if (!urlStr || cancelled) return;
      const now = Date.now();
      // Deduplicate identical deep-link URLs delivered by both `onOpenUrl` and `get_pending_deep_link` during cold start
      if (urlStr === lastDeepLinkUrl && now - lastDeepLinkTime < 1500) {
        return;
      }
      lastDeepLinkUrl = urlStr;
      lastDeepLinkTime = now;
      try {
        const roomInviteId = parseRoomIdFromInput(urlStr);
        if (roomInviteId) {
          setPendingRoomId(roomInviteId);
          void processPendingRoomInvite();
          return;
        }
        const url = new URL(urlStr);
        if (url.protocol.startsWith('omnimusic')) {
          const text = url.searchParams.get('text')?.trim();
          if (!text) return;
          safeLocalSet('omni_pending_ai_command', text);
          showContextPane = true;
          window.dispatchEvent(new CustomEvent('omni-ai-command'));
        }
      } catch {
        // Ignore malformed deep-link URLs rather than injecting debug text into chat.
      }
    };

    // Deep links are an OS integration the desktop app owns. In a browser the
    // plugin has no Tauri internals to talk to (it threw on every page load)
    // and the command is deliberately not exposed over HTTP (it 403'd).
    if (isTauri()) {
      // Warm start: the app is already running when the link arrives.
      Promise.resolve(
        onOpenUrl((urls) => {
          if (urls && urls.length > 0) {
            handleDeepLink(urls[0]);
          }
        })
      ).then((unlisten) => {
        if (typeof unlisten === 'function') {
          if (cancelled) stopListening(unlisten);
          else extraUnlisteners.push(unlisten);
        }
      }).catch(() => {});

      // Cold start: retrieve URL captured by Rust before JS was ready
      call<string | null>('get_pending_deep_link').then((url) => {
        if (url && !cancelled) {
          handleDeepLink(url);
        }
      }).catch(() => {});
    }

    // AUTH_FAILED_EVENT listener is registered at the top of onMount before initial requests.

    const navToQueue = () => { activeId = 'queue'; }
    document.addEventListener('navToQueue', navToQueue)

    const navToRooms = () => { activeId = 'rooms'; }
    window.addEventListener('omni-navigate-rooms', navToRooms)

    const toggleMini = async () => {
      if (!isTauri()) return;
      try {
        isMiniPlayer = !isMiniPlayer;
        await call('set_mini_player', { mini: isMiniPlayer });
      } catch (err) {
        console.warn('Failed to toggle mini player:', err);
      }
    };
    document.addEventListener('toggleMiniPlayer', toggleMini);

    const triggerReload = () => { loadTracks(); }
    window.addEventListener('reloadTracks', triggerReload);

    // Import the Tauri event listener and store the unlisten handle so we
    // can return a proper synchronous cleanup function from onMount.
    // (Returning inside .then() gives Svelte a Promise, not a function.)
    let unlistenFn: (() => void) | null = null
    let internalDomDragActive = false

    const onWindowDragStart = () => {
      internalDomDragActive = true
      isDraggingFile = false
    }
    const clearDragOverlay = () => {
      internalDomDragActive = false
      isDraggingFile = false
    }
    const onEscapeClearDrag = (e: KeyboardEvent) => {
      if (e.key === 'Escape' && isDraggingFile) {
        isDraggingFile = false
      }
    }
    window.addEventListener('dragstart', onWindowDragStart, true)
    window.addEventListener('dragend', clearDragOverlay, true)
    window.addEventListener('drop', clearDragOverlay, true)
    window.addEventListener('pointerdown', clearDragOverlay, true)
    window.addEventListener('blur', clearDragOverlay)
    window.addEventListener('keydown', onEscapeClearDrag, true)

    // The backend emits `metadata_fixed` once PER TRACK while a playlist
    // downloads, so a 50-track download used to trigger 50 full library
    // reloads. Coalesce the burst into a single refresh.
    let reloadDebounce: ReturnType<typeof setTimeout> | null = null
    const scheduleReloadTracks = (delayMs = 400) => {
      if (reloadDebounce) clearTimeout(reloadDebounce)
      reloadDebounce = setTimeout(() => {
        reloadDebounce = null
        loadTracks()
      }, delayMs)
    }

    const trackSub = <T,>(event: string, handler: (ev: { payload: T }) => void) => {
      subscribe<T>(event, handler).then((u) => {
        if (cancelled) {
          stopListening(u)
        } else {
          extraUnlisteners.push(u)
        }
      }).catch(() => {})
    }

    const handleOsFileDrop = async (event: { payload?: { paths?: string[] } }) => {
      internalDomDragActive = false
      isDraggingFile = false
      const paths = event.payload?.paths
      if (Array.isArray(paths) && paths.length > 0 && authState.canWrite && !isGuestMode()) {
        try {
          status = i18n.t('app.importing')
          // The Rust parameter is `file_paths` (camelCased to `filePaths` over
          // IPC) — sending `paths` made every drag-and-drop import fail.
          const count = (await call('import_files', { filePaths: paths })) as number
          status = i18n.t('app.imported', { count })
          setTimeout(() => { status = '' }, 4000)
        } catch (e) {
          status = `${e}`
          setTimeout(() => { status = '' }, 4000)
        }
      }
    }

    trackSub<{ paths?: string[] }>('tauri://drag-enter', (event) => {
      if (internalDomDragActive || document.documentElement.dataset.internalDrag) {
        isDraggingFile = false
        return
      }
      const paths = event.payload?.paths
      if (Array.isArray(paths) && paths.length > 0 && authState.canWrite && !isGuestMode()) {
        isDraggingFile = true
      } else {
        isDraggingFile = false
      }
    })
    trackSub('tauri://drag-leave', () => {
      isDraggingFile = false
    })
    // Tauri v2 emits `tauri://drag-drop` (keep `tauri://drop` alias for legacy mocks).
    trackSub<{ paths?: string[] }>('tauri://drag-drop', handleOsFileDrop)
    trackSub<{ paths?: string[] }>('tauri://drop', handleOsFileDrop)

    subscribe('metadata_fixed', (event) => {
      console.log('Metadata fixed:', event.payload)
      if (event.payload !== 'favorite_toggled') {
        status = i18n.t('app.metadata_fixed')
        setTimeout(() => { status = '' }, 4000)
      }
      scheduleReloadTracks(400)
    }).then((unlisten) => {
      if (cancelled) {
        // Component was destroyed before the promise resolved — clean up immediately.
        stopListening(unlisten)
      } else {
        unlistenFn = unlisten
      }
    })

    trackSub('audio-library-updated', () => scheduleReloadTracks(150))
    trackSub('library-updated', () => scheduleReloadTracks(150))
    trackSub('sse-resync', () => {
      if (awaitingToken) return
      if (!authState.loaded) {
        void authState.refreshAuthInfo()
      }
      if (!tracksLoading) {
        if (Boolean(tracksError) || !hasLoadedTracksOnce) {
          void loadTracks()
        } else {
          scheduleReloadTracks(200)
        }
      }
      if (peekPendingRoomId() && (inviteJoinError || !roomSync.isInRoom)) {
        void processPendingRoomInvite()
      }
    })

    // Settings the chat can change on the device the user is using. Only the
    // handful that are safe and reversible; everything else is navigate_ui.
    trackSub<{ setting: string; value: string; target_device_id?: string | null }>(
      'agent-settings',
      (event) => {
        const { setting, value, target_device_id } = event.payload
        if (isGuestMode() && target_device_id !== deviceId()) return
        if (target_device_id && target_device_id !== deviceId() && !(isTauri() && target_device_id === 'desktop')) return
        if (setting === 'language' && (value === 'vi' || value === 'en' || value === 'zh')) {
          i18n.setLocale(value)
        } else if (setting === 'download_quality' && authState.canWrite && !isGuestMode()) {
          if (value === 'bestaudio' || value === '192k' || value === '128k') {
            setDownloadQuality(value)
          }
        } else if (setting === 'auto_fix_metadata' && authState.canWrite && !isGuestMode()) {
          setAutoFixMetadata(value === 'true')
        } else if (setting === 'sidebar_order') {
          // Only ids the sidebar knows; a typo must not empty the menu.
          const wanted = value.split(',').map((v) => v.trim()).filter(Boolean)
          const valid = wanted.filter((id) => DEFAULT_MENU_IDS.includes(id))
          const rest = DEFAULT_MENU_IDS.filter((id) => !valid.includes(id))
          if (valid.length) settingsState.saveSidebarOrder([...valid, ...rest])
        }
      },
    )

    // Agent tab navigation
    trackSub<{ tab: string; target_device_id?: string | null; targetDeviceId?: string | null }>('agent-navigate', (event) => {
      const targetDeviceId = event.payload?.target_device_id || event.payload?.targetDeviceId;
      if (isGuestMode() && targetDeviceId !== deviceId()) return;
      if (targetDeviceId && targetDeviceId !== deviceId() && !(isTauri() && targetDeviceId === 'desktop')) return;
      const mapped = resolveAgentNavigateTab(event.payload?.tab);
      if (!mapped || (mapped === 'shazam' && !isTauri()) || (mapped === 'download' && !canAccessDownloadTab())) return;
      activeId = mapped;
    })

    // Admin room report alert toast
    trackSub<{ room_id: string; room_name: string; reason: string; report_count: number }>(
      'room-reported',
      (event) => {
        if (!isTauri() && (!authState.canWrite || isGuestMode())) return
        const p = event.payload
        if (!p) return
        toasts.error(
          i18n.t('rooms.admin_report_alert', {
            name: p.room_name || p.room_id,
            reason: p.reason || '',
          }),
        )
      },
    )

    // Agent-initiated *actions* are broadcast to every connected client, so
    // without a host guard one chat message made the desktop and every browser
    // tab each scan, download and fix metadata — duplicating the work and, in
    // the browser, failing with a raw backend error because these commands are
    // deliberately not exposed over HTTP. The desktop owns the library, so it
    // performs them; the results reach every device through the shared
    // `library-updated` / `metadata_fixed` events.
    trackSub('agent-scan-library', () => {
      if (!isTauri()) return;
      handleScan();
    })

    trackSub<{ agent_session_id?: string }>('agent-recognize-song', (event) => {
      // Shazam records from the microphone through the native engine.
      if (!isTauri()) return;
      activeId = 'shazam'
      setTimeout(() => {
        window.dispatchEvent(new CustomEvent('shazam-start', {
          detail: { agent_session_id: event.payload?.agent_session_id }
        }))
      }, 100)
    })

    // Agent mini player toggle
    trackSub<{ enabled: boolean; already_applied?: boolean }>('agent-mini-player', async (event) => {
      if (!isTauri()) return;
      const shouldBeMini = event.payload.enabled;
      if (shouldBeMini !== isMiniPlayer) {
        isMiniPlayer = shouldBeMini;
        if (!event.payload.already_applied) {
          await call('set_mini_player', { mini: isMiniPlayer });
        }
      }
    })

    // Agent auto-fix metadata.
    // `fix_metadata` requires trackId + filePath + title + artist; the previous
    // payload sent a synthetic id and an unknown `trackTitle` key, so the
    // command rejected every agent call. Resolve the real track first.
    trackSub<{ query: string; agent_session_id?: string }>('agent-fix-metadata', async (event) => {
      if (!isTauri()) return;
      const query = (event.payload.query || '').trim().toLowerCase();
      if (!query) return;
      const match =
        tracks.find((t) => t.title?.toLowerCase() === query) ??
        tracks.find(
          (t) =>
            t.title?.toLowerCase().includes(query) ||
            `${t.artist} - ${t.title}`.toLowerCase().includes(query),
        );
      if (!match || !match.file_path) {
        status = i18n.t('app.scan_failed', {
          error: i18n.t('app.track_not_found', { query: event.payload.query }),
        });
        setTimeout(() => { status = '' }, 4000);
        return;
      }
      try {
        const apiBaseUrl = /* resolved by the backend from shared settings */ '';
        const agentModel = /* resolved by the backend from shared settings */ '';
        const apiKey = /* API key lives in the OS keychain; Rust resolves it. */ '';
        document.dispatchEvent(new CustomEvent('fixMetadataStarted', {
          detail: { trackId: match.id, trackName: `${match.title} — ${match.artist}` },
        }));
        await call('fix_metadata', {
          trackId: match.id,
          filePath: match.file_path,
          title: match.title,
          artist: match.artist,
          agentModel,
          apiKey,
          apiBaseUrl,
          agentSessionId: event.payload?.agent_session_id || null,
        });
      } catch (e) {
        console.error('Agent fix_metadata failed:', e);
      }
    })

    let unlistenAgentResponse: (() => void) | null = null;
    subscribe<any>('omni-agent-system-response', (event) => {
      window.dispatchEvent(new CustomEvent('omni-agent-system-response', { detail: event.payload }));
    }).then((u) => {
      if (cancelled) stopListening(u);
      else unlistenAgentResponse = u;
    }).catch(() => {});

    let unlistenStreamBuffered: (() => void) | null = null;
    subscribe<any>('stream-buffered', (event) => {
      window.dispatchEvent(new CustomEvent('stream-buffered', { detail: event.payload }));
    }).then((u) => {
      if (cancelled) stopListening(u);
      else unlistenStreamBuffered = u;
    }).catch(() => {});

    const unregisterWebMcp = registerOmniWebMcp({
      getActiveTab: () => activeId,
      isTauri: () => isTauri(),
      canAccessDownloadTab: () => canAccessDownloadTab(),
      resolveTab: (raw) => resolveAgentNavigateTab(raw),
      setActiveTab: (tab) => {
        activeId = tab
      },
      getRoomSnapshot: () => ({
        isInRoom: roomSync.isInRoom,
        playbackSource: roomSync.activePlaybackSource,
        currentRoomId: roomSync.currentRoom?.meta.id ?? null,
        currentRoomName: roomSync.currentRoom?.meta.name ?? null,
        isPlaying: roomSync.isInRoom && roomSync.activePlaybackSource === 'room'
          ? Boolean(roomSync.currentRoom?.playback?.is_playing)
          : Boolean(audioState.isPlaying),
        canControlPlayback: roomSync.canControlPlayback,
        trackTitle: roomSync.isInRoom && roomSync.activePlaybackSource === 'room'
          ? (roomSync.currentRoom?.playback?.track?.title ?? null)
          : (audioState.currentTrack?.title ?? null),
        trackArtist: roomSync.isInRoom && roomSync.activePlaybackSource === 'room'
          ? (roomSync.currentRoom?.playback?.track?.artist ?? null)
          : (audioState.currentTrack?.artist ?? null),
      }),
      joinRoomAction: async ({ roomId, autoPlay, password }) => {
        await roomSync.handleAgentRoomAction({
          action: 'join',
          room_id: roomId,
          auto_play: autoPlay,
          password: password ?? null,
          target_device_id: isTauri() ? 'desktop' : deviceId(),
        })
        return {
          ok: roomSync.currentRoom?.meta.id === roomId,
          roomId,
          playbackSource: roomSync.activePlaybackSource,
          isPlaying: Boolean(roomSync.currentRoom?.playback?.is_playing),
        }
      },
      leaveRoomAction: async (roomId) => {
        const res = await roomSync.leaveRoom(roomId)
        return { ok: Boolean(res?.ok) }
      },
      switchPlaybackSource: (source) => {
        roomSync.selectPlaybackSource(source)
        return { ok: true, playbackSource: roomSync.activePlaybackSource }
      },
      roomPlaybackAction: async (action) => {
        if (!roomSync.isInRoom) {
          throw new Error('Not currently joined to a listening room')
        }
        if (!roomSync.canControlPlayback) {
          throw new Error('Current role cannot control room playback')
        }
        if (action === 'play') await roomSync.play()
        else if (action === 'pause') await roomSync.pause()
        else if (action === 'next') await roomSync.skip()
        else await roomSync.previous()
        return { ok: true, action }
      },
    })

    // Return a synchronous cleanup function so Svelte calls it on destroy.
    return () => {
      cancelled = true
      unregisterWebMcp()
      if (reloadDebounce) clearTimeout(reloadDebounce)
      // unlisten() returns a Promise; calling it bare leaks an unhandled
      // rejection on teardown (see lib/events.ts).
      stopListening(unlistenFn)
      stopListening(unlistenAgentResponse)
      stopListening(unlistenStreamBuffered)
      for (const u of extraUnlisteners) stopListening(u)
      window.removeEventListener('dragstart', onWindowDragStart, true)
      window.removeEventListener('dragend', clearDragOverlay, true)
      window.removeEventListener('drop', clearDragOverlay, true)
      window.removeEventListener('pointerdown', clearDragOverlay, true)
      window.removeEventListener('blur', clearDragOverlay)
      window.removeEventListener('keydown', onEscapeClearDrag, true)
      document.removeEventListener('navToQueue', navToQueue)
      window.removeEventListener('omni-navigate-rooms', navToRooms)
      document.removeEventListener('toggleMiniPlayer', toggleMini)
      window.removeEventListener('reloadTracks', triggerReload)
      window.removeEventListener(AUTH_FAILED_EVENT, onAuthFailed)
    }
  })

  function handleKeydown(e: KeyboardEvent) {
    if (e.metaKey || e.ctrlKey || e.altKey) return;
    const target = e.target as HTMLElement | null;
    // Don't trigger shortcuts if user is typing in an input, textarea, select, or contenteditable
    if (
      target instanceof HTMLInputElement ||
      target instanceof HTMLTextAreaElement ||
      target instanceof HTMLSelectElement ||
      target?.isContentEditable
    ) return;

    // For Space / arrow keys: only capture them when NO interactive control is
    // focused AND no modal/dialog overlay is open (on macOS/WebKit, clicking a
    // button leaves activeElement on document.body even after a modal opens).
    const hasOpenDialog =
      typeof document !== 'undefined' &&
      document.querySelector(
        'dialog[open], [role="dialog"], [role="alertdialog"], .modal-backdrop, .sleep-timer-backdrop',
      ) !== null;
    const isInteractiveTarget =
      hasOpenDialog ||
      target?.closest(
        'button, a, summary, [role="button"], [role="slider"], [role="switch"], [role="tab"], [role="menuitem"], [role="combobox"], [role="listbox"], [role="menu"], [role="option"], dialog[open], [role="dialog"], [role="alertdialog"]',
      ) !== null;

    const shouldRouteShortcutsToRoom = roomSync.activePlaybackSource === 'room';

    if (shouldRouteShortcutsToRoom) {
      switch (e.code) {
        case 'Space':
        case 'MediaPlayPause':
          if (!isInteractiveTarget) {
            e.preventDefault();
            if (roomSync.canControlPlayback) {
              if (roomSync.isPlaying && roomSync.localRoomAudioMuted) {
                roomSync.setRoomAudioMuted(false);
              } else if (roomSync.currentRoom?.playback.is_playing) {
                void roomSync.pause();
              } else {
                void roomSync.play();
              }
            } else if (roomSync.isPlaying) {
              roomSync.toggleLocalMute();
            }
          }
          break;
        case 'ArrowLeft':
        case 'MediaTrackPrevious':
          if (!isInteractiveTarget && roomSync.canControlPlayback) {
            e.preventDefault();
            void roomSync.previous();
          }
          break;
        case 'ArrowRight':
        case 'MediaTrackNext':
          if (!isInteractiveTarget && roomSync.canControlPlayback) {
            e.preventDefault();
            void roomSync.skip();
          }
          break;
        case 'ArrowUp':
          if (!isInteractiveTarget) {
            e.preventDefault();
            if (roomSync.localRoomAudioMuted) {
              roomSync.setRoomAudioMuted(false);
            }
            if (roomSync.currentRoom?.meta.sync_volume && roomSync.canControlPlayback) {
              void roomSync.setVolume((roomSync.currentRoom?.playback.volume ?? 80) + 5);
            } else {
              roomSync.setLocalVolume(roomSync.localHeadphoneVolume + 5);
            }
          }
          break;
        case 'ArrowDown':
          if (!isInteractiveTarget) {
            e.preventDefault();
            if (roomSync.currentRoom?.meta.sync_volume && roomSync.canControlPlayback) {
              void roomSync.setVolume((roomSync.currentRoom?.playback.volume ?? 80) - 5);
            } else {
              roomSync.setLocalVolume(roomSync.localHeadphoneVolume - 5);
            }
          }
          break;
      }
      return;
    }

    switch (e.code) {
      case 'Space':
      case 'MediaPlayPause':
        if (!isInteractiveTarget) {
          e.preventDefault();
          audioState.togglePlay();
        }
        break;
      case 'ArrowLeft':
      case 'MediaTrackPrevious':
        if (!isInteractiveTarget) {
          e.preventDefault();
          audioState.playPrevious();
        }
        break;
      case 'ArrowRight':
      case 'MediaTrackNext':
        if (!isInteractiveTarget) {
          e.preventDefault();
          audioState.playNext(false);
        }
        break;
      case 'ArrowUp':
        if (!isInteractiveTarget) {
          e.preventDefault();
          audioState.setVolume(audioState.volume + 5);
        }
        break;
      case 'ArrowDown':
        if (!isInteractiveTarget) {
          e.preventDefault();
          audioState.setVolume(audioState.volume - 5);
        }
        break;
    }
  }
</script>

<svelte:window onkeydown={handleKeydown} />
<svelte:body class:is-mini-player={isMiniPlayer} />

{#if awaitingToken}
  <TokenGate
    onAuthorised={() => {
      awaitingToken = false
      tracksError = ''
      inviteJoinError = ''
      bootstrapInitialConnection()
    }}
  />
{/if}

<div class="app-shell" class:mini-player={isMiniPlayer} inert={awaitingToken || showWelcomeModal || undefined}>
  {#if !isMiniPlayer}
    <div class="app-body">
      <Sidebar {menuItems} bind:activeId bind:activePill />
      <div class="app-main glass">
        {#if activeId === 'home'}
          {#if activePill === 'All'}
            <HomeView
              {tracks}
              loading={tracksLoading}
              loadError={tracksError}
              onRetry={retryInitialConnection}
            />
          {:else}
            <SpaceView space={activePill} />
          {/if}
        {:else if activeId === 'search'}
          <SearchView />
        {:else if activeId === 'download'}
          <DownloadView />
        {:else if activeId === 'shazam' && isDesktop}
          <ShazamView />
        {:else if activeId === 'lyrics'}
          <LyricsView />
        {:else if activeId === 'eq'}
          <EqualizerView />
        {:else if activeId === 'settings'}
          <SettingsView />
        {:else if activeId === 'library'}
          <MainView title={i18n.t('views.all_tracks')} {tracks} onScan={isDesktop ? handleScan : undefined} />
        {:else if activeId === 'playlists'}
          <PlaylistsView />
        {:else if activeId === 'rooms'}
          {#if roomSync.currentRoom != null}
            <RoomView />
          {:else}
            <RoomsView
              {inviteConnecting}
              inviteError={inviteJoinError}
              onRetryInvite={retryInitialConnection}
            />
          {/if}
        {:else if activeId === 'albums'}
          <AlbumsView />
        {:else if activeId === 'artists'}
          <ArtistsView />
        {:else if activeId === 'queue'}
          <QueueView />
        {:else if activeId === 'favorites'}
          <FavoritesView />
        {:else}
          <MainView title={i18n.t('views.all_tracks')} {tracks} onScan={isDesktop ? handleScan : undefined} />
        {/if}
        {#if status}
          <div class="status-bar fade-in" role="status" aria-live="polite">{status}</div>
        {/if}
      </div>
      {#if showContextPane}
        <OmniContextPane activeTab={activeId} onClose={() => { showContextPane = false }} />
      {/if}
      
      {#if isDraggingFile && isDesktop}
        <div class="drag-overlay fade-in">
          <div class="drag-message">
            <Download size="48" style="margin-bottom: 16px;" />
            <h2>{i18n.t('app.drop_files')}</h2>
            <p>{i18n.t('app.supported_formats')}</p>
          </div>
        </div>
      {/if}
    </div>
  {/if}
  <PlayerBar bind:showContextPane {isMiniPlayer} />
  <FingerprintProgress />
</div>

{#if showWelcomeModal}
  <WelcomeModal 
    onStartTour={() => {
      showWelcomeModal = false;
      initTour();
    }}
    onSkipTour={() => {
      showWelcomeModal = false;
      safeLocalSet('omni_tour_completed', 'true');
    }}
  />
{/if}

<ContextMenu />
<ConfirmDialog />
<ToastHost />

<style>
  .status-bar {
    padding: 10px 32px;
    font-size: 13px;
    color: #ff6b6b;
    background: rgba(255, 107, 107, 0.1);
    border-top: 1px solid rgba(255, 107, 107, 0.3);
    flex-shrink: 0;
  }


  .drag-overlay {
    position: absolute;
    top: 0;
    left: 0;
    width: 100%;
    height: 100%;
    background: rgba(18, 18, 20, 0.85);
    backdrop-filter: blur(8px);
    display: flex;
    align-items: center;
    justify-content: center;
    z-index: 9999;
    border: 3px dashed var(--accent);
    border-radius: 12px;
    box-sizing: border-box;
    pointer-events: none;
  }

  .drag-message {
    display: flex;
    flex-direction: column;
    align-items: center;
    text-align: center;
    color: var(--accent);
  }

  .drag-message h2 {
    margin: 0 0 8px 0;
    font-size: 24px;
    font-weight: 700;
  }

  .drag-message p {
    margin: 0;
    color: var(--text-secondary);
  }
</style>
