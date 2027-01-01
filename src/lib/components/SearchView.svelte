<script lang="ts">
  import { call, subscribe } from '../backend'
  import { portalToBody } from '../actions/portal'
  import { toasts } from '../toastState.svelte.ts';
  import { audioState, mapRustTrack, type Track } from '../audio.svelte.ts'
  import { createBrokenImageTracker } from '../brokenImages.svelte.ts'
  import { parseDurationSeconds } from '../trackNormalize'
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
    ListMusic,
    ChevronDown,
    ChevronUp,
    Radio,
  } from '@lucide/svelte'
  import { onMount, onDestroy } from 'svelte'
  import { searchState } from '../searchState.svelte.ts'
  import { authState } from '../authState.svelte'
  import { openContextMenu } from '../contextMenu.svelte.ts'
  import { getDownloadQuality, getAutoFixMetadata } from '../settingsState.svelte.ts'
  import { i18n } from '../i18n/index.svelte.ts'

  type SearchSource = 'library' | 'youtube' | 'both'

  let search = $derived(searchState.searchQuery)
  let searchSource = $derived(searchState.searchSource)
  let activeGenre = $derived(searchState.activeGenre)
  let filteredTracks: Track[] = $state([])
  let youtubeResults: any[] = $state([])
  let youtubeCollections: any[] = $state([])
  let collectionLoadingId = $state('')
  let expandedCollectionId = $state('')
  let expandedCollectionTracks: Record<string, Track[]> = $state({})
  let isLoadingMore = $state(false)
  let isSearching = $state(false)
  let isSearchingYoutube = $state(false)
  let searchError: string | null = $state(null)
  let youtubeError: string | null = $state(null)
  let dbGenres: string[] = $state([])
  let addedStreams = $state<Record<string, boolean>>({})
  const covers = createBrokenImageTracker()

  let showPlaylistModal = $state(false)
  let playlistModalStream: any = $state(null)
  let availablePlaylists: any[] = $state([])
  let isComposing = $state(false)

  let searchTimeout: ReturnType<typeof setTimeout> | null = null
  let searchReqSeq = 0
  let ytLimit = $state(20)
  let hasMoreYoutube = $state(false)
  const addedStreamTimers = new Map<string, ReturnType<typeof setTimeout>>()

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
    const syncIndicator = () => {
      if (!el) return
      indicatorX = el.offsetLeft
      indicatorW = el.offsetWidth
    }
    requestAnimationFrame(syncIndicator)
    if (typeof ResizeObserver !== 'undefined') {
      const ro = new ResizeObserver(syncIndicator)
      ro.observe(el)
      if (el.parentElement) ro.observe(el.parentElement)
      return () => ro.disconnect()
    }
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
  /** Play a single YouTube track immediately without waiting for Mix expansion. */
  function playYoutubeSingle(result: any) {
    audioState.playSingleYoutubeTrack(result)
  }

  /** Start a dynamic YouTube Radio Mix seeded from a single search result. */
  async function playYoutubeMixForResult(result: any) {
    mixLoadingId = result.video_id
    try {
      const mix = (await call('youtube_mix', { videoId: result.video_id })) as any[]
      const tracks = mix.map(mapRustTrack).filter((t) => t.id !== result.id)
      await audioState.startDynamicYoutubeMix(
        result.video_id,
        `Mix - ${result.title}`,
        [result, ...tracks],
      )
    } catch (e) {
      // Offline, or yt-dlp unavailable. Play the clicked track on its own
      // rather than refusing to play anything at all.
      toasts.error(i18n.t('search.mix_failed', { error: String(e) }))
      audioState.playSingleYoutubeTrack(result)
    } finally {
      mixLoadingId = ''
    }
  }

  async function fetchCollectionTracks(col: any): Promise<Track[]> {
    const cached = expandedCollectionTracks[col.id]
    if (cached && cached.length > 0) return cached
    const raw =
      col.kind === 'mix'
        ? ((await call('youtube_mix', { mixId: col.id, url: col.url, limit: 15 })) as any[])
        : ((await call('youtube_playlist', { playlistId: col.id, url: col.url, limit: 25 })) as any[])
    const mapped = raw.map(mapRustTrack)
    expandedCollectionTracks = { ...expandedCollectionTracks, [col.id]: mapped }
    return mapped
  }

  async function playYoutubeCollection(col: any) {
    collectionLoadingId = col.id
    try {
      if (col.kind === 'mix') {
        const tracks = await fetchCollectionTracks(col)
        await audioState.startDynamicYoutubeMix(col.seed_video_id || col.id, col.title, tracks)
      } else {
        const tracks = await fetchCollectionTracks(col)
        if (tracks.length > 0) {
          audioState.playStaticYoutubePlaylist(tracks, col.title)
        }
      }
    } catch (e) {
      const key = col.kind === 'mix' ? 'search.mix_failed' : 'search.playlist_failed'
      toasts.error(i18n.t(key, { error: String(e) }))
    } finally {
      collectionLoadingId = ''
    }
  }

  async function toggleCollectionPreview(col: any) {
    if (expandedCollectionId === col.id) {
      expandedCollectionId = ''
      return
    }
    collectionLoadingId = col.id
    try {
      await fetchCollectionTracks(col)
      expandedCollectionId = col.id
    } catch (e) {
      const key = col.kind === 'mix' ? 'search.mix_failed' : 'search.playlist_failed'
      toasts.error(i18n.t(key, { error: String(e) }))
    } finally {
      collectionLoadingId = ''
    }
  }

  async function saveCollectionAsPlaylist(col: any) {
    if (!authState.canWrite || col.kind !== 'playlist') return
    collectionLoadingId = col.id
    try {
      const tracks = await fetchCollectionTracks(col)
      if (tracks.length === 0) return
      const created = (await call('create_playlist', {
        name: col.title,
        description: col.url || col.channel || '',
        coverUrl: col.thumbnail_url || '',
      })) as { id: string }
      const trackIds: string[] = []
      for (const tr of tracks) {
        const tid = (await call('insert_stream_track', { track: toStreamTrack(tr) })) as string
        if (tid) trackIds.push(tid)
      }
      if (trackIds.length > 0) {
        await call('add_tracks_to_playlist', { playlistId: created.id, trackIds })
      }
      window.dispatchEvent(new CustomEvent('reloadTracks'))
      toasts.success(i18n.t('search.saved_playlist_toast', { title: col.title, count: trackIds.length }))
    } catch (e) {
      toasts.error(i18n.t('search.add_playlist_error', { error: String(e) }))
    } finally {
      collectionLoadingId = ''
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
      duration: parseDurationSeconds(result?.duration) ?? 0,
      thumbnail_url: result?.rawCoverUrl ?? result?.cover ?? '',
    }
  }

  async function downloadYoutubeResult(result: any) {
    if (!authState.canWrite) return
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
      toasts.error(String(e))
    }
  }

  async function addStreamToPlaylist(result: any) {
    if (!authState.canPlayback && !authState.isGuest) return
    try {
      await call('insert_stream_track', { track: toStreamTrack(result) })
      window.dispatchEvent(new CustomEvent('reloadTracks'))
      addedStreams[result.video_id] = true
      setTimeout(() => {
        addedStreams[result.video_id] = false
      }, 2000)
    } catch (e) {
      console.error('Failed to add stream track:', e)
      toasts.error(String(e))
    }
  }

  async function openAddToPlaylist(e: Event, result: any) {
    e.stopPropagation()
    if (!authState.canWrite) return
    playlistModalStream = result
    try {
      availablePlaylists = await call('get_playlists')
      showPlaylistModal = true
    } catch (err) {
      console.error('Failed to load playlists', err)
    }
  }

  async function addStreamToSpecificPlaylist(playlistId: string) {
    if (!playlistModalStream || !authState.canWrite) return
    try {
      const trackId = (await call('insert_stream_track', {
        track: toStreamTrack(playlistModalStream),
      })) as string
      await call('add_track_to_playlist', { playlistId, trackId })
      window.dispatchEvent(new CustomEvent('reloadTracks'))
      showPlaylistModal = false
      const vid = playlistModalStream.video_id
      addedStreams[vid] = true
      const prevTimer = addedStreamTimers.get(vid)
      if (prevTimer) clearTimeout(prevTimer)
      addedStreamTimers.set(
        vid,
        setTimeout(() => {
          addedStreams[vid] = false
          addedStreamTimers.delete(vid)
        }, 2000),
      )
    } catch (err) {
      toasts.error(i18n.t('search.add_playlist_error', { error: String(err) }))
    }
  }

  async function searchByGenre(genre: string) {
    const reqSeq = ++searchReqSeq
    if (searchTimeout) {
      clearTimeout(searchTimeout)
      searchTimeout = null
    }
    searchState.activeGenre = genre
    searchState.searchQuery = genre
    youtubeResults = []
    youtubeCollections = []
    expandedCollectionId = ''
    youtubeError = null
    isSearching = true
    searchError = null
    try {
      const raw = (await call('get_tracks_by_genre', { genre })) as any[]
      if (reqSeq !== searchReqSeq) return
      filteredTracks = raw.map(mapRustTrack)
    } catch (err) {
      if (reqSeq !== searchReqSeq) return
      searchError = String(err)
    } finally {
      if (reqSeq === searchReqSeq) {
        isSearching = false
      }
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
    let mounted = true
    let refreshTimer: ReturnType<typeof setTimeout> | null = null
    const runLibraryRefresh = async () => {
      await loadGenres()
      if (!mounted) return
      if (activeGenre) {
        await searchByGenre(activeGenre)
        return
      }
      const q = search.trim()
      if (q && searchSource !== 'youtube' && !isComposing) {
        const reqSeq = searchReqSeq
        try {
          const raw = (await call('search_tracks', { query: q })) as any[]
          if (!mounted || reqSeq !== searchReqSeq) return
          filteredTracks = raw.map(mapRustTrack)
        } catch (err) {
          console.error('Failed to refresh library search results:', err)
        }
      }
    }
    const scheduleLibraryRefresh = () => {
      if (refreshTimer) return
      refreshTimer = setTimeout(() => {
        refreshTimer = null
        if (mounted) void runLibraryRefresh()
      }, 100)
    }
    const refreshOpenPlaylists = async () => {
      if (!showPlaylistModal) return
      try {
        availablePlaylists = await call('get_playlists')
      } catch (err) {
        console.error('Failed to refresh playlists:', err)
      }
    }
    const track = (ev: string, fn: () => void) =>
      subscribe(ev, fn).then((u) => {
        if (!mounted) {
          try { u?.() } catch {}
          return undefined
        }
        return u
      })

    loadGenres()
    const unlisteners = [
      track('metadata_fixed', scheduleLibraryRefresh),
      track('library-updated', scheduleLibraryRefresh),
      track('audio-library-updated', scheduleLibraryRefresh),
      track('sse-resync', scheduleLibraryRefresh),
      track('playlists_changed', () => { void refreshOpenPlaylists() }),
      track('playlist-updated', () => { void refreshOpenPlaylists() }),
    ]
    return () => {
      mounted = false
      if (refreshTimer) {
        clearTimeout(refreshTimer)
        refreshTimer = null
      }
      for (const p of unlisteners) {
        p.then((f) => f?.()).catch(() => {})
      }
    }
  })

  onDestroy(() => {
    ++searchReqSeq
    if (searchTimeout) {
      clearTimeout(searchTimeout)
      searchTimeout = null
    }
    for (const timer of addedStreamTimers.values()) clearTimeout(timer)
    addedStreamTimers.clear()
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
    const currentSource = searchSource
    if (isComposing) return

    if (!query) {
      ++searchReqSeq
      filteredTracks = []
      youtubeResults = []
      youtubeCollections = []
      expandedCollectionId = ''
      ytLimit = 20
      hasMoreYoutube = false
      isSearching = false
      isSearchingYoutube = false
      searchError = null
      youtubeError = null
      searchState.activeGenre = ''
      if (searchTimeout) {
        clearTimeout(searchTimeout)
        searchTimeout = null
      }
      return
    }

    // Skip if this search was triggered by a genre card click
    if (activeGenre && query === activeGenre) return

    const reqSeq = ++searchReqSeq
    searchState.activeGenre = ''
    ytLimit = 20
    hasMoreYoutube = false
    isSearching = true
    isSearchingYoutube = currentSource !== 'library'
    searchError = null
    youtubeError = null

    if (searchTimeout) clearTimeout(searchTimeout)
    searchTimeout = setTimeout(async () => {
      searchTimeout = null
      try {
        const result = (await call('global_search', { query, source: currentSource, ytLimit: 20 })) as {
          library_tracks: any[]
          youtube_tracks: any[]
          youtube_collections?: any[]
        }
        if (reqSeq !== searchReqSeq) return
        filteredTracks = result.library_tracks.map(mapRustTrack)
        youtubeResults = result.youtube_tracks.map(mapRustTrack)
        youtubeCollections = Array.isArray(result.youtube_collections) ? result.youtube_collections : []
        hasMoreYoutube = currentSource !== 'library' && result.youtube_tracks.length >= 10
      } catch (err) {
        if (reqSeq !== searchReqSeq) return
        const message = String(err)
        if (currentSource === 'youtube') {
          youtubeError = message
        } else if (currentSource === 'library') {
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
        if (reqSeq === searchReqSeq) {
          isSearching = false
          isSearchingYoutube = false
        }
      }
    }, 300) // 300ms debounce
  })

  async function loadMoreYoutube() {
    const query = searchState.searchQuery?.trim()
    if (isLoadingMore || !query) return
    const reqSeq = searchReqSeq
    const nextLimit = Math.min(ytLimit + 20, 100)
    isLoadingMore = true
    try {
      const result = (await call('global_search', {
        query,
        source: 'youtube',
        ytLimit: nextLimit,
      })) as { library_tracks: any[]; youtube_tracks: any[]; youtube_collections?: any[] }
      if (reqSeq !== searchReqSeq) return
      ytLimit = nextLimit
      const newTracks = result.youtube_tracks.map(mapRustTrack)
      // Deduplicate by video_id
      const existing = new Set(youtubeResults.map((r: any) => r.video_id))
      const added = newTracks.filter((t: any) => !existing.has(t.video_id))
      youtubeResults = [...youtubeResults, ...added]
      if (Array.isArray(result.youtube_collections) && result.youtube_collections.length > 0) {
        const existingColIds = new Set(youtubeCollections.map((c: any) => c.id))
        const addedCols = result.youtube_collections.filter((c: any) => !existingColIds.has(c.id))
        if (addedCols.length > 0) {
          youtubeCollections = [...youtubeCollections, ...addedCols]
        }
      }
      hasMoreYoutube = added.length > 0 && nextLimit < 100
    } catch (e) {
      if (reqSeq !== searchReqSeq) return
      console.error('Load more YouTube failed:', e)
    } finally {
      if (reqSeq === searchReqSeq) {
        isLoadingMore = false
      }
    }
  }
</script>

<svelte:window
  onkeydown={(e) => {
    if (e.key === 'Escape' && showPlaylistModal) {
      showPlaylistModal = false
    }
  }}
/>

<main
  class="main-view"
  style="--title-width: {columnState.titleWidth}fr; --album-width: {columnState.albumWidth}fr;"
>
  <header class="header">
    <div class="header-titles">
      <h1>{i18n.t('search.title')}</h1>
      <span class="track-count">
        {#if search.trim().length > 0}
          {#if isSearching || isSearchingYoutube}
            {i18n.t('search.searching')}
          {:else}
            {i18n.t('search.library_result_count', { count: filteredTracks.length.toLocaleString() })}
            {#if youtubeResults.length > 0}
              • {i18n.t('search.youtube_result_count', { count: youtubeResults.length.toLocaleString() })}
            {/if}
          {/if}
        {:else}
          {i18n.t('search.subtitle')}
        {/if}
      </span>
    </div>

    <div class="search">
      <span class="search-icon" aria-hidden="true"><Search size="16" /></span>
      <input
        type="search"
        value={searchState.searchQuery}
        oncompositionstart={() => {
          isComposing = true
        }}
        oncompositionend={(e) => {
          isComposing = false
          searchState.searchQuery = e.currentTarget.value
        }}
        oninput={(e) => (searchState.searchQuery = e.currentTarget.value)}
        placeholder={searchSource === 'youtube'
          ? i18n.t('search.placeholder_yt_url')
          : i18n.t('search.placeholder_listen')}
        aria-label={i18n.t('search.title')}
      />
      {#if search}
        <button
          type="button"
          class="search-clear"
          aria-label={i18n.t('main.clear_search')}
          onclick={() => (searchState.searchQuery = '')}
        >
          <X size="16" />
        </button>
      {/if}
    </div>

    <div class="source-tabs" role="tablist" aria-label={i18n.t('search.source_label')}>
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
        <span>{i18n.t('search.source_library')}</span>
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
        <span>{i18n.t('search.source_youtube')}</span>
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
        <span>{i18n.t('search.source_both')}</span>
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
      <p style="color: var(--text-error);">{i18n.t('search.error_prefix', { error: searchError })}</p>
    </div>
  {:else if search.trim().length === 0}
    <div class="browse-section">
      <h2>{i18n.t('search.browse_all')}</h2>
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
            onkeydown={(e) => {
              if (e.target !== e.currentTarget) return
              if (e.key === 'Enter' || e.key === ' ') {
                e.preventDefault()
                e.stopPropagation()
                if (searchState.activeGenre === genre) {
                  searchState.activeGenre = ''
                  searchState.searchQuery = ''
                } else {
                  searchByGenre(genre)
                }
              }
            }}
          >
            <h3>{genre}</h3>
          </div>
        {/each}
        {#if dbGenres.length === 0}
          <p style="color: var(--text-secondary); font-size: 14px;">
            {i18n.t('search.no_genres')}
          </p>
        {/if}
      </div>
    </div>
  {:else}
    {#if filteredTracks.length > 0}
      <section class="track-table" aria-label={i18n.t('search.library_results')}>
        <div class="track-row track-head">
          <span class="col-index">#</span>
          <span class="col-title">
            {i18n.t('favorites.col_title')}
            <div class="resizer" use:resizer role="separator" aria-orientation="vertical"></div>
          </span>
          <span class="col-album">{i18n.t('favorites.col_album')}</span>
          <span class="col-duration">{i18n.t('favorites.col_duration')}</span>
        </div>

        <div class="track-rows">
          <VirtualList items={filteredTracks} itemHeight={58} overscan={8}>
            {#snippet row(track, index)}
              <div
                role="button"
                tabindex="0"
                class="track-row hover-lift press"
                class:playing={audioState.currentTrack?.id === track.id}
                aria-label={i18n.t('search.play_track_aria', { title: track.title, artist: track.artist })}
                onclick={() => playTrack(track)}
                onkeydown={(e) => {
                  if (e.target !== e.currentTarget) return
                  if (e.key === 'Enter' || e.key === ' ') {
                    e.preventDefault()
                    e.stopPropagation()
                    playTrack(track)
                  }
                }}
                oncontextmenu={(e) => openContextMenu(e, track)}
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
                <span class="col-album">
                  <MarqueeText text={track.album} hoverOnly={true} />
                </span>
                <span class="col-duration">{track.duration}</span>
              </div>
            {/snippet}
          </VirtualList>
        </div>
      </section>
    {/if}

    {#if youtubeCollections.length > 0}
      <section class="youtube-section" aria-label={i18n.t('search.collections_heading')}>
        <h2 class="youtube-heading"><ListMusic size="18" /> {i18n.t('search.collections_heading')}</h2>
        <div class="youtube-collections-grid">
          {#each youtubeCollections as col (col.id)}
            <div class="yt-collection-card">
              <div class="yt-collection-top">
                {#if covers.usable(col.thumbnail_url)}
                  <img
                    src={covers.usable(col.thumbnail_url)}
                    alt={col.title}
                    class="yt-collection-thumb"
                    loading="lazy"
                    decoding="async"
                    onerror={covers.handleError}
                  />
                {:else}
                  <div class="yt-collection-thumb youtube-thumb-placeholder" aria-hidden="true">
                    {#if col.kind === 'mix'}
                      <Radio size="22" aria-hidden="true" />
                    {:else}
                      <ListMusic size="22" aria-hidden="true" />
                    {/if}
                  </div>
                {/if}
                <div class="yt-collection-info">
                  <span class="yt-kind-badge" class:is-mix={col.kind === 'mix'}>
                    {#if col.kind === 'mix'}
                      <Radio size="11" aria-hidden="true" /> {i18n.t('search.badge_mix')}
                    {:else}
                      <ListMusic size="11" aria-hidden="true" /> {i18n.t('search.badge_playlist')}
                    {/if}
                  </span>
                  <div class="youtube-title" title={col.title}>{col.title}</div>
                  <div class="youtube-meta">
                    {col.channel || 'YouTube'}{#if col.track_count} • {col.track_count}{/if}
                  </div>
                </div>
              </div>
              <div class="youtube-actions">
                <button
                  type="button"
                  class="yt-action primary"
                  disabled={collectionLoadingId === col.id}
                  onclick={() => playYoutubeCollection(col)}
                  aria-label={col.kind === 'mix'
                    ? i18n.t('search.start_mix_aria', { title: col.title })
                    : i18n.t('search.play_playlist_aria', { title: col.title })}
                >
                  {#if collectionLoadingId === col.id}
                    <Radio size="14" /> {i18n.t('search.loading_mix')}
                  {:else if col.kind === 'mix'}
                    <Radio size="14" /> {i18n.t('search.start_mix')}
                  {:else}
                    <Play size="14" fill="currentColor" /> {i18n.t('search.play_playlist')}
                  {/if}
                </button>
                <button
                  type="button"
                  class="yt-action"
                  disabled={collectionLoadingId === col.id}
                  onclick={() => toggleCollectionPreview(col)}
                >
                  {#if expandedCollectionId === col.id}
                    <ChevronUp size="14" /> {i18n.t('search.hide_tracks')}
                  {:else}
                    <ChevronDown size="14" /> {i18n.t('search.preview_tracks')}
                  {/if}
                </button>
                {#if authState.canWrite && col.kind === 'playlist'}
                  <button
                    type="button"
                    class="yt-action"
                    disabled={collectionLoadingId === col.id}
                    onclick={() => saveCollectionAsPlaylist(col)}
                  >
                    <ListPlus size="14" /> {i18n.t('search.save_playlist')}
                  </button>
                {/if}
              </div>
              {#if expandedCollectionId === col.id && (expandedCollectionTracks[col.id]?.length ?? 0) > 0}
                <div class="yt-preview-list">
                  {#each expandedCollectionTracks[col.id] as item, idx (item.id)}
                    <button
                      type="button"
                      class="yt-preview-row"
                      onclick={() =>
                        col.kind === 'mix'
                          ? audioState.startDynamicYoutubeMix(col.seed_video_id || col.id, col.title, expandedCollectionTracks[col.id].slice(idx))
                          : audioState.playStaticYoutubePlaylist(expandedCollectionTracks[col.id].slice(idx), col.title)}
                    >
                      <span class="yt-preview-idx">{idx + 1}</span>
                      <span class="yt-preview-title">{item.title}</span>
                      <span class="yt-preview-dur">{item.duration}</span>
                    </button>
                  {/each}
                </div>
              {/if}
            </div>
          {/each}
        </div>
      </section>
    {/if}

    {#if youtubeError}
      <div class="empty-state">
        <p style="color: var(--text-error);">{i18n.t('search.youtube_error', { error: youtubeError })}</p>
        <p class="empty-hint">{i18n.t('search.ytdlp_hint')}</p>
      </div>
    {:else if youtubeResults.length > 0}
      <section class="youtube-section" aria-label={i18n.t('search.youtube_results')}>
        <h2 class="youtube-heading"><Video size="18" /> {i18n.t('search.youtube_results')}</h2>
        <div class="youtube-grid">
          {#each youtubeResults as result}
            <!-- svelte-ignore a11y_no_static_element_interactions -->
            <div
              class="youtube-card hover-lift press"
              oncontextmenu={(e) => openContextMenu(e, result)}
            >
              {#if covers.usable(result.cover)}
                <img
                  src={covers.usable(result.cover)}
                  alt={result.title}
                  class="youtube-thumb"
                  loading="lazy"
                  decoding="async"
                  onerror={covers.handleError}
                />
              {:else}
                <div class="youtube-thumb youtube-thumb-placeholder" aria-hidden="true">
                  <Video size="32" aria-hidden="true" />
                </div>
              {/if}
              <div class="youtube-info">
                <div class="youtube-title" title={result.title}>{result.title}</div>
                <div class="youtube-meta">
                  {result.artist} • {result.duration}
                </div>
                <div class="youtube-actions">
                  <button
                    type="button"
                    class="yt-action primary"
                    onclick={() => playYoutubeSingle(result)}
                    aria-label={i18n.t('search.play_single_aria', { title: result.title })}
                  >
                    <Play size="14" fill="currentColor" /> {i18n.t('search.play')}
                  </button>
                  <button
                    type="button"
                    class="yt-action"
                    onclick={() => playYoutubeMixForResult(result)}
                    disabled={mixLoadingId === result.video_id}
                    aria-label={i18n.t('search.play_mix_aria', { title: result.title })}
                  >
                    <Radio size="14" />
                    {#if mixLoadingId === result.video_id}
                      {i18n.t('search.loading_mix')}
                    {:else}
                      {i18n.t('search.mix_btn')}
                    {/if}
                  </button>
                  {#if authState.canPlayback || authState.isGuest}
                    <button
                      type="button"
                      class="yt-action"
                      onclick={() => addStreamToPlaylist(result)}
                      aria-label={i18n.t('search.add_library_aria', { title: result.title })}
                    >
                      {#if addedStreams[result.video_id]}
                        <Check size="14" /> {i18n.t('search.added')}
                      {:else}
                        <Plus size="14" /> {i18n.t('search.library')}
                      {/if}
                    </button>
                  {/if}
                  {#if authState.canWrite}
                    <button
                      type="button"
                      class="yt-action"
                      onclick={(e) => openAddToPlaylist(e, result)}
                      aria-label={i18n.t('search.add_playlist_aria', { title: result.title })}
                    >
                      <ListPlus size="14" /> {i18n.t('search.playlist')}
                    </button>
                    <button
                      type="button"
                      class="yt-action"
                      onclick={() => downloadYoutubeResult(result)}
                      aria-label={i18n.t('search.download_aria', { title: result.title })}
                    >
                      <Download size="14" /> {i18n.t('search.download')}
                    </button>
                  {/if}
                </div>
              </div>
            </div>
          {/each}
        </div>
        {#if youtubeResults.length > 0 && hasMoreYoutube && !isSearchingYoutube}
          <div class="load-more-row">
            <button
              type="button"
              class="btn-load-more"
              disabled={isLoadingMore}
              onclick={loadMoreYoutube}
            >
              {#if isLoadingMore}
                <span class="spinner-sm" aria-hidden="true"></span>
              {/if}
              {i18n.t('search.load_more_youtube')}
            </button>
          </div>
        {/if}
      </section>
    {/if}

    {#if filteredTracks.length === 0 && youtubeResults.length === 0 && youtubeCollections.length === 0 && !youtubeError && !isSearching && !isSearchingYoutube}
      <div class="empty-state">
        <p>{i18n.t('search.no_results')}</p>
        <p class="empty-hint">{i18n.t('search.no_results_hint')}</p>
      </div>
    {/if}
  {/if}
</main>

{#if showPlaylistModal}
  <div
    use:portalToBody
    class="modal-backdrop"
    onclick={() => (showPlaylistModal = false)}
    onkeydown={(e) => {
      if (e.key === 'Escape' || e.key === 'Enter' || e.key === ' ') showPlaylistModal = false
    }}
    role="button"
    tabindex="-1"
    aria-label={i18n.t('common.close')}
  >
    <div
      class="modal glass"
      onclick={(e) => e.stopPropagation()}
      onkeydown={(e) => {
        if (e.key === 'Escape') showPlaylistModal = false
        e.stopPropagation()
      }}
      role="dialog"
      aria-modal="true"
      aria-labelledby="search-playlist-modal-title"
      tabindex="-1"
    >
      <div class="modal-head">
        <h2 id="search-playlist-modal-title">{i18n.t('main.add_to_playlist')}</h2>
        <button
          type="button"
          class="icon-btn small ghost"
          onclick={() => (showPlaylistModal = false)}
          aria-label={i18n.t('common.close')}
        >
          <X size={16} aria-hidden="true" />
        </button>
      </div>
      <p class="modal-subtitle">{i18n.t('main.add_playlist_desc', { title: playlistModalStream?.title })}</p>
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
          <p class="empty-hint">{i18n.t('main.no_playlists')}</p>
        {/if}
      </div>
      <div class="modal-actions">
        <button type="button" class="btn-secondary" onclick={() => (showPlaylistModal = false)}
          >{i18n.t('common.cancel')}</button
        >
      </div>
    </div>
  </div>
{/if}

<style>
  .modal-backdrop {
    position: fixed;
    inset: 0;
    background: rgba(5, 6, 9, 0.72);
    backdrop-filter: blur(8px);
    -webkit-backdrop-filter: blur(8px);
    z-index: 9500;
    display: flex;
    align-items: center;
    align-items: safe center;
    justify-content: center;
    padding: 20px;
    overflow-y: auto;
    overscroll-behavior: contain;
  }

  .modal {
    width: 420px;
    max-inline-size: 100%;
    max-height: min(88vh, 100%);
    max-block-size: min(88dvh, 100%);
    overflow-y: auto;
    overscroll-behavior: contain;
    padding: 24px;
    border-radius: 16px;
    background: var(--surface-modal);
    border: 1px solid var(--glass-border-strong);
    backdrop-filter: blur(24px) saturate(140%);
    -webkit-backdrop-filter: blur(24px) saturate(140%);
    box-shadow: 0 24px 64px rgba(0, 0, 0, 0.55);
    display: flex;
    flex-direction: column;
    gap: 14px;
  }

  .modal-head {
    margin-bottom: 0;
  }

  .modal h2 {
    margin: 0;
    font-size: 18px;
    font-weight: 700;
    color: var(--text-h);
  }

  .modal-subtitle {
    margin: 0;
    font-size: 13px;
    color: var(--text-secondary);
  }

  .modal-actions {
    display: flex;
    justify-content: flex-end;
    gap: 10px;
    margin-top: 8px;
  }

  .playlist-list {
    display: flex;
    flex-direction: column;
    gap: 8px;
    max-height: 250px;
    overflow-y: auto;
    margin: 8px 0;
    padding-right: 4px;
  }

  .playlist-item {
    display: flex;
    align-items: center;
    gap: 12px;
    background: rgba(255, 255, 255, 0.04);
    border: 1px solid var(--glass-border);
    color: var(--text-h);
    padding: 11px 14px;
    border-radius: 10px;
    font-size: 14px;
    font-weight: 500;
    cursor: pointer;
    text-align: left;
    transition:
      background 0.18s ease,
      border-color 0.18s ease;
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
    padding: 28px 32px;
    overflow: hidden;
    box-sizing: border-box;
  }

  .header {
    display: flex;
    align-items: center;
    align-items: safe center;
    justify-content: space-between;
    gap: 16px;
    flex-wrap: wrap;
    margin-bottom: 24px;
  }

  .header-titles {
    display: flex;
    flex-direction: column;
    gap: 4px;
    min-width: 0;
  }

  .header h1 {
    margin: 0;
    font-size: 30px;
    font-weight: 800;
    letter-spacing: -0.03em;
    line-height: 1.15;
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
    max-width: 400px;
  }

  .search input {
    width: 100%;
    height: 40px;
    padding: 0 38px 0 40px;
    border: 1px solid var(--glass-border-strong);
    border-radius: 999px;
    background: var(--surface-input);
    color: var(--text-h);
    font: inherit;
    font-size: 14px;
    outline: none;
    transition:
      border-color 0.2s ease,
      box-shadow 0.2s ease,
      background 0.2s ease;
  }

  .search input:focus {
    border-color: var(--accent);
    background: rgba(255, 255, 255, 0.07);
    box-shadow: 0 0 0 3px rgba(var(--accent-rgb), 0.16);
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
    grid-template-columns: 48px minmax(100px, var(--title-width)) minmax(100px, var(--album-width)) 104px;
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
    min-inline-size: 0;
    position: relative;
  }

  .track-row:not(.track-head) .col-title {
    overflow: hidden;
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

  .col-album {
    display: inline-flex;
    align-items: center;
    min-inline-size: 0;
    inline-size: 100%;
  }

  .col-duration {
    text-align: right;
    font-variant-numeric: tabular-nums;
  }

  .track-artist {
    display: block;
    min-inline-size: 0;
    white-space: nowrap;
    overflow: hidden;
    text-overflow: ellipsis;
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
    font-size: 20px;
    font-weight: 700;
    letter-spacing: -0.02em;
    margin: 0 0 8px 0;
    color: var(--text-h);
  }

  .category-grid {
    display: grid;
    grid-template-columns: repeat(auto-fill, minmax(min(100%, 154px), 1fr));
    gap: 18px;
    padding-bottom: 40px;
  }

  .category-card {
    height: 156px;
    border-radius: 14px;
    border: 1px solid rgba(255, 255, 255, 0.14);
    padding: 18px;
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
    color: #06130b;
    font-weight: 700;
  }

  .source-tab-indicator {
    position: absolute;
    z-index: 0;
    top: 4px;
    bottom: 4px;
    left: 0;
    width: 0;
    border-radius: 999px;
    background: var(--accent);
    box-shadow: 0 4px 14px var(--accent-glow);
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
    grid-template-columns: repeat(auto-fill, minmax(min(100%, 240px), 1fr));
    gap: 16px;
    overflow-y: auto;
    padding-bottom: 24px;
  }

  .load-more-row {
    display: flex;
    justify-content: center;
    padding: 8px 0 16px;
  }

  .btn-load-more {
    display: inline-flex;
    align-items: center;
    gap: 8px;
    padding: 9px 22px;
    border-radius: 20px;
    border: 1px solid var(--glass-border);
    background: var(--glass-raised);
    color: var(--text-secondary);
    font-size: 13px;
    font-weight: 500;
    cursor: pointer;
    transition: background 0.15s, color 0.15s;
  }

  .btn-load-more:hover:not(:disabled) {
    background: var(--glass-hover);
    color: var(--text-h);
  }

  .btn-load-more:disabled {
    opacity: 0.5;
    cursor: not-allowed;
  }

  .spinner-sm {
    display: inline-block;
    width: 12px;
    height: 12px;
    border: 2px solid var(--text-muted);
    border-top-color: var(--accent);
    border-radius: 50%;
    animation: spin 0.7s linear infinite;
  }

  @keyframes spin {
    to { transform: rotate(360deg); }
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

  .youtube-thumb-placeholder {
    display: flex;
    align-items: center;
    justify-content: center;
    color: var(--text-muted);
    background: linear-gradient(135deg, rgba(30, 215, 96, 0.12) 0%, rgba(255, 255, 255, 0.04) 100%);
    border: 1px solid var(--glass-border);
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
    padding: 6px 12px;
    border: 1px solid var(--glass-border-strong);
    border-radius: 999px;
    background: rgba(255, 255, 255, 0.05);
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
    color: #06130b;
    font-weight: 700;
  }

  .yt-action.primary:hover {
    background: var(--accent-bright);
    border-color: var(--accent-bright);
  }

  @container app-main (inline-size < 640px) {
    .main-view {
      padding: 18px 16px;
    }

    .header {
      gap: 12px;
      margin-bottom: 18px;
    }

    .header h1 {
      font-size: 24px;
    }

    .search {
      max-width: 100%;
    }

    .source-tabs {
      max-inline-size: 100%;
      overflow-x: auto;
    }

    .source-tab {
      padding: 7px 11px;
      font-size: 12.5px;
      white-space: nowrap;
    }

    .track-head {
      padding: 12px;
    }

    .track-row {
      grid-template-columns: 28px minmax(0, 1fr) auto;
      gap: 10px;
      padding: 0 12px;
    }

    .col-album,
    .resizer {
      display: none;
    }

    .category-grid {
      gap: 12px;
    }

    .category-card {
      height: 124px;
      padding: 14px;
    }

    .category-card h3 {
      font-size: 17px;
    }
  }

  @media (max-width: 720px) {
    .main-view {
      padding: 18px 16px;
    }

    .header {
      gap: 12px;
      margin-bottom: 18px;
    }

    .header h1 {
      font-size: 24px;
    }

    .search {
      max-width: 100%;
    }

    .source-tabs {
      max-inline-size: 100%;
      overflow-x: auto;
    }

    .source-tab {
      padding: 7px 11px;
      font-size: 12.5px;
      white-space: nowrap;
    }

    .track-head {
      padding: 12px;
    }

    .track-row {
      grid-template-columns: 28px minmax(0, 1fr) auto;
      gap: 10px;
      padding: 0 12px;
    }

    .col-album,
    .resizer {
      display: none;
    }

    .category-grid {
      gap: 12px;
    }

    .category-card {
      height: 124px;
      padding: 14px;
    }

    .category-card h3 {
      font-size: 17px;
    }

    .modal-backdrop {
      padding: 12px;
    }

    .modal {
      padding: 18px;
    }
  }

  .youtube-collections-grid {
    display: grid;
    grid-template-columns: repeat(auto-fill, minmax(290px, 1fr));
    gap: 14px;
    margin-bottom: 18px;
  }

  .yt-collection-card {
    display: flex;
    flex-direction: column;
    gap: 10px;
    padding: 12px;
    border-radius: 14px;
    background: var(--glass-raised);
    border: 1px solid var(--glass-border);
  }

  .yt-collection-top {
    display: flex;
    gap: 12px;
    align-items: center;
    min-width: 0;
  }

  .yt-collection-thumb {
    width: 68px;
    height: 68px;
    border-radius: 10px;
    object-fit: cover;
    flex-shrink: 0;
  }

  .yt-collection-info {
    display: flex;
    flex-direction: column;
    gap: 4px;
    min-width: 0;
    flex: 1;
  }

  .yt-kind-badge {
    display: inline-flex;
    align-items: center;
    gap: 4px;
    align-self: flex-start;
    padding: 2px 7px;
    border-radius: 999px;
    font-size: 10.5px;
    font-weight: 700;
    letter-spacing: 0.02em;
    color: var(--text-h);
    background: rgba(255, 255, 255, 0.1);
  }

  .yt-kind-badge.is-mix {
    color: var(--accent);
    background: rgba(30, 215, 96, 0.14);
  }

  .yt-preview-list {
    display: flex;
    flex-direction: column;
    gap: 4px;
    max-height: 220px;
    overflow-y: auto;
    padding-top: 6px;
    border-top: 1px solid var(--glass-border);
  }

  .yt-preview-row {
    display: grid;
    grid-template-columns: 24px minmax(0, 1fr) auto;
    gap: 8px;
    align-items: center;
    padding: 6px 8px;
    border-radius: 8px;
    border: none;
    background: transparent;
    color: var(--text-primary);
    text-align: left;
    font-size: 12.5px;
    cursor: pointer;
  }

  .yt-preview-row:hover {
    background: var(--glass-hover);
  }

  .yt-preview-idx,
  .yt-preview-dur {
    color: var(--text-muted);
    font-variant-numeric: tabular-nums;
  }

  .yt-preview-title {
    white-space: nowrap;
    overflow: hidden;
    text-overflow: ellipsis;
  }
</style>
