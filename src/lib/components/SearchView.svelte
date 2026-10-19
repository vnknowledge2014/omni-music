<script lang="ts">
  import { call, subscribe } from '../backend'
  import { toasts } from '../toastState.svelte.ts';
  import { audioState, mapRustTrack, parseDurationString, type Track } from '../audio.svelte.ts'
  import VirtualList from './VirtualList.svelte'
  import MarqueeText from './MarqueeText.svelte'
  import { columnState } from '../columnState.svelte.ts'
  import { resizer } from '../actions/resizer.ts'
  import {
    Search,
    X,
    Play,
    Cloud,
    Download,
    Plus,
    Video,
    Disc3,
    Layers,
    Check,
    ListPlus,
    Radio,
  } from '@lucide/svelte'
  import { onMount } from 'svelte'
  import { searchState } from '../searchState.svelte.ts'
  import { getDownloadQuality, getAutoFixMetadata } from '../settingsState.svelte.ts'

  type SearchSource = 'library' | 'youtube' | 'both'

  let search = $derived(searchState.searchQuery)
  let searchSource = $derived(searchState.searchSource)
  let activeGenre = $derived(searchState.activeGenre)
  let filteredTracks: Track[] = $state([])
  let youtubeResults: any[] = $state([])
  let isSearching = $state(false)
  let isSearchingYoutube = $state(false)
  let searchError: string | null = $state(null)
  let youtubeError: string | null = $state(null)
  let dbGenres: string[] = $state([])
  let addedStreams = $state<Record<string, boolean>>({})

  let showPlaylistModal = $state(false)
  let playlistModalStream: any = $state(null)
  let availablePlaylists: any[] = $state([])

  let searchTimeout: ReturnType<typeof setTimeout>

  // Refs to the 3 source-tab buttons so the sliding indicator can
  // size itself to the active tab (the 3 labels have different widths).
  let libraryTabEl: HTMLButtonElement | undefined = $state()
  let youtubeTabEl: HTMLButtonElement | undefined = $state()
  let bothTabEl: HTMLButtonElement | undefined = $state()
  let indicatorX = $state(0)
  let indicatorW = $state(0)

  $effect(() => {
    const el =
      searchSource === 'library'
        ? libraryTabEl
        : searchSource === 'youtube'
          ? youtubeTabEl
          : bothTabEl
    if (!el) return
    // Read after the browser has applied the latest style so we get
    // the correct post-transition position.
    requestAnimationFrame(() => {
      if (!el) return
      indicatorX = el.offsetLeft
      indicatorW = el.offsetWidth
    })
  })

  /** Library rows: queue the other library results. */
  function playTrack(track: Track) {
    audioState.playTrack(track, filteredTracks)
  }

  /**
   * YouTube rows: queue the OTHER YouTube results, not the library list.
   * Passing `filteredTracks` meant the played stream was not even a member of
   * its own queue, so next/previous walked unrelated local tracks.
   */
  /** Video id whose mix is being fetched, so only that row shows a spinner. */
  let mixLoadingId = $state('')

  /**
   * Play a YouTube result the way YouTube does: the clicked track, then
   * YouTube's own Mix for it.
   *
   * This used to queue the other search hits, which made "play" mean "play
   * this song eight times" — a search for one title returns one row per
   * upload, not per recording, and the metadata dedup can only merge uploads
   * whose durations land within eight seconds of each other. An official
   * video and a lyrics re-upload of the same master routinely differ by more,
   * so they survived as separate entries and played back to back.
   *
   * The mix is fetched up front rather than when the queue runs dry, so the
   * up-next list is visible and reorderable and there is no silent gap while
   * yt-dlp resolves the next track.
   */
  async function playYoutubeResult(result: any) {
    mixLoadingId = result.video_id
    try {
      const mix = (await call('youtube_mix', { videoId: result.video_id })) as any[]
      const tracks = mix.map(mapRustTrack).filter((t) => t.id !== result.id)
      audioState.playTrack(result, [result, ...tracks])
    } catch (e) {
      // Offline, or yt-dlp unavailable. Play the clicked track on its own
      // rather than refusing to play anything at all.
      toasts.error(`Không tải được Mix, chỉ phát bài này: ${e}`)
      audioState.playTrack(result, [result])
    } finally {
      mixLoadingId = ''
    }
  }

  /**
   * `insert_stream_track` deserializes into Rust's `StreamTrack`
   * ({video_id, title, artist, duration: u32, thumbnail_url}). YouTube results
   * are mapped `Track`s whose `duration` is a "m:ss" string and which carry no
   * `thumbnail_url`, so passing one straight through always failed to
   * deserialize and adding a stream silently errored.
   */
  function toStreamTrack(result: any) {
    const videoId =
      result?.video_id ??
      (typeof result?.file_path === 'string' && result.file_path.startsWith('yt:')
        ? result.file_path.slice(3)
        : '')
    return {
      video_id: videoId,
      title: result?.title ?? '',
      artist: result?.artist ?? '',
      duration:
        typeof result?.duration === 'number'
          ? Math.max(0, Math.round(result.duration))
          : parseDurationString(result?.duration ?? '0:00'),
      thumbnail_url: result?.rawCoverUrl ?? result?.cover ?? '',
    }
  }

  async function downloadYoutubeResult(result: any) {
    try {
      await call('download_youtube', {
        url: `https://www.youtube.com/watch?v=${result.video_id}`,
        agentModel: '',
        apiKey: '',
        apiBaseUrl: null,
        isPlaylist: false,
        playlistLimit: null,
        targetPlaylist: null,
        audioQuality: getDownloadQuality(),
        autoFixMetadata: getAutoFixMetadata(),
      })
    } catch (e) {
      console.error('Download failed:', e)
      youtubeError = String(e)
    }
  }

  async function addStreamToPlaylist(result: any) {
    try {
      await call('insert_stream_track', { track: toStreamTrack(result) })
      window.dispatchEvent(new CustomEvent('reloadTracks'))
      addedStreams[result.video_id] = true
      setTimeout(() => {
        addedStreams[result.video_id] = false
      }, 2000)
    } catch (e) {
      console.error('Failed to add stream track:', e)
      youtubeError = String(e)
    }
  }

  async function openAddToPlaylist(e: Event, result: any) {
    e.stopPropagation()
    playlistModalStream = result
    try {
      availablePlaylists = await call('get_playlists')
      showPlaylistModal = true
    } catch (err) {
      console.error('Failed to load playlists', err)
    }
  }

  async function addStreamToSpecificPlaylist(playlistId: string) {
    if (!playlistModalStream) return
    try {
      const trackId = (await call('insert_stream_track', {
        track: toStreamTrack(playlistModalStream),
      })) as string
      await call('add_track_to_playlist', { playlistId, trackId })
      window.dispatchEvent(new CustomEvent('reloadTracks'))
      showPlaylistModal = false
      addedStreams[playlistModalStream.video_id] = true
      setTimeout(() => {
        addedStreams[playlistModalStream.video_id] = false
      }, 2000)
    } catch (err) {
      toasts.error(`Không thêm được vào playlist: ${err}`)
    }
  }

  async function searchByGenre(genre: string) {
    searchState.activeGenre = genre
    searchState.searchQuery = genre
    youtubeResults = []
    youtubeError = null
    isSearching = true
    searchError = null
    try {
      const raw = (await call('get_tracks_by_genre', { genre })) as any[]
      filteredTracks = raw.map(mapRustTrack)
    } catch (err) {
      searchError = String(err)
    } finally {
      isSearching = false
    }
  }

  async function loadGenres() {
    try {
      dbGenres = (await call('get_genres')) as string[]
    } catch (e) {
      console.error('Failed to load genres:', e)
    }
  }

  onMount(() => {
    loadGenres()
    const unlisten = subscribe('metadata_fixed', () => {
      loadGenres()
    })
    return () => {
      unlisten.then((f) => f?.()).catch(() => {})
    }
  })

  function stringToGradient(str: string): string {
    let hash = 0
    for (let i = 0; i < str.length; i++) {
      hash = str.charCodeAt(i) + ((hash << 5) - hash)
    }
    const h1 = Math.abs(hash) % 360
    const h2 = (h1 + 60) % 360 // 60 degrees shift for a nice gradient
    return `linear-gradient(135deg, hsl(${h1}, 80%, 55%), hsl(${h2}, 85%, 50%))`
  }

  // Effect to debounce search input and call the Rust backend
  $effect(() => {
    const query = search.trim()

    if (!query) {
      filteredTracks = []
      youtubeResults = []
      isSearching = false
      isSearchingYoutube = false
      searchError = null
      youtubeError = null
      searchState.activeGenre = ''
      clearTimeout(searchTimeout)
      return
    }

    // Skip if this search was triggered by a genre card click
    if (activeGenre && query === activeGenre) return

    searchState.activeGenre = ''
    isSearching = true
    isSearchingYoutube = searchSource !== 'library'
    searchError = null
    youtubeError = null

    clearTimeout(searchTimeout)
    searchTimeout = setTimeout(async () => {
      try {
        const result = (await call('global_search', { query, source: searchSource })) as {
          library_tracks: any[]
          youtube_tracks: any[]
        }
        filteredTracks = result.library_tracks.map(mapRustTrack)
        youtubeResults = result.youtube_tracks.map(mapRustTrack)
      } catch (err) {
        const message = String(err)
        if (searchSource === 'youtube') {
          youtubeError = message
        } else if (searchSource === 'library') {
          searchError = message
        } else {
          // 'both': try to separate library and YouTube errors. The backend returns
          // the YouTube error as a string when yt-dlp fails; library errors are rare.
          if (message.toLowerCase().includes('youtube')) {
            youtubeError = message
          } else {
            searchError = message
          }
        }
        console.error('Search failed:', err)
      } finally {
        isSearching = false
        isSearchingYoutube = false
      }
    }, 300) // 300ms debounce
  })
