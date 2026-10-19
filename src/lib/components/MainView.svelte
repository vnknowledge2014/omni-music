<script lang="ts">
  import { askHuman } from '../dialogs.svelte.ts'
  import { call, isTauri, subscribe } from '../backend'
  import { toasts } from '../toastState.svelte.ts';
  import { onMount } from 'svelte'
  import { audioState, formatDuration, parseDurationString, type Track } from '../audio.svelte.ts'
  import { openContextMenu } from '../contextMenu.svelte.ts'
  import VirtualList from './VirtualList.svelte'
  import MarqueeText from './MarqueeText.svelte'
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
    SearchIcon,
    Cloud,
  } from '@lucide/svelte'
  import { stopListening } from '../events'

  interface MainViewProps {
    title?: string
    tracks?: Track[]
  }

  let { title = 'Tracks', tracks = [] }: MainViewProps = $props()

  type SortMode = 'title' | 'artist' | 'album' | 'duration' | 'play_count'
  let sortMode: SortMode = $state('title')
  let sortDesc = $state(false)

  let search = $state('')
  let normalizedSearch = $derived(search.trim().toLowerCase())
  let filteredTracks = $derived(
    (() => {
      let result = normalizedSearch
        ? tracks.filter(
            (t) =>
              t.title.toLowerCase().includes(normalizedSearch) ||
              t.artist.toLowerCase().includes(normalizedSearch) ||
              t.album.toLowerCase().includes(normalizedSearch),
          )
        : tracks

      result = [...result].sort((a, b) => {
        let cmp = 0
        switch (sortMode) {
          case 'title':
            cmp = a.title.localeCompare(b.title)
            break
          case 'artist':
            cmp = a.artist.localeCompare(b.artist)
            break
          case 'album':
            cmp = a.album.localeCompare(b.album)
            break
          case 'duration':
            cmp = parseDurationString(a.duration) - parseDurationString(b.duration)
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
    filteredTracks.reduce((sum, t) => sum + parseDurationString(t.duration), 0),
  )

  const playTrack = (track: Track, list?: Track[]) => {
    // When playing from a list, pass the whole list so previous/next work.
    audioState.playTrack(track, list ?? filteredTracks)
  }

  let selectedTrackIds: Set<string> = $state(new Set())
  let isBatchMode = $derived(selectedTrackIds.size > 0)

  function toggleSelection(track: Track) {
    if (selectedTrackIds.has(track.id)) {
      selectedTrackIds.delete(track.id)
    } else {
      selectedTrackIds.add(track.id)
    }
    selectedTrackIds = new Set(selectedTrackIds)
  }

  function toggleAll() {
    if (selectedTrackIds.size === filteredTracks.length && filteredTracks.length > 0) {
      selectedTrackIds.clear()
    } else {
      filteredTracks.forEach((t) => selectedTrackIds.add(t.id))
    }
    selectedTrackIds = new Set(selectedTrackIds)
  }

  async function toggleFav(track: Track) {
    try {
      await call('toggle_favorite', { trackId: track.id })
      track.is_favorite = !track.is_favorite
    } catch (err) {
      toasts.error(`Không đổi được yêu thích: ${err}`)
    }
  }

  let showPlaylistModal = $state(false)
  let playlistModalTrack: Track | null = $state(null)
  let availablePlaylists: any[] = $state([])

  async function openAddToPlaylist(e: Event, track: Track) {
    e.stopPropagation()
    playlistModalTrack = track
    try {
      availablePlaylists = await call('get_playlists')
      showPlaylistModal = true
    } catch (err) {
      toasts.error(`Không tải được danh sách playlist: ${err}`)
    }
  }

  async function addToPlaylist(playlistId: string) {
    if (!playlistModalTrack) return
    try {
      await call('add_track_to_playlist', { playlistId, trackId: playlistModalTrack.id })
      showPlaylistModal = false
    } catch (err) {
      toasts.error(`Không thêm được vào playlist: ${err}`)
    }
  }

  let showBatchModal = $state(false)
  let batchArtist = $state('')
  let batchAlbum = $state('')
  let batchGenre = $state('')

  function openBatchEditModal() {
    showBatchModal = true
    batchArtist = ''
    batchAlbum = ''
    batchGenre = ''
  }

  async function handleBatchSubmit(e: Event) {
    e.preventDefault()
    try {
      await call('batch_edit_metadata', {
        trackIds: Array.from(selectedTrackIds),
        artist: batchArtist.trim() || null,
        album: batchAlbum.trim() || null,
        genre: batchGenre.trim() || null,
      })
      toasts.success('Đã cập nhật metadata.')
      showBatchModal = false
      // Reassign: a plain Set is not deeply reactive in Svelte 5, so .clear()
      // alone left isBatchMode true and the batch toolbar stuck on screen.
      selectedTrackIds = new Set()
      window.dispatchEvent(new CustomEvent('reloadTracks'))
    } catch (err) {
      toasts.error(`Không cập nhật được metadata: ${err}`)
    }
  }

  async function handleDeleteTrack(e: Event, track: Track) {
    e.stopPropagation()
    if (!(await askHuman(`Xoá vĩnh viễn "${track.title}"? Không thể hoàn tác.`, { title: 'Xoá bài hát', okLabel: 'Xoá', danger: true }))) return

    try {
      await call('delete_track', { filePath: track.file_path })
      // Backend doesn't emit a reload event for a manual delete, so trigger
      // one ourselves — otherwise the deleted track keeps showing until the
      // next scan/reload.
      window.dispatchEvent(new CustomEvent('reloadTracks'))
    } catch (err) {
      toasts.error(`Không xoá được bài hát: ${err}`)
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

      return () => {
        stopListening(unlisten)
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
    if (!(await askHuman(`Xoá vĩnh viễn ${selectedTrackIds.size} bài hát? Không thể hoàn tác.`, { title: 'Xoá nhiều bài hát', okLabel: 'Xoá hết', danger: true }))) return

    const pathsToDelete = tracks
      .filter((t) => selectedTrackIds.has(t.id) && t.file_path)
      .map((t) => t.file_path as string)

    for (const path of pathsToDelete) {
      try {
        await call('delete_track', { filePath: path })
      } catch (err) {
        console.error(`Error deleting track ${path}: ${err}`)
      }
    }
    selectedTrackIds = new Set()
    // Same as single delete — force a refresh so removed tracks disappear
    // from the list immediately instead of lingering until next reload.
    window.dispatchEvent(new CustomEvent('reloadTracks'))
  }
</script>

<main
  class="main-view"
  style="--title-width: {columnState.titleWidth}fr; --album-width: {columnState.albumWidth}fr;"
>
  <header class="header">
    <div class="header-titles">
      <h1 class="text-gradient">{title}</h1>
      <span class="track-count">
        {filteredTracks.length.toLocaleString()} track{filteredTracks.length === 1 ? '' : 's'}
        {#if totalDuration > 0}
          <span class="duration-bullet">•</span>
          {formatDuration(totalDuration)} total
        {/if}
      </span>
    </div>

    <div class="search">
      <span class="search-icon" aria-hidden="true"><Search size="16" /></span>
      <input
        type="search"
        bind:value={search}
        placeholder="Search tracks, artists, albums..."
        aria-label="Search tracks"
      />
      {#if search}
        <button
          type="button"
          class="search-clear"
          aria-label="Clear search"
          onclick={() => (search = '')}
        >
          <X size="14" />
        </button>
      {/if}
    </div>

    <div class="sort-controls">
      <select bind:value={sortMode} class="sort-select glass" aria-label="Sort by">
        <option value="title">Title</option>
        <option value="artist">Artist</option>
        <option value="album">Album</option>
        <option value="duration">Duration</option>
        <option value="play_count">Play Count</option>
      </select>
      <button
        class="icon-btn hover-lift press"
        aria-label="Toggle sort order"
        onclick={() => (sortDesc = !sortDesc)}
        title={sortDesc ? 'Descending' : 'Ascending'}
      >
        {sortDesc ? '↓' : '↑'}
      </button>
      {#if isBatchMode}
        <button class="batch-edit-btn press" onclick={openBatchEditModal}>
          Batch Edit ({selectedTrackIds.size})
        </button>
        <button
          class="batch-delete-btn press"
          onclick={batchDelete}
          style="background: rgba(255,59,48,0.2); color: #ff3b30; border: 1px solid rgba(255,59,48,0.3); padding: 6px 12px; border-radius: 6px; font-size: 13px; font-weight: 500; cursor: pointer;"
        >
          Delete ({selectedTrackIds.size})
        </button>
      {/if}
    </div>
  </header>

  <section class="track-table" aria-label="Track listing">
    <div class="track-row track-head">
      <span class="col-select">
        <input
          type="checkbox"
          checked={filteredTracks.length > 0 && selectedTrackIds.size === filteredTracks.length}
          onchange={toggleAll}
        />
      </span>
      <span class="col-index">#</span>
      <span class="col-title">
        Title
        <div class="resizer" use:resizer role="separator" aria-orientation="vertical"></div>
      </span>
      <span class="col-album">Album</span>
      <span class="col-duration">Duration</span>
      <span class="col-actions"></span>
    </div>

    <div class="track-rows">
      {#if filteredTracks.length === 0}
        <div class="empty-state">
          <p>No tracks found.</p>
          {#if tracks.length > 0}
            <p class="empty-hint">Try a different search term.</p>
            <p class="empty-hint">Download some music to get started!</p>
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
              aria-label="Play {track.title} by {track.artist}"
              onclick={() => playTrack(track)}
              oncontextmenu={(e) => openContextMenu(e, track)}
              onkeydown={(e) => e.key === 'Enter' && playTrack(track)}
            >
              <span class="col-select">
                <input
                  type="checkbox"
                  checked={selectedTrackIds.has(track.id)}
                  onclick={(e) => e.stopPropagation()}
                  onchange={(e) => {
                    e.stopPropagation()
                    toggleSelection(track)
                  }}
                />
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
                {#if track.cover}
                  <img src={track.cover} alt="" class="track-cover-small" loading="lazy" />
                {:else}
                  <div class="track-cover-fallback">♪</div>
                {/if}
                <div class="title-meta">
                  <MarqueeText className="track-title" text={track.title} hoverOnly={true}>
                    {#if track.source_type === 'stream'}
                      <!-- A Lucide glyph, not the ☁️ emoji it used to be: the
                           emoji renders in the system colour font and stood out
                           against the monochrome icons around it. -->
                      <span class="stream-badge" title="Đang phát trực tuyến từ YouTube">
                        <Cloud size="12" />
                      </span>
                    {/if}
                    {track.title}
                  </MarqueeText>
                  <span class="track-artist">{track.artist}</span>
                </div>
              </span>
              <MarqueeText className="col-album" text={track.album} hoverOnly={true} />
              <span class="col-duration">{track.duration}</span>
              <span class="col-actions">
                <button
                  type="button"
                  class="fav-btn"
                  aria-label="Toggle favorite"
                  onclick={(e) => {
                    e.stopPropagation()
                    toggleFav(track)
                  }}
                  title="Toggle Favorite"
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
                  aria-label="Add to Playlist"
                  onclick={(e) => {
                    e.stopPropagation()
                    openAddToPlaylist(e, track)
                  }}
                  title="Add to Playlist"
                >
                  <ListPlus size="14" />
                </button>
                <!-- Both write to the library on this machine: the commands are
                     desktop-only, and in a browser the buttons only produced a
                     raw "not exposed over HTTP" toast. -->
                {#if isTauri() && track.source_type !== 'stream'}
                  <button
                    type="button"
                    class="fix-btn"
                    aria-label="Fix metadata"
                    onclick={(e) => handleFixMetadata(e, track)}
                    title="AI Fix Cover & Metadata"
                  >
                    <Wand2 size="14" />
                  </button>
                  <button
                    type="button"
                    class="delete-btn"
                    aria-label="Delete track"
                    onclick={(e) => handleDeleteTrack(e, track)}
                    title="Delete track"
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
    class="modal-backdrop"
    onclick={() => (showBatchModal = false)}
    onkeydown={(e) => {
      if (e.key === 'Enter' || e.key === ' ') showBatchModal = false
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
      <h2>Batch Edit Metadata</h2>
      <p class="modal-subtitle">
        Editing {selectedTrackIds.size} tracks. Leave fields blank to keep original values.
      </p>
      <form onsubmit={handleBatchSubmit}>
        <div class="form-group">
          <label for="batchArtist">Artist</label>
          <input
            type="text"
            id="batchArtist"
            bind:value={batchArtist}
            placeholder="New Artist Name"
          />
        </div>
        <div class="form-group">
          <label for="batchAlbum">Album</label>
          <input type="text" id="batchAlbum" bind:value={batchAlbum} placeholder="New Album Name" />
        </div>
        <div class="form-group">
          <label for="batchGenre">Genre</label>
          <input type="text" id="batchGenre" bind:value={batchGenre} placeholder="New Genre" />
        </div>
        <div class="modal-actions">
          <button type="button" class="btn-cancel" onclick={() => (showBatchModal = false)}
            >Cancel</button
          >
          <button type="submit" class="btn-primary">Save Changes</button>
        </div>
      </form>
    </div>
  </div>
{/if}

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
      <p class="modal-subtitle">Select a playlist to add "{playlistModalTrack?.title}" to.</p>
      <div class="playlist-list">
        {#each availablePlaylists as pl}
          <button class="playlist-item hover-lift press" onclick={() => addToPlaylist(pl.id)}>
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

  .duration-bullet {
    margin: 0 6px;
    color: var(--text-muted);
  }

  .search {
    position: relative;
    display: flex;
    align-items: center;
    width: 100%;
    max-width: 360px;
  }

  .search input {
    width: 100%;
    padding: 10px 34px 10px 38px;
    border: 1px solid var(--glass-border);
    border-radius: 999px;
    background: var(--glass-raised);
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
    border-color: var(--accent-border);
    background: var(--glass-hover);
    box-shadow: 0 0 0 3px var(--accent-soft);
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
  }

  .sort-select {
    padding: 8px 12px;
    border-radius: 8px;
    border: 1px solid var(--glass-border);
    background: var(--glass-raised);
    color: var(--text-h);
    font-size: 13px;
    outline: none;
    cursor: pointer;
    appearance: none;
  }

  .sort-select:focus {
    border-color: var(--accent-border);
  }

  .icon-btn {
    width: 32px;
    height: 32px;
    border-radius: 8px;
    border: 1px solid var(--glass-border);
    background: var(--glass-raised);
    color: var(--text-h);
    display: flex;
    align-items: center;
    justify-content: center;
    cursor: pointer;
    font-size: 14px;
    transition:
      background 0.2s,
      border-color 0.2s;
  }

  .icon-btn:hover {
    background: var(--glass-hover);
    border-color: var(--accent-border);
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
    align-items: center;
    gap: 12px;
    min-width: 0;
    position: relative;
  }

  .title-meta {
    display: flex;
    flex-direction: column;
    gap: 2px;
    min-width: 0;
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
    border-radius: 4px;
    object-fit: cover;
    flex-shrink: 0;
    box-shadow: 0 2px 4px rgba(0, 0, 0, 0.2);
  }

  .track-cover-fallback {
    width: 40px;
    height: 40px;
    border-radius: 4px;
    background: var(--glass);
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
  }

  .track-row:hover:not(.track-head) .col-duration {
    display: none;
  }

  .col-actions {
    display: none;
    align-items: center;
    justify-content: flex-end;
    gap: 4px;
  }

  .track-row:hover:not(.track-head) .col-actions {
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

  .batch-edit-btn {
    padding: 8px 16px;
    border-radius: 8px;
    background: var(--accent);
    color: var(--bg);
    border: none;
    font-size: 13px;
    font-weight: 600;
    cursor: pointer;
    transition: transform 0.2s;
  }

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

  .form-group {
    display: flex;
    flex-direction: column;
    gap: 6px;
    margin-bottom: 12px;
  }

  .form-group label {
    font-size: 13px;
    color: var(--text-secondary);
  }

  .form-group input {
    background: var(--glass-hover);
    border: 1px solid var(--glass-border);
    color: var(--text-h);
    padding: 10px 12px;
    border-radius: 8px;
    font-size: 14px;
    outline: none;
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

  .btn-primary {
    background: var(--accent);
    color: var(--bg);
    border: none;
    padding: 8px 16px;
    border-radius: 8px;
    font-weight: 600;
    cursor: pointer;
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

  /* Fix Metadata Toast */
  .fix-toast {
    position: fixed;
    bottom: 100px;
    right: 24px;
    width: 360px;
    padding: 16px;
    border-radius: 16px;
    z-index: 900;
    animation: slideInRight 0.3s ease-out;
    box-shadow: 0 8px 32px rgba(0, 0, 0, 0.4);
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
</style>
