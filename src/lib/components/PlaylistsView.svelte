<script lang="ts">
  import { askHuman } from '../dialogs.svelte.ts'
  import { portalToBody } from '../actions/portal'
  import { call, subscribe } from '../backend'
  import { toasts } from '../toastState.svelte.ts';
  import { onMount } from 'svelte';
  import { ListMusic, Music, ArrowLeft, Plus, Trash2, Pencil, Save, X, Minus } from '@lucide/svelte';
  import { audioState, mapRustTrack, resolveCoverUrl, type Track } from '../audio.svelte.ts';
  import { createBrokenImageTracker } from '../brokenImages.svelte.ts';
  import { authState } from '../authState.svelte';
  import { openContextMenu } from '../contextMenu.svelte.ts';
  import { i18n } from '../i18n/index.svelte.ts';

  interface Playlist {
    id: string;
    name: string;
    description: string | null;
    cover_url: string;
    raw_cover_url?: string;
    created_at: number;
  }

  let playlists: Playlist[] = $state([]);
  let selectedPlaylist: Playlist | null = $state(null);
  let playlistTracks: Track[] = $state([]);
  let loading = $state(false);
  let error = $state('');
  const covers = createBrokenImageTracker();
  
  let showCreateModal = $state(false);
  let newPlaylistName = $state('');
  let newPlaylistDesc = $state('');
  let newPlaylistCover = $state('');

  let isEditingPlaylist = $state(false);
  let editPlaylistName = $state('');
  let editPlaylistDesc = $state('');
  let editPlaylistCover = $state('');

  async function loadPlaylists() {
    loading = true;
    error = '';
    covers.reset();
    try {
      // Covers are stored as `asset://localhost/...`, which the webview cannot
      // load directly — resolve them like every other view does.
      const rawPlaylists = (await call('get_playlists')) as Playlist[];
      playlists = rawPlaylists.map((p) => ({
        ...p,
        raw_cover_url: p.cover_url || '',
        cover_url: resolveCoverUrl(p.cover_url) || '',
      }));
    } catch (err) {
      error = String(err);
    } finally {
      loading = false;
    }
  }

  async function openPlaylist(playlist: Playlist) {
    loading = true;
    error = '';
    selectedPlaylist = playlist;
    try {
      const raw = (await call('get_playlist_tracks', { playlistId: playlist.id })) as any[];
      playlistTracks = raw.map(mapRustTrack);
    } catch (err) {
      error = String(err);
    } finally {
      loading = false;
    }
  }

  function backToPlaylists() {
    error = '';
    selectedPlaylist = null;
    playlistTracks = [];
    loadPlaylists();
  }

  function playTrack(track: Track) {
    audioState.playTrack(track, playlistTracks);
  }

  let removingIndex: number | null = $state(null);

  /**
   * `remove_track_from_playlist` takes a 0-based index in display order —
   * playlist_tracks.position is 1-based and goes sparse after removals.
   */
  async function removeFromPlaylist(e: Event, index: number, track: Track) {
    e.stopPropagation();
    if (!authState.canWrite || !selectedPlaylist) return;
    if (!(await askHuman(i18n.t('playlists.remove_track_confirm', { title: track.title, name: selectedPlaylist.name }), {
      title: i18n.t('playlists.remove_track'),
      okLabel: i18n.t('common.delete'),
      danger: true
    }))) return;
    removingIndex = index;
    try {
      await call('remove_track_from_playlist', {
        playlistId: selectedPlaylist.id,
        position: index,
      });
      await openPlaylist(selectedPlaylist);
    } catch (err) {
      error = String(err);
    } finally {
      removingIndex = null;
    }
  }

  async function handleCreatePlaylist(e: Event) {
    e.preventDefault();
    if (!authState.canWrite || !newPlaylistName.trim()) return;
    try {
      await call('create_playlist', {
        name: newPlaylistName.trim(),
        description: newPlaylistDesc.trim() || null,
        coverUrl: newPlaylistCover.trim() || null
      });
      showCreateModal = false;
      newPlaylistName = '';
      newPlaylistDesc = '';
      newPlaylistCover = '';
      await loadPlaylists();
    } catch (err) {
      console.error(err);
      toasts.error(String(err));
    }
  }

  async function handleDeletePlaylist() {
    if (!authState.canWrite || !selectedPlaylist) return;
    if (!(await askHuman(i18n.t('playlists.delete_confirm', { name: selectedPlaylist.name }), {
      title: i18n.t('playlists.delete_title'),
      okLabel: i18n.t('common.delete'),
      danger: true
    }))) return;
    try {
      await call('delete_playlist', { playlistId: selectedPlaylist.id });
      backToPlaylists();
    } catch (err) {
      console.error(err);
      toasts.error(String(err));
    }
  }

  function startEditPlaylist() {
    if (!authState.canWrite || !selectedPlaylist) return;
    isEditingPlaylist = true;
    editPlaylistName = selectedPlaylist.name;
    editPlaylistDesc = selectedPlaylist.description || '';
    editPlaylistCover = selectedPlaylist.raw_cover_url ?? '';
  }

  function cancelEditPlaylist() {
    isEditingPlaylist = false;
  }

  async function saveEditPlaylist() {
    if (!authState.canWrite || !selectedPlaylist) return;
    if (!editPlaylistName.trim()) {
      toasts.error(i18n.t('playlists.name_required'));
      return;
    }
    const rawCover = editPlaylistCover.trim();
    try {
      await call('update_playlist', {
        id: selectedPlaylist.id,
        name: editPlaylistName.trim(),
        description: editPlaylistDesc.trim() || null,
        coverUrl: rawCover || null
      });
      selectedPlaylist.name = editPlaylistName.trim();
      selectedPlaylist.description = editPlaylistDesc.trim() || null;
      selectedPlaylist.raw_cover_url = rawCover;
      selectedPlaylist.cover_url = resolveCoverUrl(rawCover) || '';
      isEditingPlaylist = false;
      loadPlaylists();
    } catch (err) {
      console.error(err);
      toasts.error(String(err));
    }
  }

  function extractPlaylistId(payload: unknown): string {
    if (typeof payload === 'string') return payload;
    if (payload && typeof payload === 'object') {
      const obj = payload as { playlistId?: unknown; playlist_id?: unknown };
      if (typeof obj.playlistId === 'string') return obj.playlistId;
      if (typeof obj.playlist_id === 'string') return obj.playlist_id;
    }
    return '';
  }

  onMount(() => {
    let mounted = true;
    let refreshTimer: ReturnType<typeof setTimeout> | null = null;
    let pendingWildcard = false;
    const pendingIds = new Set<string>();

    const runRefresh = async () => {
      const wildcard = pendingWildcard;
      const ids = Array.from(pendingIds);
      pendingWildcard = false;
      pendingIds.clear();

      await loadPlaylists();
      if (!mounted || !selectedPlaylist) return;

      const currentId = selectedPlaylist.id;
      const updated = playlists.find((p) => p.id === currentId);
      if (!updated) {
        selectedPlaylist = null;
        playlistTracks = [];
        isEditingPlaylist = false;
        return;
      }
      selectedPlaylist = updated;
      if (wildcard || ids.includes(currentId)) {
        try {
          const raw = (await call('get_playlist_tracks', { playlistId: currentId })) as any[];
          if (mounted && selectedPlaylist?.id === currentId) {
            playlistTracks = raw.map(mapRustTrack);
          }
        } catch (err) {
          console.error('Failed to reload playlist tracks:', err);
        }
      }
    };

    const scheduleRefresh = (targetId = '') => {
      if (!targetId) pendingWildcard = true;
      else pendingIds.add(targetId);
      if (refreshTimer) return;
      refreshTimer = setTimeout(() => {
        refreshTimer = null;
        void runRefresh();
      }, 60);
    };

    loadPlaylists();

    const track = <T,>(ev: string, fn: (e: { payload: T }) => void) =>
      subscribe<T>(ev, fn).then((u) => {
        if (!mounted) {
          try { u?.(); } catch {}
          return undefined;
        }
        return u;
      });

    const unlisteners = [
      track('playlist-updated', (e) => scheduleRefresh(extractPlaylistId(e.payload))),
      track('playlists_changed', () => scheduleRefresh('')),
      track('metadata_fixed', () => scheduleRefresh('')),
      track('library-updated', () => scheduleRefresh('')),
      track('audio-library-updated', () => scheduleRefresh('')),
      track('sse-resync', () => scheduleRefresh('')),
    ];

    return () => {
      mounted = false;
      if (refreshTimer) {
        clearTimeout(refreshTimer);
        refreshTimer = null;
      }
      for (const p of unlisteners) {
        p.then((f) => f?.()).catch(() => {});
      }
    };
  });
