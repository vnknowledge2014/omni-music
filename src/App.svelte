<script lang="ts">
  import { call, subscribe, isTauri, needsToken, AUTH_FAILED_EVENT } from './lib/backend'
  import TokenGate from './lib/components/TokenGate.svelte'
  import { onMount } from 'svelte'
  import { Home, Search, Library, Music, Download, ListMusic, Disc, Users, Heart, Mic } from '@lucide/svelte'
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
  import { i18n } from './lib/i18n/index.svelte.ts'
  import { settingsState, setDownloadQuality, setAutoFixMetadata, DEFAULT_MENU_IDS } from './lib/settingsState.svelte.ts'
  import { deviceId } from './lib/deviceSync'
  import { stopListening } from './lib/events'
  import { SlidersHorizontal, Settings as SettingsIcon } from '@lucide/svelte'

  const rawMenuItems: MenuItem[] = $derived([
    { id: 'home', label: i18n.t('sidebar.home'), icon: Home },
    { id: 'search', label: i18n.t('sidebar.search'), icon: Search },
    { id: 'favorites', label: i18n.t('sidebar.favorites'), icon: Heart },
    { id: 'library', label: i18n.t('sidebar.all_tracks'), icon: Library },
    { id: 'playlists', label: i18n.t('sidebar.playlists'), icon: ListMusic },
    { id: 'albums', label: i18n.t('sidebar.albums'), icon: Disc },
    { id: 'artists', label: i18n.t('sidebar.artists'), icon: Users },
    { id: 'download', label: i18n.t('sidebar.download'), icon: Download },
    // Shazam needs the native mic + songrec pipeline, so it is desktop-only.
    ...(isTauri() ? [{ id: 'shazam', label: 'Shazam', icon: Mic }] : []),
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

  let activeId = $state('home')
  let activePill = $state('All')
  let tracks: Track[] = $state([])
  let status = $state('')
  let showContextPane = $state(true)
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

  async function loadTracks() {
    try {
      const result = (await call('get_tracks')) as any[]
      tracks = result.map(mapRustTrack)
      
      // Keep the audio queue synchronized with the database
      audioState.purgeMissingTracks(tracks)
      status = ''
    } catch (err) {
      status = `Failed to load tracks: ${err}`
      console.error(err)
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

  onMount(() => {
    i18n.init()
    if (!awaitingToken) loadTracks()
    
    if (!localStorage.getItem('omni_tour_completed')) {
      showWelcomeModal = true;
    }

    const handleDeepLink = (urlStr: string) => {
      if (!urlStr) return;
      try {
        const url = new URL(urlStr);
        if (url.protocol.startsWith('omnimusic')) {
          let text = url.searchParams.get('text');
          if (!text) {
             text = "DEBUG: Received URL but no text param: " + urlStr;
          }
          localStorage.setItem('omni_pending_ai_command', text);
          showContextPane = true;
          window.dispatchEvent(new CustomEvent('omni-ai-command'));
        }
      } catch (e) {
        localStorage.setItem('omni_pending_ai_command', "DEBUG: Invalid URL string: " + urlStr);
        showContextPane = true;
        window.dispatchEvent(new CustomEvent('omni-ai-command'));
      }
    };

    // Deep links are an OS integration the desktop app owns. In a browser the
    // plugin has no Tauri internals to talk to (it threw on every page load)
    // and the command is deliberately not exposed over HTTP (it 403'd).
    if (isTauri()) {
      // Warm start: the app is already running when the link arrives.
      onOpenUrl((urls) => {
        if (urls && urls.length > 0) {
          handleDeepLink(urls[0]);
        }
      });

      // Cold start: retrieve URL captured by Rust before JS was ready
      call<string | null>('get_pending_deep_link').then((url) => {
        if (url) {
          handleDeepLink(url);
        }
      });
    }

    const onAuthFailed = () => { awaitingToken = true }
    window.addEventListener(AUTH_FAILED_EVENT, onAuthFailed)

    const navToQueue = () => { activeId = 'queue'; }
    document.addEventListener('navToQueue', navToQueue)

    const toggleMini = async () => {
      isMiniPlayer = !isMiniPlayer;
      await call('set_mini_player', { mini: isMiniPlayer });
    };
    document.addEventListener('toggleMiniPlayer', toggleMini);

    const triggerReload = () => { loadTracks(); }
    window.addEventListener('reloadTracks', triggerReload);

    // Import the Tauri event listener and store the unlisten handle so we
    // can return a proper synchronous cleanup function from onMount.
    // (Returning inside .then() gives Svelte a Promise, not a function.)
    let unlistenFn: (() => void) | null = null
    let unlistenDragEnter: (() => void) | null = null
    let unlistenDragLeave: (() => void) | null = null
    let unlistenDrop: (() => void) | null = null
    let cancelled = false

    subscribe('tauri://drag-enter', () => { if (!document.documentElement.dataset.internalDrag) isDraggingFile = true }).then(u => { unlistenDragEnter = u });
    subscribe('tauri://drag-leave', () => { isDraggingFile = false }).then(u => { unlistenDragLeave = u });
    subscribe<{ paths: string[] }>('tauri://drop', async (event) => {
      isDraggingFile = false;
      if (event.payload.paths && event.payload.paths.length > 0) {
        try {
          status = i18n.t('app.importing');
          // The Rust parameter is `file_paths` (camelCased to `filePaths` over
          // IPC) — sending `paths` made every drag-and-drop import fail.
          const count = (await call('import_files', { filePaths: event.payload.paths })) as number;
          status = i18n.t('app.imported', { count });
          setTimeout(() => { status = '' }, 4000);
        } catch (e) {
          status = `${e}`;
          setTimeout(() => { status = '' }, 4000);
        }
      }
    }).then(u => { unlistenDrop = u });

    // The backend emits `metadata_fixed` once PER TRACK while a playlist
    // downloads, so a 50-track download used to trigger 50 full library
    // reloads. Coalesce the burst into a single refresh.
    let reloadDebounce: ReturnType<typeof setTimeout> | null = null
    subscribe('metadata_fixed', (event) => {
      console.log('Metadata fixed:', event.payload)
      status = i18n.t('app.metadata_fixed')
      if (reloadDebounce) clearTimeout(reloadDebounce)
      reloadDebounce = setTimeout(() => {
        reloadDebounce = null
        loadTracks()
      }, 400)
      setTimeout(() => { status = '' }, 4000)
    }).then((unlisten) => {
      if (cancelled) {
        // Component was destroyed before the promise resolved — clean up immediately.
        stopListening(unlisten)
      } else {
        unlistenFn = unlisten
      }
    })

    // Settings the chat can change on the device the user is using. Only the
    // handful that are safe and reversible; everything else is navigate_ui.
    subscribe<{ setting: string; value: string; target_device_id?: string | null }>(
      'agent-settings',
      (event) => {
        const { setting, value, target_device_id } = event.payload
        if (target_device_id && target_device_id !== deviceId()) return
        if (setting === 'language' && (value === 'vi' || value === 'en' || value === 'zh')) {
          i18n.setLocale(value)
        } else if (setting === 'download_quality') {
          if (value === 'bestaudio' || value === '192k' || value === '128k') {
            setDownloadQuality(value)
          }
        } else if (setting === 'auto_fix_metadata') {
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
    subscribe<{ tab: string }>('agent-navigate', (event) => {
      const tabMap: Record<string, string> = {
        'home': 'home', 'search': 'search', 'playlists': 'playlists',
        'albums': 'albums', 'artists': 'artists', 'favorites': 'favorites',
        'equalizer': 'eq', 'eq': 'eq', 'download': 'download',
        'settings': 'settings', 'lyrics': 'lyrics', 'queue': 'queue',
      };
      const mapped = tabMap[event.payload.tab] || event.payload.tab;
      activeId = mapped;
    })

    // Agent-initiated *actions* are broadcast to every connected client, so
    // without a host guard one chat message made the desktop and every browser
    // tab each scan, download and fix metadata — duplicating the work and, in
    // the browser, failing with a raw backend error because these commands are
    // deliberately not exposed over HTTP. The desktop owns the library, so it
    // performs them; the results reach every device through the shared
    // `library-updated` / `metadata_fixed` events.
    subscribe('agent-scan-library', () => {
      if (!isTauri()) return;
      handleScan();
    })

    subscribe('agent-recognize-song', () => {
      // Shazam records from the microphone through the native engine.
      if (!isTauri()) return;
      activeId = 'shazam'
      setTimeout(() => {
        window.dispatchEvent(new CustomEvent('shazam-start'))
      }, 100)
    })

    // Agent mini player toggle
    subscribe<{ enabled: boolean }>('agent-mini-player', async (event) => {
      if (!isTauri()) return;
      const shouldBeMini = event.payload.enabled;
      if (shouldBeMini !== isMiniPlayer) {
        isMiniPlayer = shouldBeMini;
        await call('set_mini_player', { mini: isMiniPlayer });
      }
    })

    // Agent auto-fix metadata.
    // `fix_metadata` requires trackId + filePath + title + artist; the previous
    // payload sent a synthetic id and an unknown `trackTitle` key, so the
    // command rejected every agent call. Resolve the real track first.
    subscribe<{ query: string }>('agent-fix-metadata', async (event) => {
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
          error: `Không tìm thấy bài hát "${event.payload.query}"`,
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
        });
      } catch (e) {
        console.error('Agent fix_metadata failed:', e);
      }
    })

    let unlistenAgentResponse: (() => void) | null = null;
    subscribe<any>('omni-agent-system-response', (event) => {
      window.dispatchEvent(new CustomEvent('omni-agent-system-response', { detail: event.payload }));
    }).then(u => { unlistenAgentResponse = u });

    let unlistenStreamBuffered: (() => void) | null = null;
    subscribe<any>('stream-buffered', (event) => {
      window.dispatchEvent(new CustomEvent('stream-buffered', { detail: event.payload }));
    }).then(u => { unlistenStreamBuffered = u });

    // Return a synchronous cleanup function so Svelte calls it on destroy.
    return () => {
      cancelled = true
      if (reloadDebounce) clearTimeout(reloadDebounce)
      // unlisten() returns a Promise; calling it bare leaks an unhandled
      // rejection on teardown (see lib/events.ts).
      stopListening(unlistenFn)
      stopListening(unlistenDragEnter)
      stopListening(unlistenDragLeave)
      stopListening(unlistenDrop)
      stopListening(unlistenAgentResponse)
      stopListening(unlistenStreamBuffered)
      document.removeEventListener('navToQueue', navToQueue)
      document.removeEventListener('toggleMiniPlayer', toggleMini)
      window.removeEventListener('reloadTracks', triggerReload)
      window.removeEventListener(AUTH_FAILED_EVENT, onAuthFailed)
    }
  })

  function handleKeydown(e: KeyboardEvent) {
    const target = e.target as HTMLElement;
    // Don't trigger shortcuts if user is typing in an input, textarea, or select
    if (
      target instanceof HTMLInputElement ||
      target instanceof HTMLTextAreaElement ||
      target instanceof HTMLSelectElement
    ) return;

    // For arrow keys: only capture them for volume/skip when NO specific
    // interactive element is focused (e.g. dropdown items, buttons in a
    // list, etc.). This preserves normal keyboard navigation in menus,
    // select elements, and other interactive widgets.
    const isInteractiveTarget =
      target.closest('button, a, [role="listbox"], [role="menu"], [role="option"]') !== null;

    switch (e.code) {
      case 'Space':
      case 'MediaPlayPause':
        e.preventDefault();
        audioState.togglePlay();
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
      loadTracks()
    }}
  />
{/if}

<div class="app-shell" class:mini-player={isMiniPlayer}>
  {#if !isMiniPlayer}
    <div class="app-body">
      <Sidebar {menuItems} bind:activeId bind:activePill />
      <div class="app-main glass">
        {#if activeId === 'home'}
          {#if activePill === 'All'}
            <HomeView {tracks} />
          {:else}
            <SpaceView space={activePill} />
          {/if}
        {:else if activeId === 'search'}
          <SearchView />
        {:else if activeId === 'download'}
          <DownloadView />
        {:else if activeId === 'shazam'}
          <ShazamView />
        {:else if activeId === 'lyrics'}
          <LyricsView />
        {:else if activeId === 'eq'}
          <EqualizerView />
        {:else if activeId === 'settings'}
          <SettingsView />
        {:else if activeId === 'library'}
          {#if isDesktop}
            <div class="toolbar">
              <button onclick={handleScan} class="btn-primary hover-lift press">{i18n.t('views.scan_folder')}</button>
            </div>
          {/if}
          <MainView title={i18n.t('views.all_tracks')} {tracks} />
        {:else if activeId === 'playlists'}
          <PlaylistsView />
        {:else if activeId === 'albums'}
          <AlbumsView />
        {:else if activeId === 'artists'}
          <ArtistsView />
        {:else if activeId === 'queue'}
          <QueueView />
        {:else if activeId === 'favorites'}
          <FavoritesView />
        {:else}
          {#if isDesktop}
            <div class="toolbar">
              <button onclick={handleScan} class="btn-primary hover-lift press">{i18n.t('views.scan_folder')}</button>
            </div>
          {/if}
          <MainView title={i18n.t('views.all_tracks')} {tracks} />
        {/if}
        {#if status}
          <div class="status-bar fade-in" role="status" aria-live="polite">{status}</div>
        {/if}
      </div>
      {#if showContextPane}
        <OmniContextPane />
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
      localStorage.setItem('omni_tour_completed', 'true');
    }}
  />
{/if}

<ContextMenu />
<ConfirmDialog />
<ToastHost />

<style>
  .toolbar {
    padding: 24px 32px 0;
  }

  .btn-primary {
    background: var(--accent);
    color: #000;
    border: none;
    border-radius: 999px;
    padding: 10px 24px;
    font-weight: 700;
    cursor: pointer;
    transition:
      transform 0.1s ease,
      box-shadow 0.2s ease,
      background 0.2s ease;
    box-shadow: var(--shadow-soft);
  }

  .btn-primary:hover {
    background: #2bf07a;
    box-shadow: var(--shadow-accent);
  }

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
