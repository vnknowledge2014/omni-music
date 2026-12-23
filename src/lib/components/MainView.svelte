<script lang="ts">
  import { askHuman } from '../dialogs.svelte.ts'
  import { portalToBody } from '../actions/portal'
  import { call, isTauri, subscribe } from '../backend'
  import { authState } from '../authState.svelte.ts'
  import { toasts } from '../toastState.svelte.ts';
  import { onMount } from 'svelte'
  import { audioState, formatDuration, type Track } from '../audio.svelte.ts'
  import { createBrokenImageTracker } from '../brokenImages.svelte.ts'
  import { parseDurationSeconds } from '../trackNormalize'
  import { openContextMenu } from '../contextMenu.svelte.ts'
  import VirtualList from './VirtualList.svelte'
  import MarqueeText from './MarqueeText.svelte'
  import OmniSelect from './OmniSelect.svelte'
  import { columnState } from '../columnState.svelte.ts'
  import { resizer } from '../actions/resizer.ts'
  import { i18n } from '../i18n/index.svelte.ts'
  import {
    Search,
    X,
    Play,
    Wand2,
    Trash2,
    Heart,
    ListPlus,
    Loader2,
    Check,
    AlertCircle,
    Cloud,
    ArrowUp,
    ArrowDown,
    Music,
    Sparkles,
    FolderOpen,
  } from '@lucide/svelte'
  import { stopListening } from '../events'

  interface MainViewProps {
    title?: string
    tracks?: Track[]
    showSparkles?: boolean
    onScan?: () => void
  }

  let { title = 'Tracks', tracks = [], showSparkles = false, onScan }: MainViewProps = $props()
  const covers = createBrokenImageTracker()

  type SortMode = 'title' | 'artist' | 'album' | 'duration' | 'play_count'
  let sortMode: SortMode = $state('title')
  const sortOptions = $derived<Array<{ value: SortMode; label: string }>>([
    { value: 'title', label: i18n.t('main.sort_title') },
    { value: 'artist', label: i18n.t('main.sort_artist') },
    { value: 'album', label: i18n.t('main.sort_album') },
    { value: 'duration', label: i18n.t('main.sort_duration') },
    { value: 'play_count', label: i18n.t('main.sort_play_count') },
  ])
  let sortDesc = $state(false)

  let search = $state('')
  let normalizedSearch = $derived(search.trim().toLowerCase())
  let filteredTracks = $derived(
    (() => {
      let result = normalizedSearch
        ? tracks.filter(
            (t) =>
              (t.title ?? '').toLowerCase().includes(normalizedSearch) ||
              (t.artist ?? '').toLowerCase().includes(normalizedSearch) ||
              (t.album ?? '').toLowerCase().includes(normalizedSearch),
          )
        : tracks

      result = [...result].sort((a, b) => {
        let cmp = 0
        switch (sortMode) {
          case 'title':
            cmp = (a.title ?? '').localeCompare(b.title ?? '')
            break
          case 'artist':
            cmp = (a.artist ?? '').localeCompare(b.artist ?? '')
            break
          case 'album':
            cmp = (a.album ?? '').localeCompare(b.album ?? '')
            break
          case 'duration':
            cmp = (parseDurationSeconds(a.duration) ?? 0) - (parseDurationSeconds(b.duration) ?? 0)
            break
          case 'play_count':
            cmp = (a.play_count || 0) - (b.play_count || 0)
            break
        }
        return sortDesc ? -cmp : cmp
      })
      return result
    })(),
  )
  let totalDuration = $derived(
    filteredTracks.reduce((sum, t) => sum + (parseDurationSeconds(t.duration) ?? 0), 0),
  )

  const playTrack = (track: Track, list?: Track[]) => {
    // When playing from a list, pass the whole list so previous/next work.
    audioState.playTrack(track, list ?? filteredTracks)
  }

  let selectedTrackIds: Set<string> = $state(new Set())
  let isBatchMode = $derived(selectedTrackIds.size > 0)

  function toggleSelection(track: Track) {
    if (!authState.canWrite) return
    if (selectedTrackIds.has(track.id)) {
      selectedTrackIds.delete(track.id)
    } else {
      selectedTrackIds.add(track.id)
    }
    selectedTrackIds = new Set(selectedTrackIds)
  }

  function toggleAll() {
    if (!authState.canWrite) return
    if (selectedTrackIds.size === filteredTracks.length && filteredTracks.length > 0) {
      selectedTrackIds.clear()
    } else {
      filteredTracks.forEach((t) => selectedTrackIds.add(t.id))
    }
    selectedTrackIds = new Set(selectedTrackIds)
  }

  async function toggleFav(track: Track) {
    if (!authState.canWrite) return
    const nextFav = !track.is_favorite
    try {
      await call('toggle_favorite', { trackId: track.id })
      track.is_favorite = nextFav
    } catch (err) {
      toasts.error(i18n.t('main.fav_error', { error: err }))
    }
  }

  let showPlaylistModal = $state(false)
  let playlistModalTrack: Track | null = $state(null)
  let availablePlaylists: any[] = $state([])

  async function openAddToPlaylist(e: Event, track: Track) {
    e.stopPropagation()
    if (!authState.canWrite) return
    playlistModalTrack = track
    try {
      availablePlaylists = await call('get_playlists')
      showPlaylistModal = true
    } catch (err) {
      toasts.error(i18n.t('main.load_playlists_error', { error: err }))
    }
  }

  async function addToPlaylist(playlistId: string) {
    if (!authState.canWrite || !playlistModalTrack) return
    try {
      await call('add_track_to_playlist', { playlistId, trackId: playlistModalTrack.id })
      showPlaylistModal = false
    } catch (err) {
      toasts.error(i18n.t('main.add_playlist_error', { error: err }))
    }
  }

  let showBatchModal = $state(false)
  let batchArtist = $state('')
  let batchAlbum = $state('')
  let batchGenre = $state('')

  function openBatchEditModal() {
    if (!authState.canWrite) return
    showBatchModal = true
    batchArtist = ''
    batchAlbum = ''
    batchGenre = ''
  }

  async function handleBatchSubmit(e: Event) {
    e.preventDefault()
    if (!authState.canWrite) return
    try {
      await call('batch_edit_metadata', {
        trackIds: Array.from(selectedTrackIds),
        artist: batchArtist.trim() || null,
        album: batchAlbum.trim() || null,
        genre: batchGenre.trim() || null,
      })
      toasts.success(i18n.t('main.meta_updated'))
      showBatchModal = false
      // Reassign: a plain Set is not deeply reactive in Svelte 5, so .clear()
      // alone left isBatchMode true and the batch toolbar stuck on screen.
      selectedTrackIds = new Set()
      window.dispatchEvent(new CustomEvent('reloadTracks'))
    } catch (err) {
      toasts.error(i18n.t('main.meta_error', { error: err }))
    }
  }

  async function handleDeleteTrack(e: Event, track: Track) {
    e.stopPropagation()
    if (
      !(await askHuman(i18n.t('main.delete_single_confirm', { title: track.title }), {
        title: i18n.t('main.delete_single_title'),
        okLabel: i18n.t('main.delete_btn'),
        danger: true,
      }))
    )
      return

    try {
      await call('delete_track', { filePath: track.file_path })
      // Backend doesn't emit a reload event for a manual delete, so trigger
      // one ourselves — otherwise the deleted track keeps showing until the
      // next scan/reload.
      window.dispatchEvent(new CustomEvent('reloadTracks'))
    } catch (err) {
      toasts.error(i18n.t('main.delete_error', { error: err }))
    }
  }

  // Fix metadata progress state
  interface FixStep {
    id: string
    label: string
    status: 'pending' | 'active' | 'done' | 'error'
    message?: string
  }
  let fixingTrackId: string | null = $state(null)
  let fixingTrackName: string = $state('')
  let fixSteps: FixStep[] = $state([])
  let fixAutoHideTimer: ReturnType<typeof setTimeout> | null = null

  function initFixSteps(): FixStep[] {
    return [
      { id: 'searching', label: i18n.t('fix_metadata.searching'), status: 'pending' },
      { id: 'found', label: i18n.t('fix_metadata.analyzing'), status: 'pending' },
      { id: 'applying', label: i18n.t('fix_metadata.applying'), status: 'pending' },
      { id: 'database', label: i18n.t('fix_metadata.updating_db'), status: 'pending' },
    ]
  }

  onMount(() => {
    let unlisten: (() => void) | undefined
    subscribe<{ trackId: string; step: string; message: string; metadata?: any }>(
      'fix-metadata-progress',
      (event) => {
        const { trackId, step, message } = event.payload
        if (trackId !== fixingTrackId) return

        if (step === 'error') {
          // Mark current active step as error
          fixSteps = fixSteps.map((s) =>
            s.status === 'active' ? { ...s, status: 'error' as const, message } : s,
          )
          fixAutoHideTimer = setTimeout(() => {
            fixingTrackId = null
          }, 5000)
          return
        }

        if (step === 'done') {
          // Mark all remaining as done
          fixSteps = fixSteps.map((s) => ({
            ...s,
            status: 'done' as const,
            message: s.status === 'active' ? message : s.message,
          }))
          fixAutoHideTimer = setTimeout(() => {
            fixingTrackId = null
          }, 3000)
          return
        }

        // Mark the matching step as active, all before it as done
        const stepIndex = fixSteps.findIndex((s) => s.id === step)
        if (stepIndex >= 0) {
          fixSteps = fixSteps.map((s, i) => {
            if (i < stepIndex) return { ...s, status: 'done' as const }
            if (i === stepIndex) return { ...s, status: 'active' as const, message }
            return s
          })
        }
      },
    ).then((fn) => {
      unlisten = fn
    })

    // Also listen from context menu dispatches
    const handleCtxFix = (e: Event) => {
      const detail = (e as CustomEvent).detail
      if (detail?.trackId) {
        fixingTrackId = detail.trackId
        fixingTrackName = detail.trackName || ''
        fixSteps = initFixSteps()
      }
    }
    document.addEventListener('fixMetadataStarted', handleCtxFix)

    let unlistenPlaylistsChanged: (() => void) | undefined
    let unlistenPlaylistUpdated: (() => void) | undefined
    let disposed = false
    const refreshOpenPlaylists = async () => {
      if (!showPlaylistModal) return
      try {
        availablePlaylists = await call('get_playlists')
      } catch (err) {
        console.error('Failed to refresh playlists:', err)
      }
    }
    subscribe('playlists_changed', () => { void refreshOpenPlaylists() }).then((fn) => {
      if (disposed) stopListening(fn)
      else unlistenPlaylistsChanged = fn
    }).catch(() => {})
    subscribe('playlist-updated', () => { void refreshOpenPlaylists() }).then((fn) => {
      if (disposed) stopListening(fn)
      else unlistenPlaylistUpdated = fn
    }).catch(() => {})

      return () => {
        disposed = true
        stopListening(unlisten)
        stopListening(unlistenPlaylistsChanged)
        stopListening(unlistenPlaylistUpdated)
      document.removeEventListener('fixMetadataStarted', handleCtxFix)
      if (fixAutoHideTimer) clearTimeout(fixAutoHideTimer)
    }
  })

  async function handleFixMetadata(e: Event, track: Track) {
    e.stopPropagation()
    // Clear any previous timer
    if (fixAutoHideTimer) {
      clearTimeout(fixAutoHideTimer)
      fixAutoHideTimer = null
    }
    // Set progress state
    fixingTrackId = track.id
    fixingTrackName = `${track.title} — ${track.artist}`
    fixSteps = initFixSteps()
    try {
      const agentModel = /* resolved by the backend from shared settings */ ''
      const apiKey = /* API key lives in the OS keychain; Rust resolves it. */ ''
      const apiBaseUrl = /* resolved by the backend from shared settings */ ''
      await call('fix_metadata', {
        trackId: track.id,
        filePath: track.file_path,
        title: track.title,
        artist: track.artist,
        agentModel,
        apiKey,
        apiBaseUrl,
      })
    } catch (err) {
      fixSteps = fixSteps.map((s) =>
        s.status === 'active' || s.status === 'pending'
          ? { ...s, status: 'error' as const, message: String(err) }
          : s,
      )
      fixAutoHideTimer = setTimeout(() => {
        fixingTrackId = null
      }, 5000)
    }
  }

  async function batchDelete() {
    if (!isTauri()) return
    if (
      !(await askHuman(i18n.t('main.delete_batch_confirm', { count: selectedTrackIds.size }), {
        title: i18n.t('main.delete_batch_title'),
        okLabel: i18n.t('main.delete_all_btn'),
        danger: true,
      }))
    )
      return

    const pathsToDelete = tracks
      .filter((t) => selectedTrackIds.has(t.id) && t.file_path && t.source_type !== 'stream')
      .map((t) => t.file_path as string)

    let failCount = 0
    for (const path of pathsToDelete) {
      try {
        await call('delete_track', { filePath: path })
      } catch (err) {
        failCount++
        console.error(`Error deleting track ${path}: ${err}`)
      }
    }
    if (failCount > 0) {
      toasts.error(i18n.t('main.delete_batch_fail', { count: failCount }))
    }
    selectedTrackIds = new Set()
    // Same as single delete — force a refresh so removed tracks disappear
    // from the list immediately instead of lingering until next reload.
    window.dispatchEvent(new CustomEvent('reloadTracks'))
  }