</script>

<main
  class="main-view"
  style="--title-width: {columnState.titleWidth}fr; --album-width: {columnState.albumWidth}fr;"
>
  <header class="header">
    <div class="header-titles">
      <h1 class="text-gradient">Search</h1>
      <span class="track-count">
        {#if search.trim().length > 0}
          {#if isSearching || isSearchingYoutube}
            Searching...
          {:else}
            {filteredTracks.length.toLocaleString()} library result{filteredTracks.length === 1
              ? ''
              : 's'}
            {#if youtubeResults.length > 0}
              • {youtubeResults.length} YouTube result{youtubeResults.length === 1 ? '' : 's'}
            {/if}
          {/if}
        {:else}
          Find your favorite tracks
        {/if}
      </span>
    </div>

    <div class="search">
      <span class="search-icon" aria-hidden="true"><Search size="16" /></span>
      <input
        type="search"
        value={searchState.searchQuery}
        oninput={(e) => (searchState.searchQuery = e.currentTarget.value)}
        placeholder={searchSource === 'youtube'
          ? 'Search YouTube...'
          : 'What do you want to listen to?'}
        aria-label="Search"
      />
      {#if search}
        <button
          type="button"
          class="search-clear"
          aria-label="Clear search"
          onclick={() => (searchState.searchQuery = '')}
        >
          <X size="16" />
        </button>
      {/if}
    </div>

    <div class="source-tabs" role="tablist" aria-label="Search source">
      <button
        type="button"
        role="tab"
        class="source-tab"
        class:active={searchSource === 'library'}
        aria-selected={searchSource === 'library'}
        bind:this={libraryTabEl}
        onclick={() => (searchState.searchSource = 'library')}
      >
        <Disc3 size="14" />
        <span>Library</span>
      </button>
      <button
        type="button"
        role="tab"
        class="source-tab"
        class:active={searchSource === 'youtube'}
        aria-selected={searchSource === 'youtube'}
        bind:this={youtubeTabEl}
        onclick={() => (searchState.searchSource = 'youtube')}
      >
        <Video size="14" />
        <span>YouTube</span>
      </button>
      <button
        type="button"
        role="tab"
        class="source-tab"
        class:active={searchSource === 'both'}
        aria-selected={searchSource === 'both'}
        bind:this={bothTabEl}
        onclick={() => (searchState.searchSource = 'both')}
      >
        <Layers size="14" />
        <span>Both</span>
      </button>
      <span
        class="source-tab-indicator"
        style="transform: translateX({indicatorX}px); width: {indicatorW}px;"
        aria-hidden="true"
      ></span>
    </div>
  </header>

  {#if searchError}
    <div class="empty-state">
      <p style="color: var(--text-error);">Error: {searchError}</p>
    </div>
  {:else if search.trim().length === 0}
    <div class="browse-section">
      <h2>Browse All</h2>
      <div class="category-grid">
        {#each dbGenres as genre}
          <div
            class="category-card"
            style="background: {stringToGradient(genre)};"
            onclick={() => {
              if (searchState.activeGenre === genre) {
                searchState.activeGenre = ''
                searchState.searchQuery = ''
              } else {
                searchByGenre(genre)
              }
            }}
            role="button"
            tabindex="0"
            onkeydown={(e) => e.key === 'Enter' && searchByGenre(genre)}
          >
            <h3>{genre}</h3>
          </div>
        {/each}
        {#if dbGenres.length === 0}
          <p style="color: var(--text-secondary); font-size: 14px;">
            No genres found. Add some music or let AI fix your metadata!
          </p>
        {/if}
      </div>
    </div>
  {:else}
    {#if filteredTracks.length > 0}
      <section class="track-table" aria-label="Library results">
        <div class="track-row track-head">
          <span class="col-index">#</span>
          <span class="col-title">
            Title
            <div class="resizer" use:resizer role="separator" aria-orientation="vertical"></div>
          </span>
          <span class="col-album">Album</span>
          <span class="col-duration">Duration</span>
        </div>

        <div class="track-rows">
          <VirtualList items={filteredTracks} itemHeight={58} overscan={8}>
            {#snippet row(track, index)}
              <div
                role="button"
                tabindex="0"
                class="track-row hover-lift press"
                class:playing={audioState.currentTrack?.id === track.id}
                aria-label="Play {track.title} by {track.artist}"
                onclick={() => playTrack(track)}
                onkeydown={(e) => e.key === 'Enter' && playTrack(track)}
              >
                <span class="col-index">
                  {#if audioState.currentTrack?.id === track.id && audioState.isPlaying}
                    <span class="equalizer" aria-hidden="true">
                      <span></span><span></span><span></span>
                    </span>
                  {:else}
                    <span class="row-number">{index + 1}</span>
                    <span class="play-icon" aria-hidden="true"
                      ><Play size="12" fill="currentColor" /></span
                    >
                  {/if}
                </span>
                <span class="col-title">
                  <MarqueeText className="track-title" text={track.title} hoverOnly={true} />
                  <span class="track-artist">{track.artist}</span>
                </span>
                <MarqueeText className="col-album" text={track.album} hoverOnly={true} />
                <span class="col-duration">{track.duration}</span>
              </div>
            {/snippet}
          </VirtualList>
        </div>
      </section>
    {/if}

    {#if youtubeError}
      <div class="empty-state">
        <p style="color: var(--text-error);">YouTube error: {youtubeError}</p>
        <p class="empty-hint">Check that yt-dlp is installed and reachable from PATH.</p>
      </div>
    {:else if youtubeResults.length > 0}
      <section class="youtube-section" aria-label="YouTube results">
        <h2 class="youtube-heading"><Video size="18" /> YouTube Results</h2>
        <div class="youtube-grid">
          {#each youtubeResults as result, index}
            <div class="youtube-card hover-lift press">
              <img src={result.cover} alt={result.title} class="youtube-thumb" />
              <div class="youtube-info">
                <div class="youtube-title" title={result.title}>{result.title}</div>
                <div class="youtube-meta">
                  {result.artist} • {result.duration}
                </div>
                <div class="youtube-actions">
                  <!-- One button, because Play now *is* the mix: a separate
                       "Mix" control would have done exactly the same thing. -->
                  <button
                    class="yt-action primary"
                    onclick={() => playYoutubeResult(result)}
                    disabled={mixLoadingId === result.video_id}
                    aria-label="Play {result.title} and continue with its YouTube mix"
                  >
                    {#if mixLoadingId === result.video_id}
                      <Radio size="14" /> Đang tải…
                    {:else}
                      <Play size="14" fill="currentColor" /> Play
                    {/if}
                  </button>
                  <button
                    class="yt-action"
                    onclick={() => addStreamToPlaylist(result)}
                    aria-label="Add {result.title} to library"
                  >
                    {#if addedStreams[result.video_id]}
                      <Check size="14" /> Added
                    {:else}
                      <Plus size="14" /> Library
                    {/if}
                  </button>
                  <button
                    class="yt-action"
                    onclick={(e) => openAddToPlaylist(e, result)}
                    aria-label="Add {result.title} to playlist"
                  >
                    <ListPlus size="14" /> Playlist
                  </button>
                  <button
                    class="yt-action"
                    onclick={() => downloadYoutubeResult(result)}
                    aria-label="Download {result.title}"
                  >
                    <Download size="14" /> Download
                  </button>
                </div>
              </div>
            </div>
          {/each}
        </div>
      </section>
    {/if}

    {#if filteredTracks.length === 0 && youtubeResults.length === 0 && !youtubeError && !isSearching && !isSearchingYoutube}
      <div class="empty-state">
        <p>No results found.</p>
        <p class="empty-hint">Try a different search term or switch to YouTube.</p>
      </div>
    {/if}
  {/if}
</main>

{#if showPlaylistModal}
  <div
    class="modal-backdrop"
    onclick={() => (showPlaylistModal = false)}
    onkeydown={(e) => {
      if (e.key === 'Enter' || e.key === ' ') showPlaylistModal = false
    }}
    role="button"
    tabindex="-1"
    aria-label="Close modal"
  >
    <div
      class="modal glass"
      onclick={(e) => e.stopPropagation()}
      onkeydown={(e) => e.stopPropagation()}
      role="dialog"
      aria-modal="true"
      tabindex="-1"
    >
      <h2>Add to Playlist</h2>
      <p class="modal-subtitle">Select a playlist to add "{playlistModalStream?.title}" to.</p>
      <div class="playlist-list">
        {#each availablePlaylists as pl}
          <button
            class="playlist-item hover-lift press"
            onclick={() => addStreamToSpecificPlaylist(pl.id)}
          >
            <ListPlus size="16" />
            <span>{pl.name}</span>
          </button>
        {/each}
        {#if availablePlaylists.length === 0}
          <p class="empty-hint">No playlists available. Create one first from the sidebar.</p>
        {/if}
      </div>
      <div class="modal-actions">
        <button type="button" class="btn-cancel" onclick={() => (showPlaylistModal = false)}
          >Cancel</button
        >
      </div>
    </div>
  </div>
{/if}

<style>
  .modal-backdrop {
    position: fixed;
    top: 0;
    left: 0;
    right: 0;
    bottom: 0;
    background: rgba(0, 0, 0, 0.5);
    z-index: 1000;
    display: flex;
    align-items: center;
    justify-content: center;
  }

  .modal {
    width: 400px;
    padding: 24px;
    border-radius: 16px;
    display: flex;
    flex-direction: column;
    gap: 16px;
  }

  .modal h2 {
    margin: 0;
    font-size: 20px;
    color: var(--text-h);
  }

  .modal-subtitle {
    margin: 0;
    font-size: 13px;
    color: var(--text-muted);
  }

  .modal-actions {
    display: flex;
    justify-content: flex-end;
    gap: 12px;
    margin-top: 12px;
  }

  .btn-cancel {
    background: transparent;
    border: none;
    color: var(--text-secondary);
    padding: 8px 16px;
    cursor: pointer;
    border-radius: 8px;
  }

  .btn-cancel:hover {
    background: var(--glass-hover);
  }

  .playlist-list {
    display: flex;
    flex-direction: column;
    gap: 8px;
    max-height: 250px;
    overflow-y: auto;
    margin: 12px 0;
    padding-right: 4px;
  }

  .playlist-item {
    display: flex;
    align-items: center;
    gap: 12px;
    background: var(--glass-hover);
    border: 1px solid var(--glass-border);
    color: var(--text-h);
    padding: 12px 16px;
    border-radius: 8px;
    font-size: 14px;
    cursor: pointer;
    text-align: left;
  }

  .playlist-item:hover {
    background: var(--accent-soft);
    border-color: var(--accent-border);
  }

  .main-view {
    display: flex;
    flex-direction: column;
    flex: 1 1 auto;
    min-width: 0;
    height: 100%;
    padding: 24px 32px;
    overflow: hidden;
    box-sizing: border-box;
  }

  .header {
    display: flex;
    align-items: flex-end;
    justify-content: space-between;
    gap: 16px;
    flex-wrap: wrap;
    margin-bottom: 24px;
  }

  .header-titles {
    display: flex;
    flex-direction: column;
    gap: 6px;
    min-width: 0;
  }

  .header h1 {
    margin: 0;
    font-size: 34px;
    letter-spacing: -0.04em;
    color: var(--text-h);
  }

  .track-count {
    font-size: 13px;
    color: var(--text-secondary);
    font-weight: 500;
  }

  .search {
    position: relative;
    display: flex;
    align-items: center;
    width: 100%;
    max-width: 440px;
  }

  .search input {
    width: 100%;
    padding: 12px 44px 12px 42px;
    border: 1px solid var(--glass-border);
    border-radius: 999px;
    background: var(--glass-surface);
    color: var(--text-h);
    font: inherit;
    font-size: 15px;
    outline: none;
    transition:
      border-color 0.2s ease,
      box-shadow 0.2s ease,
      background 0.2s ease;
  }

  .search input:focus {
    border-color: var(--accent-border);
    background: var(--glass-hover);
    box-shadow: 0 0 0 3px var(--accent-soft);
  }

  .search input[type='search']::-webkit-search-cancel-button {
    -webkit-appearance: none;
    appearance: none;
  }

  .search-icon {
    position: absolute;
    left: 16px;
    display: inline-flex;
    align-items: center;
    justify-content: center;
    color: var(--text-muted);
    pointer-events: none;
  }

  .search-clear {
    position: absolute;
    right: 6px;
    width: 24px;
    height: 24px;
    border: none;
    border-radius: 50%;
    background: var(--glass-hover);
    color: var(--text-secondary);
    font-size: 12px;
    cursor: pointer;
    display: inline-flex;
    align-items: center;
    justify-content: center;
    transition:
      background 0.2s ease,
      color 0.2s ease;
  }

  .search-clear:hover {
    background: var(--accent-soft);
    color: var(--text-h);
  }

  .track-table {
    display: flex;
    flex-direction: column;
    flex: 1;
    min-width: 0;
    border: 1px solid var(--glass-border);
    border-radius: 16px;
    background: var(--glass-raised);
    overflow: hidden;
  }

  .track-head {
    border-bottom: 1px solid var(--glass-border);
    border-radius: 0;
    padding: 14px 20px;
    color: var(--text-muted);
    font-size: 12px;
    font-weight: 600;
    letter-spacing: 0.08em;
    text-transform: uppercase;
    cursor: default;
    background: transparent;
  }

  .track-rows {
    display: flex;
    flex-direction: column;
    flex: 1 1 auto;
    min-height: 0;
    position: relative;
  }

  .track-row {
    display: grid;
    grid-template-columns: 48px minmax(100px, var(--title-width)) minmax(100px, var(--album-width)) 80px;
    align-items: center;
    gap: 16px;
    width: 100%;
    height: 58px;
    padding: 0 20px;
    border: 1px solid transparent;
    border-radius: 10px;
    background: transparent;
    color: var(--text);
    font: inherit;
    font-size: 14px;
    text-align: left;
    cursor: pointer;
    box-sizing: border-box;
    transition:
      background 0.2s ease,
      border-color 0.2s ease,
      transform 0.15s ease;
    will-change: transform;
  }

  .track-row:hover:not(.track-head) {
    background: var(--glass-hover);
    border-color: var(--glass-border);
  }

  .track-row.playing {
    background: var(--accent-soft);
    border-color: var(--accent-border);
    color: var(--accent);
  }

  .track-row.playing .track-artist {
    color: var(--accent);
    opacity: 0.85;
  }

  .col-title {
    display: flex;
    flex-direction: column;
    gap: 2px;
    min-width: 0;
    position: relative;
  }

  .resizer {
    position: absolute;
    right: -8px;
    top: 20%;
    bottom: 20%;
    width: 16px;
    cursor: col-resize;
    z-index: 10;
  }

  .resizer:hover::after,
  .resizer:global(.active)::after {
    content: '';
    position: absolute;
    left: 7px;
    top: 0;
    bottom: 0;
    width: 2px;
    background: var(--glass-border-strong);
    border-radius: 2px;
  }

  .resizer:global(.active)::after {
    background: var(--accent);
  }

  .col-album,
  .col-duration,
  .col-index {
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }

  .track-artist {
    font-size: 12px;
    color: var(--text-secondary);
    transition: color 0.2s ease;
  }

  .col-index {
    display: flex;
    align-items: center;
    justify-content: flex-end;
    text-align: right;
    color: var(--text-muted);
    position: relative;
  }

  .row-number {
    transition: opacity 0.15s ease;
  }

  .play-icon {
    position: absolute;
    right: 0;
    opacity: 0;
    color: var(--text-h);
    font-size: 12px;
    transition:
      opacity 0.15s ease,
      transform 0.2s ease;
  }

  .track-row:hover .row-number {
    opacity: 0;
  }

  .track-row:hover .play-icon {
    opacity: 1;
    transform: scale(1.2);
  }

  .track-row.playing .play-icon {
    color: var(--accent);
  }

  .equalizer {
    display: inline-flex;
    align-items: flex-end;
    gap: 2px;
    height: 14px;
  }

  .equalizer span {
    width: 3px;
    height: 100%;
    background: var(--accent);
    border-radius: 2px;
    animation: equalizer 0.8s ease-in-out infinite alternate;
  }

  .equalizer span:nth-child(2) {
    animation-delay: -0.25s;
  }

  .equalizer span:nth-child(3) {
    animation-delay: -0.5s;
  }

  .empty-state {
    display: flex;
    flex-direction: column;
    align-items: center;
    justify-content: center;
    height: 100%;
    min-height: 200px;
    color: var(--text-secondary);
    text-align: center;
    gap: 8px;
    animation: fadeIn 0.4s ease-out;
  }

  .empty-state p {
    margin: 0;
  }

  .empty-hint {
    font-size: 13px;
    color: var(--text-muted);
  }

  .browse-section {
    padding: 20px 0;
    display: flex;
    flex-direction: column;
    gap: 20px;
    height: 100%;
    overflow-y: auto;
  }

  .browse-section h2 {
    font-size: 24px;
    font-weight: 700;
    margin: 0 0 10px 0;
    color: var(--text-h);
  }

  .category-grid {
    display: grid;
    grid-template-columns: repeat(auto-fill, minmax(180px, 1fr));
    gap: 24px;
    padding-bottom: 40px;
  }

  .category-card {
    height: 180px;
    border-radius: 12px;
    padding: 16px;
    position: relative;
    overflow: hidden;
    cursor: pointer;
    transition:
      transform 0.2s ease,
      box-shadow 0.2s ease;
    box-shadow: var(--shadow-soft);
  }

  .category-card:hover {
    transform: scale(1.02);
    box-shadow: 0 8px 24px rgba(0, 0, 0, 0.3);
  }

  .category-card h3 {
    margin: 0;
    font-size: 20px;
    font-weight: 700;
    color: #fff;
    text-shadow: 0 2px 4px rgba(0, 0, 0, 0.3);
  }

  .source-tabs {
    position: relative;
    display: inline-flex;
    align-items: center;
    gap: 2px;
    padding: 4px;
    border: 1px solid var(--glass-border);
    border-radius: 999px;
    background: var(--glass-surface);
    backdrop-filter: var(--glass-blur) var(--glass-saturate);
    -webkit-backdrop-filter: var(--glass-blur) var(--glass-saturate);
    box-shadow: var(--shadow-soft);
    isolation: isolate;
  }

  .source-tab {
    position: relative;
    z-index: 1;
    display: inline-flex;
    align-items: center;
    gap: 6px;
    padding: 7px 14px;
    border: none;
    border-radius: 999px;
    background: transparent;
    color: var(--text-secondary);
    font: inherit;
    font-size: 13px;
    font-weight: 500;
    line-height: 1;
    cursor: pointer;
    transition:
      color 0.25s ease,
      transform 0.25s ease;
  }

  .source-tab:hover:not(.active) {
    color: var(--text-h);
  }

  .source-tab:active {
    transform: scale(0.96);
  }

  .source-tab.active {
    color: var(--text-h);
  }

  .source-tab-indicator {
    position: absolute;
    z-index: 0;
    top: 4px;
    bottom: 4px;
    left: 0;
    width: 0;
    border-radius: 999px;
    background: linear-gradient(
      135deg,
      rgba(var(--accent-rgb), 0.95),
      rgba(var(--accent-rgb), 0.7)
    );
    box-shadow:
      0 6px 18px var(--accent-glow),
      0 0 0 1px rgba(var(--accent-rgb), 0.45) inset;
    transition:
      transform 0.32s cubic-bezier(0.22, 1, 0.36, 1),
      width 0.32s cubic-bezier(0.22, 1, 0.36, 1),
      background 0.25s ease;
    will-change: transform, width;
    pointer-events: none;
  }

  .youtube-section {
    display: flex;
    flex-direction: column;
    gap: 16px;
    margin-top: 24px;
    flex: 1;
    min-height: 0;
  }

  .youtube-heading {
    display: inline-flex;
    align-items: center;
    gap: 8px;
    margin: 0;
    font-size: 18px;
    font-weight: 700;
    color: var(--text-h);
    flex-shrink: 0;
  }

  .youtube-grid {
    display: grid;
    grid-template-columns: repeat(auto-fill, minmax(240px, 1fr));
    gap: 16px;
    overflow-y: auto;
    padding-bottom: 24px;
  }

  .youtube-card {
    display: flex;
    flex-direction: column;
    gap: 12px;
    padding: 12px;
    border: 1px solid var(--glass-border);
    border-radius: 14px;
    background: var(--glass-raised);
    cursor: pointer;
  }

  .youtube-thumb {
    width: 100%;
    aspect-ratio: 16 / 9;
    object-fit: cover;
    border-radius: 10px;
    background: var(--glass-surface);
  }

  .youtube-info {
    display: flex;
    flex-direction: column;
    gap: 6px;
    min-width: 0;
  }

  .youtube-title {
    font-size: 14px;
    font-weight: 600;
    color: var(--text-h);
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }

  .youtube-meta {
    font-size: 12px;
    color: var(--text-secondary);
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }

  .youtube-actions {
    display: flex;
    flex-wrap: wrap;
    gap: 8px;
    margin-top: 6px;
  }

  .yt-action {
    display: inline-flex;
    align-items: center;
    gap: 6px;
    padding: 6px 10px;
    border: 1px solid var(--glass-border);
    border-radius: 8px;
    background: var(--glass-surface);
    color: var(--text-h);
    font: inherit;
    font-size: 12px;
    font-weight: 600;
    cursor: pointer;
    transition:
      background 0.2s ease,
      border-color 0.2s ease;
  }

  .yt-action:hover {
    background: var(--glass-hover);
    border-color: var(--accent-border);
  }

  .yt-action.primary {
    background: var(--accent);
    border-color: var(--accent);
    color: #fff;
  }

  .yt-action.primary:hover {
    background: var(--accent-hover);
    border-color: var(--accent-hover);
  }
</style>