</script>

<svelte:window
  onkeydown={(e) => {
    if (e.key === 'Escape') {
      if (showCreateModal) showCreateModal = false;
      else if (isEditingPlaylist) cancelEditPlaylist();
    }
  }}
/>

<div class="playlists-view">
  {#if loading && !selectedPlaylist && playlists.length === 0}
    <div class="loading">{i18n.t('common.loading')}</div>
  {:else if error}
    <div class="error">
      {#if selectedPlaylist}
        <button type="button" class="icon-btn hover-scale press" aria-label={i18n.t('common.back')} onclick={backToPlaylists}>
          <ArrowLeft size={18} aria-hidden="true" />
        </button>
      {/if}
      <span>{error}</span>
      <button type="button" class="btn-secondary small" onclick={() => selectedPlaylist ? openPlaylist(selectedPlaylist) : loadPlaylists()}>
        {i18n.t('common.retry')}
      </button>
    </div>
  {:else if selectedPlaylist}
    <div class="playlist-details fade-in">
      <div class="detail-header">
        <button type="button" class="icon-btn hover-scale press" aria-label={i18n.t('common.back')} onclick={backToPlaylists}>
          <ArrowLeft size={18} aria-hidden="true" />
        </button>
        {#if covers.usable(selectedPlaylist.cover_url)}
          <img class="detail-cover" src={covers.usable(selectedPlaylist.cover_url)} alt="" loading="lazy" decoding="async" onerror={covers.handleError} />
        {:else}
          <div class="detail-cover placeholder" aria-hidden="true"><ListMusic size={36} /></div>
        {/if}
        <div class="meta">
          <span class="type">{i18n.t('playlists.type_label')}</span>
          {#if isEditingPlaylist}
            <input
              class="form-input edit-input"
              type="text"
              bind:value={editPlaylistName}
              aria-label={i18n.t('playlists.name')}
              placeholder={i18n.t('playlists.name_input_placeholder')}
              onkeydown={(e) => {
                if (e.isComposing || e.keyCode === 229) return;
                if (e.key === 'Enter') {
                  e.preventDefault();
                  saveEditPlaylist();
                } else if (e.key === 'Escape') {
                  e.preventDefault();
                  cancelEditPlaylist();
                }
              }}
            />
            <input
              class="form-input edit-input edit-input-sm"
              type="text"
              bind:value={editPlaylistCover}
              aria-label={i18n.t('playlists.cover_url')}
              placeholder={i18n.t('playlists.cover_input_placeholder')}
              onkeydown={(e) => {
                if (e.isComposing || e.keyCode === 229) return;
                if (e.key === 'Enter') {
                  e.preventDefault();
                  saveEditPlaylist();
                } else if (e.key === 'Escape') {
                  e.preventDefault();
                  cancelEditPlaylist();
                }
              }}
            />
            <textarea
              class="form-textarea edit-textarea"
              bind:value={editPlaylistDesc}
              aria-label={i18n.t('playlists.desc')}
              placeholder={i18n.t('playlists.desc_input_placeholder')}
              rows={2}
              onkeydown={(e) => {
                if (e.isComposing || e.keyCode === 229) return;
                if (e.key === 'Escape') {
                  e.preventDefault();
                  cancelEditPlaylist();
                }
              }}
            ></textarea>
          {:else}
            <h1 class="title">{selectedPlaylist.name}</h1>
            {#if selectedPlaylist.description}
              <p class="description">{selectedPlaylist.description}</p>
            {/if}
          {/if}
        </div>
        {#if authState.canWrite}
          <div class="actions">
            {#if isEditingPlaylist}
              <button type="button" class="icon-btn active hover-scale press" onclick={saveEditPlaylist} aria-label={i18n.t('common.save')} title={i18n.t('common.save')}>
                <Save size={18} aria-hidden="true" />
              </button>
              <button type="button" class="icon-btn hover-scale press" onclick={cancelEditPlaylist} aria-label={i18n.t('common.cancel')} title={i18n.t('common.cancel')}>
                <X size={18} aria-hidden="true" />
              </button>
            {:else}
              <button type="button" class="icon-btn hover-scale press" onclick={startEditPlaylist} aria-label={i18n.t('playlists.edit_title')} title={i18n.t('playlists.edit_title')}>
                <Pencil size={17} aria-hidden="true" />
              </button>
              <button type="button" class="icon-btn danger hover-scale press" onclick={handleDeletePlaylist} aria-label={i18n.t('playlists.delete_title')} title={i18n.t('playlists.delete_title')}>
                <Trash2 size={17} aria-hidden="true" />
              </button>
            {/if}
          </div>
        {/if}
      </div>
      
      <div class="track-list" class:has-tracks={playlistTracks.length > 0}>
        {#if playlistTracks.length === 0}
          <div class="empty-state-box">
            <div class="empty-state-icon"><ListMusic size={26} aria-hidden="true" /></div>
            <p>{i18n.t('playlists.empty_playlist')}</p>
          </div>
        {:else}
          {#each playlistTracks as track, index}
            <div
              class="track-row hover-lift"
              class:playing={audioState.currentTrack?.id === track.id}
              role="button"
              tabindex="0"
              onclick={() => playTrack(track)}
              onkeydown={(e) => {
                if (e.target !== e.currentTarget) return;
                if (e.key === 'Enter' || e.key === ' ') {
                  e.preventDefault();
                  e.stopPropagation();
                  playTrack(track);
                }
              }}
              oncontextmenu={(e) => openContextMenu(e, track)}
            >
              <div class="track-num">{index + 1}</div>
              <div class="track-cover">
                {#if covers.usable(track.cover)}
                  <img src={covers.usable(track.cover)} alt="" loading="lazy" decoding="async" onerror={covers.handleError} />
                {:else}
                  <div class="placeholder" aria-hidden="true"><Music size={18} /></div>
                {/if}
              </div>
              <div class="track-title-col">
                <span class="title">{track.title}</span>
                <span class="artist">{track.artist}</span>
              </div>
              <div class="track-duration">{track.duration}</div>
              {#if authState.canWrite}
                <button
                  type="button"
                  class="track-remove"
                  title={i18n.t('playlists.remove_track')}
                  aria-label={i18n.t('playlists.remove_track_confirm', { title: track.title, name: selectedPlaylist.name })}
                  disabled={removingIndex === index}
                  onclick={(e) => removeFromPlaylist(e, index, track)}
                >
                  <Minus size={16} aria-hidden="true" />
                </button>
              {/if}
            </div>
          {/each}
        {/if}
      </div>
    </div>
  {:else}
    <div class="header">
      <h1>{i18n.t('playlists.title')}</h1>
      {#if authState.canWrite}
        <button type="button" class="btn-primary hover-lift press" onclick={() => showCreateModal = true}>
          <Plus size={16} aria-hidden="true" /> {i18n.t('playlists.new')}
        </button>
      {/if}
    </div>
    
    {#if playlists.length === 0}
      <div class="empty-state-box">
        <div class="empty-state-icon"><ListMusic size={26} aria-hidden="true" /></div>
        <h3>{i18n.t('playlists.empty_title')}</h3>
        <p>{i18n.t('playlists.empty_desc')}</p>
      </div>
    {:else}
      <div class="playlists-grid">
        {#each playlists as playlist}
          <div
            class="playlist-card hover-lift press"
            role="button"
            tabindex="0"
            onclick={() => openPlaylist(playlist)}
            onkeydown={(e) => {
              if (e.target !== e.currentTarget) return;
              if (e.key === 'Enter' || e.key === ' ') {
                e.preventDefault();
                e.stopPropagation();
                openPlaylist(playlist);
              }
            }}
          >
            {#if covers.usable(playlist.cover_url)}
              <img class="playlist-cover" src={covers.usable(playlist.cover_url)} alt="" style="object-fit: cover;" loading="lazy" decoding="async" onerror={covers.handleError} />
            {:else}
              <div class="playlist-cover placeholder" aria-hidden="true"><ListMusic size={40} /></div>
            {/if}
            <div class="playlist-meta">
              <span class="playlist-name" title={playlist.name}>{playlist.name}</span>
            </div>
          </div>
        {/each}
      </div>
    {/if}
  {/if}

  {#if showCreateModal}
    <div use:portalToBody class="modal-backdrop fade-in" role="dialog" aria-modal="true" aria-labelledby="create-playlist-modal-title" tabindex="-1" onclick={(e) => { if (e.target === e.currentTarget) showCreateModal = false; }} onkeydown={(e) => { if (e.key === 'Escape') showCreateModal = false; }}>
      <div class="modal-content modal-surface pop-in">
        <div class="modal-head">
          <h2 id="create-playlist-modal-title">{i18n.t('playlists.create_title')}</h2>
          <button type="button" class="icon-btn small ghost" onclick={() => showCreateModal = false} aria-label={i18n.t('common.close')}>
            <X size={16} aria-hidden="true" />
          </button>
        </div>
        <form onsubmit={handleCreatePlaylist}>
          <div class="form-group">
            <label for="pname">{i18n.t('playlists.name')}</label>
            <input type="text" id="pname" class="form-input" bind:value={newPlaylistName} placeholder={i18n.t('playlists.name_placeholder')} required />
          </div>
          <div class="form-group">
            <label for="pdesc">{i18n.t('playlists.desc')}</label>
            <textarea id="pdesc" class="form-textarea" bind:value={newPlaylistDesc} placeholder={i18n.t('playlists.desc_placeholder')} rows="3"></textarea>
          </div>
          <div class="form-group">
            <label for="pcover">{i18n.t('playlists.cover_url')}</label>
            <input type="text" id="pcover" class="form-input" bind:value={newPlaylistCover} placeholder={i18n.t('playlists.cover_placeholder')} />
          </div>
          <div class="modal-actions">
            <button type="button" class="btn-secondary press" onclick={() => showCreateModal = false}>{i18n.t('common.cancel')}</button>
            <button type="submit" class="btn-primary press" disabled={!newPlaylistName.trim()}>{i18n.t('playlists.create_btn')}</button>
          </div>
        </form>
      </div>
    </div>
  {/if}
</div>

<style>
  .track-remove {
    display: flex;
    align-items: center;
    justify-content: center;
    width: 28px;
    height: 28px;
    margin-left: 8px;
    border: none;
    border-radius: 50%;
    background: transparent;
    color: var(--text-muted);
    cursor: pointer;
    opacity: 0;
    transition: opacity 0.15s ease, background 0.15s ease, color 0.15s ease;
  }
  .track-row:hover .track-remove,
  .track-row:focus-within .track-remove,
  .track-remove:focus-visible {
    opacity: 1;
  }
  .track-remove:hover:not(:disabled) {
    background: rgba(255, 107, 107, 0.15);
    color: #ff6b6b;
  }
  .track-remove:disabled {
    opacity: 0.4;
    cursor: default;
  }

  .playlists-view {
    padding: 28px 32px;
    height: 100%;
    overflow-y: auto;
    box-sizing: border-box;
    position: relative;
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

  .header h1 {
    margin: 0;
    font-size: 30px;
    font-weight: 800;
    letter-spacing: -0.03em;
    line-height: 1.15;
    color: var(--text-h);
  }

  .detail-header {
    display: flex;
    align-items: center;
    gap: 20px;
    padding: 20px 24px;
    border-radius: 16px;
    background: var(--glass-raised);
    border: 1px solid var(--glass-border);
    margin-bottom: 24px;
  }

  .detail-cover {
    width: 104px;
    height: 104px;
    border-radius: 12px;
    object-fit: cover;
    box-shadow: var(--shadow-soft);
    flex-shrink: 0;
  }

  .actions {
    display: flex;
    align-items: center;
    gap: 8px;
    flex-shrink: 0;
  }

  .playlists-grid {
    display: grid;
    grid-template-columns: repeat(auto-fill, minmax(172px, 1fr));
    gap: 20px;
  }

  .playlist-card {
    display: flex;
    flex-direction: column;
    gap: 12px;
    padding: 14px;
    border-radius: 14px;
    background: var(--glass-surface);
    border: 1px solid var(--glass-border);
    cursor: pointer;
    transition: transform 0.2s ease, background 0.2s ease, border-color 0.2s ease, box-shadow 0.2s ease;
  }

  .playlist-card:hover {
    background: rgba(255, 255, 255, 0.08);
    border-color: var(--glass-border-strong);
    box-shadow: var(--shadow-soft);
  }

  .playlist-cover {
    width: 100%;
    aspect-ratio: 1;
    border-radius: 10px;
    box-shadow: 0 4px 12px rgba(0, 0, 0, 0.3);
  }

  .placeholder {
    display: flex;
    align-items: center;
    justify-content: center;
    background: rgba(255, 255, 255, 0.05);
    border: 1px solid var(--glass-border);
    color: var(--text-muted);
  }

  .playlist-meta {
    display: flex;
    flex-direction: column;
    gap: 4px;
  }

  .playlist-name {
    font-weight: 600;
    color: var(--text-h);
    font-size: 14.5px;
    white-space: nowrap;
    overflow: hidden;
    text-overflow: ellipsis;
  }

  /* Detail View */
  .meta {
    display: flex;
    flex-direction: column;
    gap: 6px;
    flex: 1;
    min-width: 0;
  }

  .meta .type {
    font-size: 11px;
    font-weight: 700;
    text-transform: uppercase;
    letter-spacing: 0.1em;
    color: var(--accent);
  }

  .meta .title {
    font-size: 30px;
    font-weight: 800;
    margin: 0;
    color: var(--text-h);
    letter-spacing: -0.03em;
    line-height: 1.15;
  }
  
  .meta .edit-input {
    font-size: 18px;
    font-weight: 700;
    margin: 0;
    width: 100%;
  }

  .meta .description {
    color: var(--text-secondary);
    font-size: 13.5px;
    margin: 2px 0 0 0;
  }
  
  .meta .edit-textarea {
    font-size: 13.5px;
    margin: 0;
    width: 100%;
    resize: none;
  }

  .track-list {
    display: flex;
    flex-direction: column;
  }

  .track-list.has-tracks {
    border: 1px solid var(--glass-border);
    border-radius: 16px;
    background: var(--glass-raised);
    padding: 8px;
  }

  .track-row {
    display: grid;
    grid-template-columns: 36px 40px minmax(0, 1fr) 80px auto;
    align-items: center;
    gap: 14px;
    padding: 8px 14px;
    border-radius: 10px;
    border: 1px solid transparent;
    cursor: pointer;
    transition: background 0.2s, border-color 0.2s;
  }

  .track-row:hover {
    background: var(--glass-hover);
    border-color: var(--glass-border);
  }

  .track-row.playing {
    background: var(--accent-soft);
    border-color: var(--accent-border);
  }

  .track-row.playing .track-title-col .title,
  .track-row.playing .track-num {
    color: var(--accent);
  }

  .track-row.playing .track-title-col .artist {
    color: var(--accent);
    opacity: 0.85;
  }

  .track-num {
    color: var(--text-muted);
    font-variant-numeric: tabular-nums;
    font-size: 13px;
    text-align: right;
  }

  .track-cover img {
    width: 40px;
    height: 40px;
    border-radius: 6px;
    object-fit: cover;
    display: block;
  }

  .track-cover .placeholder {
    width: 40px;
    height: 40px;
    border-radius: 6px;
    background: rgba(255, 255, 255, 0.05);
  }

  .track-title-col {
    display: flex;
    flex-direction: column;
    gap: 2px;
    min-width: 0;
  }

  .track-title-col .title {
    color: var(--text-h);
    font-size: 14px;
    font-weight: 500;
    white-space: nowrap;
    overflow: hidden;
    text-overflow: ellipsis;
  }

  .track-title-col .artist {
    color: var(--text-secondary);
    font-size: 12px;
    white-space: nowrap;
    overflow: hidden;
    text-overflow: ellipsis;
  }

  .track-duration {
    text-align: right;
    color: var(--text-secondary);
    font-variant-numeric: tabular-nums;
    font-size: 13px;
  }

  /* Modal */
  .modal-backdrop {
    position: fixed;
    inset: 0;
    background: rgba(5, 6, 9, 0.72);
    backdrop-filter: blur(8px);
    -webkit-backdrop-filter: blur(8px);
    display: flex;
    align-items: center;
    align-items: safe center;
    justify-content: center;
    padding: 20px;
    overflow-y: auto;
    overscroll-behavior: contain;
    z-index: 9500;
  }

  .modal-content {
    width: 100%;
    max-width: 420px;
    max-height: min(88vh, 100%);
    max-block-size: min(88dvh, 100%);
    overflow-y: auto;
    overscroll-behavior: contain;
  }

  .form-group {
    margin-bottom: 14px;
    display: flex;
    flex-direction: column;
    gap: 6px;
  }

  .form-group label {
    font-size: 12.5px;
    font-weight: 600;
    color: var(--text-secondary);
  }

  .form-group textarea {
    resize: vertical;
  }

  .modal-actions {
    display: flex;
    justify-content: flex-end;
    gap: 10px;
    margin-top: 20px;
  }

  .meta .edit-input.edit-input-sm {
    font-size: 13.5px;
    font-weight: 500;
    padding: 8px 12px;
  }

  @container app-main (inline-size < 640px) {
    .playlists-view {
      padding: 18px 16px;
    }

    .detail-header {
      flex-wrap: wrap;
      padding: 16px;
      gap: 14px;
    }

    .detail-cover {
      width: 76px;
      height: 76px;
    }

    .meta .title {
      font-size: 24px;
    }

    .track-row {
      grid-template-columns: 24px 36px minmax(0, 1fr) auto auto;
      gap: 10px;
      padding: 8px 10px;
    }
  }

  @media (max-width: 720px) {
    .playlists-view {
      padding: 18px 16px;
    }

    .detail-header {
      flex-wrap: wrap;
      padding: 16px;
      gap: 14px;
    }

    .detail-cover {
      width: 76px;
      height: 76px;
    }

    .meta .title {
      font-size: 24px;
    }

    .track-row {
      grid-template-columns: 24px 36px minmax(0, 1fr) auto auto;
      gap: 10px;
      padding: 8px 10px;
    }

    .modal-backdrop {
      padding: 12px;
    }
  }
</style>