</script>

<svelte:window
  onkeydown={(e) => {
    if (e.key === 'Escape') {
      if (showBatchModal) showBatchModal = false
      else if (showPlaylistModal) showPlaylistModal = false
    }
  }}
/>

<main
  class="main-view"
  style="--title-width: {columnState.titleWidth}fr; --album-width: {columnState.albumWidth}fr;"
>
  <header class="header">
    <div class="header-titles">
      <h1>
        {#if showSparkles}
          <Sparkles size={20} class="title-sparkles" aria-hidden="true" />
        {/if}
        {title}
      </h1>
      <span class="track-count">
        {filteredTracks.length === 1
          ? i18n.t('main.single_track_count')
          : i18n.t('main.track_count', { count: filteredTracks.length.toLocaleString() })}
        {#if totalDuration > 0}
          <span class="duration-bullet">•</span>
          {i18n.t('main.total_duration', { duration: formatDuration(totalDuration) })}
        {/if}
      </span>
    </div>

    <div class="header-controls">
      <div class="search">
        <span class="search-icon" aria-hidden="true"><Search size="16" /></span>
        <input
          type="search"
          bind:value={search}
          placeholder={i18n.t('main.search_placeholder')}
          aria-label={i18n.t('main.search_aria')}
        />
        {#if search}
          <button
            type="button"
            class="search-clear"
            aria-label={i18n.t('main.clear_search')}
            onclick={() => (search = '')}
          >
            <X size="14" />
          </button>
        {/if}
      </div>

      <div class="sort-controls">
        <OmniSelect
          size="sm"
          minMenuWidth={176}
          bind:value={sortMode}
          ariaLabel={i18n.t('main.sort_by')}
          options={sortOptions}
          testId="library-sort-select"
        />
        <button
          type="button"
          class="icon-btn hover-lift press"
          aria-label={sortDesc ? i18n.t('main.sort_desc') : i18n.t('main.sort_asc')}
          onclick={() => (sortDesc = !sortDesc)}
          title={sortDesc ? i18n.t('main.sort_desc') : i18n.t('main.sort_asc')}
        >
          {#if sortDesc}
            <ArrowDown size={16} aria-hidden="true" />
          {:else}
            <ArrowUp size={16} aria-hidden="true" />
          {/if}
        </button>
        {#if isBatchMode && authState.canWrite}
          <button type="button" class="btn-secondary small batch-edit-btn press" onclick={openBatchEditModal}>
            {i18n.t('main.batch_edit', { count: selectedTrackIds.size })}
          </button>
          {#if isTauri()}
            <button
              type="button"
              class="btn-danger small batch-delete-btn press"
              onclick={batchDelete}
            >
              {i18n.t('main.batch_delete', { count: selectedTrackIds.size })}
            </button>
          {/if}
        {/if}
        {#if onScan}
          <button type="button" onclick={onScan} class="btn-primary small hover-lift press">
            <FolderOpen size={15} aria-hidden="true" />
            <span>{i18n.t('views.scan_folder')}</span>
          </button>
        {/if}
      </div>
    </div>
  </header>

  <section class="track-table" aria-label={i18n.t('main.track_listing')}>
    <div class="track-row track-head">
      <span class="col-select">
        {#if authState.canWrite}
          <input
            type="checkbox"
            aria-label={i18n.t('views.select')}
            checked={filteredTracks.length > 0 && selectedTrackIds.size === filteredTracks.length}
            indeterminate={selectedTrackIds.size > 0 && selectedTrackIds.size < filteredTracks.length}
            onchange={toggleAll}
          />
        {/if}
      </span>
      <span class="col-index">#</span>
      <span class="col-title">
        {i18n.t('favorites.col_title')}
        <div class="resizer" use:resizer role="separator" aria-orientation="vertical"></div>
      </span>
      <span class="col-album">{i18n.t('favorites.col_album')}</span>
      <span class="col-duration">{i18n.t('favorites.col_duration')}</span>
      <span class="col-actions"></span>
    </div>

    <div class="track-rows">
      {#if filteredTracks.length === 0}
        <div class="empty-state">
          <p>{i18n.t('main.no_tracks')}</p>
          {#if tracks.length > 0}
            <p class="empty-hint">{i18n.t('main.search_different')}</p>
            <p class="empty-hint">{i18n.t('main.download_hint')}</p>
          {/if}
        </div>
      {:else}
        <VirtualList items={filteredTracks} itemHeight={58} overscan={8}>
          {#snippet row(track, index)}
            <div
              role="button"
              tabindex="0"
              class="track-row hover-lift press"
              class:playing={audioState.currentTrack?.id === track.id}
              aria-label={i18n.t('main.play_track_aria', { title: track.title, artist: track.artist })}
              onclick={() => playTrack(track)}
              oncontextmenu={(e) => openContextMenu(e, track)}
              onkeydown={(e) => {
                if (e.target !== e.currentTarget) return
                if (e.key === 'Enter' || e.key === ' ') {
                  e.preventDefault()
                  e.stopPropagation()
                  playTrack(track)
                }
              }}
            >
              <span class="col-select">
                {#if authState.canWrite}
                  <input
                    type="checkbox"
                    aria-label={i18n.t('views.select')}
                    checked={selectedTrackIds.has(track.id)}
                    onclick={(e) => e.stopPropagation()}
                    onchange={(e) => {
                      e.stopPropagation()
                      toggleSelection(track)
                    }}
                  />
                {/if}
              </span>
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
                {#if covers.usable(track.cover)}
                  <img src={covers.usable(track.cover)} alt="" class="track-cover-small" loading="lazy" decoding="async" onerror={covers.handleError} />
                {:else}
                  <div class="track-cover-fallback"><Music size={18} aria-hidden="true" /></div>
                {/if}
                <div class="title-meta">
                  <MarqueeText className="track-title" text={track.title} hoverOnly={true}>
                    {#if track.source_type === 'stream'}
                      <!-- A Lucide glyph instead of the old emoji: an
                           emoji renders in the system colour font and stood out
                           against the monochrome icons around it. -->
                      <span class="stream-badge" title={i18n.t('player.streaming_from_yt')}>
                        <Cloud size="12" />
                      </span>
                    {/if}
                    {track.title}
                  </MarqueeText>
                  <span class="track-artist">{track.artist}</span>
                </div>
              </span>
              <span class="col-album">
                <MarqueeText text={track.album} hoverOnly={true} />
              </span>
              <span class="col-duration">{track.duration}</span>
              <span class="col-actions">
                {#if authState.canWrite}
                  <button
                    type="button"
                    class="fav-btn"
                    aria-label={i18n.t('main.toggle_fav')}
                    onclick={(e) => {
                      e.stopPropagation()
                      toggleFav(track)
                    }}
                    title={i18n.t('main.toggle_fav')}
                  >
                    <Heart
                      size="14"
                      fill={track.is_favorite ? 'currentColor' : 'none'}
                      color={track.is_favorite ? '#1ed760' : 'currentColor'}
                    />
                  </button>
                  <button
                    type="button"
                    class="playlist-btn"
                    aria-label={i18n.t('main.add_to_playlist')}
                    onclick={(e) => {
                      e.stopPropagation()
                      openAddToPlaylist(e, track)
                    }}
                    title={i18n.t('main.add_to_playlist')}
                  >
                    <ListPlus size="14" />
                  </button>
                {/if}
                <!-- Both write to the library on this machine: the commands are
                     desktop-only, and in a browser the buttons only produced a
                     raw "not exposed over HTTP" toast. -->
                {#if isTauri() && authState.canWrite && track.source_type !== 'stream'}
                  <button
                    type="button"
                    class="fix-btn"
                    aria-label={i18n.t('main.fix_metadata')}
                    onclick={(e) => handleFixMetadata(e, track)}
                    title={i18n.t('main.fix_metadata')}
                  >
                    <Wand2 size="14" />
                  </button>
                  <button
                    type="button"
                    class="delete-btn"
                    aria-label={i18n.t('main.delete_track')}
                    onclick={(e) => handleDeleteTrack(e, track)}
                    title={i18n.t('main.delete_track')}
                  >
                    <Trash2 size="14" />
                  </button>
                {/if}
              </span>
            </div>
          {/snippet}
        </VirtualList>
      {/if}
    </div>
  </section>
</main>

{#if fixingTrackId}
  <div class="fix-toast glass" role="status" aria-live="polite">
    <div class="fix-toast-header">
      <Wand2 size={16} class="fix-toast-icon" />
      <span class="fix-toast-title">{i18n.t('fix_metadata.title')}</span>
      <button
        class="fix-toast-close"
        onclick={() => (fixingTrackId = null)}
        aria-label={i18n.t('fix_metadata.close')}
      >
        <X size={14} />
      </button>
    </div>
    <div class="fix-toast-trackname">{fixingTrackName}</div>
    <div class="fix-toast-steps">
      {#each fixSteps as step}
        <div
          class="fix-step"
          class:active={step.status === 'active'}
          class:done={step.status === 'done'}
          class:error={step.status === 'error'}
        >
          <span class="fix-step-icon">
            {#if step.status === 'done'}
              <Check size={14} />
            {:else if step.status === 'active'}
              <Loader2 size={14} class="spin" />
            {:else if step.status === 'error'}
              <AlertCircle size={14} />
            {:else}
              <span class="fix-step-dot"></span>
            {/if}
          </span>
          <span class="fix-step-label">{step.label}</span>
          {#if step.message && (step.status === 'active' || step.status === 'done' || step.status === 'error')}
            <span class="fix-step-msg">{step.message}</span>
          {/if}
        </div>
      {/each}
    </div>
  </div>
{/if}

{#if showBatchModal}
  <div
    use:portalToBody
    class="modal-backdrop"
    onclick={() => (showBatchModal = false)}
    onkeydown={(e) => {
      if (e.key === 'Escape' || e.key === 'Enter' || e.key === ' ') showBatchModal = false
    }}
    role="button"
    tabindex="-1"
    aria-label={i18n.t('common.close')}
  >
    <div
      class="modal glass"
      onclick={(e) => e.stopPropagation()}
      onkeydown={(e) => {
        if (e.key === 'Escape') showBatchModal = false
        e.stopPropagation()
      }}
      role="dialog"
      aria-modal="true"
      aria-labelledby="main-batch-modal-title"
      tabindex="-1"
    >
      <div class="modal-head">
        <h2 id="main-batch-modal-title">{i18n.t('main.batch_modal_title')}</h2>
        <button
          type="button"
          class="icon-btn small ghost"
          onclick={() => (showBatchModal = false)}
          aria-label={i18n.t('common.close')}
        >
          <X size={16} aria-hidden="true" />
        </button>
      </div>
      <p class="modal-subtitle">
        {i18n.t('main.batch_modal_desc', { count: selectedTrackIds.size })}
      </p>
      <form onsubmit={handleBatchSubmit}>
        <div class="form-group">
          <label for="batchArtist">{i18n.t('main.artist_label')}</label>
          <input
            type="text"
            id="batchArtist"
            class="form-input"
            bind:value={batchArtist}
            placeholder={i18n.t('main.new_artist')}
          />
        </div>
        <div class="form-group">
          <label for="batchAlbum">{i18n.t('main.album_label')}</label>
          <input
            type="text"
            id="batchAlbum"
            class="form-input"
            bind:value={batchAlbum}
            placeholder={i18n.t('main.new_album')}
          />
        </div>
        <div class="form-group">
          <label for="batchGenre">{i18n.t('main.genre_label')}</label>
          <input
            type="text"
            id="batchGenre"
            class="form-input"
            bind:value={batchGenre}
            placeholder={i18n.t('main.new_genre')}
          />
        </div>
        <div class="modal-actions">
          <button type="button" class="btn-secondary" onclick={() => (showBatchModal = false)}
            >{i18n.t('common.cancel')}</button
          >
          <button type="submit" class="btn-primary">{i18n.t('main.save_changes')}</button>
        </div>
      </form>
    </div>
  </div>
{/if}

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
      aria-labelledby="main-playlist-modal-title"
      tabindex="-1"
    >
      <div class="modal-head">
        <h2 id="main-playlist-modal-title">{i18n.t('main.add_to_playlist')}</h2>
        <button
          type="button"
          class="icon-btn small ghost"
          onclick={() => (showPlaylistModal = false)}
          aria-label={i18n.t('common.close')}
        >
          <X size={16} aria-hidden="true" />
        </button>
      </div>
      <p class="modal-subtitle">{i18n.t('main.add_playlist_desc', { title: playlistModalTrack?.title })}</p>
      <div class="playlist-list">
        {#each availablePlaylists as pl}
          <button class="playlist-item hover-lift press" onclick={() => addToPlaylist(pl.id)}>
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
    display: inline-flex;
    align-items: center;
    gap: 10px;
    margin: 0;
    font-size: 30px;
    font-weight: 800;
    letter-spacing: -0.03em;
    line-height: 1.15;
    color: var(--text-h);
  }

  .header-controls {
    display: flex;
    align-items: center;
    gap: 10px;
    flex-wrap: wrap;
    margin-inline-start: auto;
  }

  :global(.title-sparkles) {
    color: var(--accent);
    flex-shrink: 0;
  }

  .track-count {
    font-size: 13px;
    color: var(--text-secondary);
    font-weight: 500;
  }

  .duration-bullet {
    margin: 0 6px;
    color: var(--text-muted);
  }

  .search {
    position: relative;
    display: flex;
    align-items: center;
    width: 280px;
    max-width: 100%;
  }

  .search input {
    width: 100%;
    height: 38px;
    padding: 0 34px 0 38px;
    border: 1px solid var(--glass-border-strong);
    border-radius: 999px;
    background: var(--surface-input);
    color: var(--text-h);
    font: inherit;
    font-size: 13.5px;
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

  .search-icon {
    position: absolute;
    left: 14px;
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

  .sort-controls {
    display: flex;
    align-items: center;
    gap: 8px;
    flex-wrap: wrap;
  }

  .track-table {
    display: flex;
    flex-direction: column;
    flex: 1 1 auto;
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
    grid-template-columns:
      24px 48px minmax(100px, var(--title-width)) minmax(100px, var(--album-width))
      140px;
    align-items: center;
    gap: 16px;
    width: 100%;
    position: relative;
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
    align-items: center;
    gap: 12px;
    min-width: 0;
    position: relative;
  }

  .track-row:not(.track-head) .col-title {
    overflow: hidden;
  }

  .title-meta {
    display: flex;
    flex-direction: column;
    flex: 1 1 auto;
    gap: 2px;
    min-width: 0;
    min-inline-size: 0;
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

  .track-cover-small {
    width: 40px;
    height: 40px;
    border-radius: 6px;
    object-fit: cover;
    flex-shrink: 0;
    box-shadow: 0 2px 4px rgba(0, 0, 0, 0.2);
  }

  .track-cover-fallback {
    width: 40px;
    height: 40px;
    border-radius: 6px;
    background: rgba(255, 255, 255, 0.05);
    border: 1px solid var(--glass-border);
    display: flex;
    align-items: center;
    justify-content: center;
    color: var(--text-muted);
    font-size: 16px;
    flex-shrink: 0;
  }

  .col-album,
  .col-duration,
  .col-index {
    display: inline-flex;
    align-items: center;
    gap: 6px;
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }

  .col-album {
    min-inline-size: 0;
    inline-size: 100%;
  }

  .stream-badge {
    display: inline-flex;
    align-items: center;
    line-height: 1;
    /* A Lucide glyph draws in `currentColor`, where the emoji brought its own
       palette; the accent matches the badge in the player bar. */
    color: var(--accent);
    /* The title beside it can grow without bound — without this the marquee
       squeezes the badge away instead of eliding itself. */
    flex-shrink: 0;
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

  .col-duration {
    justify-content: flex-end;
    font-variant-numeric: tabular-nums;
    flex-shrink: 0;
  }

  .track-row:hover:not(.track-head) .col-duration,
  .track-row:focus-within:not(.track-head) .col-duration {
    display: none;
  }

  .col-actions {
    display: none;
    align-items: center;
    justify-content: flex-end;
    gap: 4px;
  }

  .track-row:hover:not(.track-head) .col-actions,
  .track-row:focus-within:not(.track-head) .col-actions {
    display: flex;
  }

  .fix-btn,
  .delete-btn,
  .fav-btn,
  .playlist-btn {
    display: inline-flex;
    align-items: center;
    justify-content: center;
    width: 32px;
    height: 32px;
    background: transparent;
    border: none;
    color: var(--text-muted);
    cursor: pointer;
    transition:
      color 0.2s,
      background 0.2s;
    border-radius: 50%;
    flex-shrink: 0;
    padding: 0;
  }

  .fix-btn:hover {
    color: var(--accent);
    background: var(--glass-hover);
  }

  .fav-btn:hover {
    background: var(--glass-hover);
  }

  .playlist-btn:hover {
    color: #fff;
    background: var(--glass-hover);
  }

  .delete-btn:hover {
    color: #ff5555;
    background: rgba(255, 85, 85, 0.1);
  }

  .col-select {
    display: flex;
    align-items: center;
    justify-content: center;
  }

  .col-select input[type='checkbox'] {
    cursor: pointer;
    width: 14px;
    height: 14px;
    accent-color: var(--accent);
  }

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

  .form-group {
    display: flex;
    flex-direction: column;
    gap: 6px;
    margin-bottom: 12px;
  }

  .form-group label {
    font-size: 12.5px;
    font-weight: 600;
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

  /* Fix Metadata Toast */
  .fix-toast {
    position: fixed;
    bottom: 112px;
    right: 24px;
    width: 360px;
    max-inline-size: calc(100dvw - 32px);
    padding: 16px;
    border-radius: 14px;
    background: var(--surface-modal);
    border: 1px solid var(--glass-border-strong);
    backdrop-filter: blur(24px) saturate(140%);
    -webkit-backdrop-filter: blur(24px) saturate(140%);
    z-index: 9000;
    animation: slideInRight 0.3s ease-out;
    box-shadow: 0 18px 44px rgba(0, 0, 0, 0.52);
  }

  @keyframes slideInRight {
    from {
      transform: translateX(100%);
      opacity: 0;
    }
    to {
      transform: translateX(0);
      opacity: 1;
    }
  }

  .fix-toast-header {
    display: flex;
    align-items: center;
    gap: 8px;
    margin-bottom: 8px;
  }

  :global(.fix-toast-icon) {
    color: var(--accent);
  }

  .fix-toast-title {
    font-size: 14px;
    font-weight: 600;
    color: var(--text-h);
    flex: 1;
  }

  .fix-toast-close {
    background: none;
    border: none;
    color: var(--text-muted);
    cursor: pointer;
    padding: 4px;
    border-radius: 4px;
    display: flex;
    align-items: center;
  }

  .fix-toast-close:hover {
    background: var(--glass-hover);
    color: var(--text-h);
  }

  .fix-toast-trackname {
    font-size: 12px;
    color: var(--text-secondary);
    margin-bottom: 12px;
    white-space: nowrap;
    overflow: hidden;
    text-overflow: ellipsis;
  }

  .fix-toast-steps {
    display: flex;
    flex-direction: column;
    gap: 8px;
  }

  .fix-step {
    display: flex;
    align-items: flex-start;
    gap: 10px;
    font-size: 13px;
    color: var(--text-muted);
    transition: color 0.2s;
  }

  .fix-step.active {
    color: var(--text-h);
  }

  .fix-step.done {
    color: var(--accent);
  }

  .fix-step.error {
    color: #ff5555;
  }

  .fix-step-icon {
    display: flex;
    align-items: center;
    justify-content: center;
    width: 18px;
    height: 18px;
    flex-shrink: 0;
    margin-top: 1px;
  }

  .fix-step-dot {
    width: 6px;
    height: 6px;
    border-radius: 50%;
    background: var(--text-muted);
    opacity: 0.4;
  }

  .fix-step-label {
    font-weight: 500;
    white-space: nowrap;
  }

  .fix-step-msg {
    font-size: 11px;
    color: var(--text-secondary);
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
    max-width: 180px;
  }

  .fix-step.error .fix-step-msg {
    color: #ff5555;
  }

  :global(.spin) {
    animation: spin 1s linear infinite;
  }

  @keyframes spin {
    from {
      transform: rotate(0deg);
    }
    to {
      transform: rotate(360deg);
    }
  }

  @container app-main (inline-size < 640px) {
    .main-view {
      padding: 18px 16px;
    }

    .header h1 {
      font-size: 24px;
    }

    .header-controls {
      width: 100%;
      margin-inline-start: 0;
    }

    .search {
      flex: 1 1 180px;
      width: auto;
    }

    .track-head {
      padding: 12px;
    }

    .track-row {
      grid-template-columns: 20px 26px minmax(0, 1fr) auto;
      gap: 10px;
      padding: 0 12px;
    }

    .col-album,
    .resizer {
      display: none;
    }

    .track-cover-small,
    .track-cover-fallback {
      width: 36px;
      height: 36px;
    }
  }

  @media (max-width: 720px) {
    .main-view {
      padding: 18px 16px;
    }

    .header h1 {
      font-size: 24px;
    }

    .header-controls {
      width: 100%;
      margin-inline-start: 0;
    }

    .search {
      flex: 1 1 180px;
      width: auto;
    }

    .track-head {
      padding: 12px;
    }

    .track-row {
      grid-template-columns: 20px 26px minmax(0, 1fr) auto;
      gap: 10px;
      padding: 0 12px;
    }

    .col-album,
    .resizer {
      display: none;
    }

    .track-cover-small,
    .track-cover-fallback {
      width: 36px;
      height: 36px;
    }

    .modal-backdrop {
      padding: 12px;
    }

    .modal {
      padding: 18px;
    }
  }

  @container app-main (inline-size < 400px) {
    .main-view {
      padding: 14px 12px;
    }

    .track-row {
      grid-template-columns: 18px minmax(0, 1fr) auto;
      gap: 8px;
      padding: 0 8px;
    }

    .col-index {
      display: none;
    }

    .col-title {
      gap: 8px;
    }

    .track-cover-small,
    .track-cover-fallback {
      width: 32px;
      height: 32px;
    }

    .col-actions {
      gap: 2px;
    }

    .fix-btn,
    .delete-btn,
    .fav-btn,
    .playlist-btn {
      width: 26px;
      height: 26px;
    }
  }

  @media (max-width: 400px) {
    .main-view {
      padding: 14px 12px;
    }

    .track-row {
      grid-template-columns: 18px minmax(0, 1fr) auto;
      gap: 8px;
      padding: 0 8px;
    }

    .col-index {
      display: none;
    }

    .col-title {
      gap: 8px;
    }

    .track-cover-small,
    .track-cover-fallback {
      width: 32px;
      height: 32px;
    }

    .col-actions {
      gap: 2px;
    }

    .fix-btn,
    .delete-btn,
    .fav-btn,
    .playlist-btn {
      width: 26px;
      height: 26px;
    }

    .modal-backdrop {
      padding: 8px;
    }

    .modal {
      padding: 14px;
    }
  }
</style>
