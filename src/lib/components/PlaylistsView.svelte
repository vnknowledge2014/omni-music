<script lang="ts">
  import { askHuman } from '../dialogs.svelte.ts'
  import { call, subscribe } from '../backend'
  import { toasts } from '../toastState.svelte.ts';
  import { onMount, onDestroy } from 'svelte';
  import { ListMusic, ArrowLeft, Plus, Trash2, Pencil, Save, X, Minus } from '@lucide/svelte';
  import { audioState, mapRustTrack, resolveCoverUrl, type Track } from '../audio.svelte.ts';
  import { openContextMenu } from '../contextMenu.svelte.ts';

  interface Playlist {
    id: string;
    name: string;
    description: string | null;
    cover_url: string;
    created_at: number;
  }

  let playlists: Playlist[] = $state([]);
  let selectedPlaylist: Playlist | null = $state(null);
  let playlistTracks: Track[] = $state([]);
  let loading = $state(false);
  let error = $state('');
  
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
    try {
      // Covers are stored as `asset://localhost/...`, which the webview cannot
      // load directly — resolve them like every other view does.
      const rawPlaylists = (await call('get_playlists')) as Playlist[];
      playlists = rawPlaylists.map((p) => ({
        ...p,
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
    if (!selectedPlaylist) return;
    if (!(await askHuman(`Xoá "${track.title}" khỏi playlist "${selectedPlaylist.name}"?`, { title: 'Xoá khỏi playlist', okLabel: 'Xoá', danger: true }))) return;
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
    if (!newPlaylistName.trim()) return;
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
    if (!selectedPlaylist) return;
    if (!(await askHuman(`Xoá playlist "${selectedPlaylist.name}"?`, { title: 'Xoá playlist', okLabel: 'Xoá', danger: true }))) return;
    try {
      await call('delete_playlist', { playlistId: selectedPlaylist.id });
      backToPlaylists();
    } catch (err) {
      console.error(err);
      toasts.error(String(err));
    }
  }

  function startEditPlaylist() {
    if (!selectedPlaylist) return;
    isEditingPlaylist = true;
    editPlaylistName = selectedPlaylist.name;
    editPlaylistDesc = selectedPlaylist.description || '';
    editPlaylistCover = selectedPlaylist.cover_url || '';
  }

  function cancelEditPlaylist() {
    isEditingPlaylist = false;
  }

  async function saveEditPlaylist() {
    if (!selectedPlaylist) return;
    if (!editPlaylistName.trim()) {
      toasts.error("Tên playlist không được để trống");
      return;
    }
    try {
      await call('update_playlist', {
        id: selectedPlaylist.id,
        name: editPlaylistName.trim(),
        description: editPlaylistDesc.trim() || null,
        coverUrl: editPlaylistCover.trim() || null
      });
      selectedPlaylist.name = editPlaylistName.trim();
      selectedPlaylist.description = editPlaylistDesc.trim() || null;
      selectedPlaylist.cover_url = editPlaylistCover.trim() || '';
      isEditingPlaylist = false;
      loadPlaylists();
    } catch (err) {
      console.error(err);
      toasts.error(String(err));
    }
  }

  onMount(() => {
    loadPlaylists();
    
    const unlistenPlaylist = subscribe('playlist-updated', async (e) => {
      const updatedId = e.payload as string;
      await loadPlaylists();
      // If we are currently viewing the updated playlist, update selectedPlaylist
      if (selectedPlaylist && selectedPlaylist.id === updatedId) {
        const updated = playlists.find(p => p.id === updatedId);
        if (updated) {
          selectedPlaylist = updated;
        }
      }
    });

    const unlistenMeta = subscribe('metadata_fixed', async () => {
      await loadPlaylists();
      if (selectedPlaylist) {
        await openPlaylist(selectedPlaylist);
      }
    });

      return () => {
        // Return the inner promise so a rejected unlisten() is caught here
        // instead of escaping as an unhandled rejection.
        unlistenPlaylist.then((f) => f?.()).catch(() => {});
        unlistenMeta.then((f) => f?.()).catch(() => {});
      };
  });
</script>

<div class="playlists-view">
  {#if loading && !selectedPlaylist && playlists.length === 0}
    <div class="loading">Loading...</div>
  {:else if error}
    <div class="error">{error}</div>
  {:else if selectedPlaylist}
    <div class="playlist-details fade-in">
      <div class="header">
        <button class="icon-btn hover-scale press" aria-label="Back" onclick={backToPlaylists}>
          <ArrowLeft size={24} />
        </button>
        {#if selectedPlaylist.cover_url}
          <img class="detail-cover" src={selectedPlaylist.cover_url} alt="" />
        {:else}
          <div class="detail-cover placeholder"><ListMusic size={40} /></div>
        {/if}
        <div class="meta">
          <span class="type">Playlist</span>
          {#if isEditingPlaylist}
            <input class="edit-input" type="text" bind:value={editPlaylistName} placeholder="Playlist name" />
            <input class="edit-input" type="text" bind:value={editPlaylistCover} placeholder="Cover image URL" />
            <textarea class="edit-textarea" bind:value={editPlaylistDesc} placeholder="Description (optional)" rows={2}></textarea>
          {:else}
            <h1 class="title">{selectedPlaylist.name}</h1>
            {#if selectedPlaylist.description}
              <p class="description">{selectedPlaylist.description}</p>
            {/if}
          {/if}
        </div>
        <div class="actions">
          {#if isEditingPlaylist}
            <button class="icon-btn hover-scale press" onclick={saveEditPlaylist} title="Save">
              <Save size={20} />
            </button>
            <button class="icon-btn hover-scale press" onclick={cancelEditPlaylist} title="Cancel">
              <X size={20} />
            </button>
          {:else}
            <button class="icon-btn hover-scale press" onclick={startEditPlaylist} title="Edit Playlist">
              <Pencil size={20} />
            </button>
            <button class="icon-btn danger hover-scale press" onclick={handleDeletePlaylist} title="Delete Playlist">
              <Trash2 size={20} />
            </button>
          {/if}
        </div>
      </div>
      
      <div class="track-list">
        {#if playlistTracks.length === 0}
          <div class="empty-state">
            <ListMusic size={48} />
            <p>This playlist is empty.</p>
          </div>
        {:else}
          {#each playlistTracks as track, index}
            <div class="track-row hover-lift" role="button" tabindex="0" onclick={() => playTrack(track)} onkeydown={(e) => { if (e.key === 'Enter' || e.key === ' ') playTrack(track); }} oncontextmenu={(e) => openContextMenu(e, track)}>
              <div class="track-num">{index + 1}</div>
              <div class="track-cover">
                {#if track.cover}
                  <img src={track.cover} alt="" />
                {:else}
                  <div class="placeholder"><ListMusic size={20} /></div>
                {/if}
              </div>
              <div class="track-title-col">
                <span class="title">{track.title}</span>
                <span class="artist">{track.artist}</span>
              </div>
              <div class="track-duration">{track.duration}</div>
              <button
                class="track-remove"
                title="Xoá khỏi playlist"
                aria-label="Xoá {track.title} khỏi playlist"
                disabled={removingIndex === index}
                onclick={(e) => removeFromPlaylist(e, index, track)}
              >
                <Minus size={16} />
              </button>
            </div>
          {/each}
        {/if}
      </div>
    </div>
  {:else}
    <div class="header">
      <h1>Playlists</h1>
      <button class="btn-primary hover-lift press" onclick={() => showCreateModal = true}>
        <Plus size={18} /> New Playlist
      </button>
    </div>
    
    {#if playlists.length === 0}
      <div class="empty-state">
        <ListMusic size={64} />
        <h2>No playlists yet</h2>
        <p>Create one to start organizing your music.</p>
      </div>
    {:else}
      <div class="playlists-grid">
        {#each playlists as playlist}
          <div class="playlist-card hover-lift press" role="button" tabindex="0" onclick={() => openPlaylist(playlist)} onkeydown={(e) => { if (e.key === 'Enter' || e.key === ' ') openPlaylist(playlist); }}>
            {#if playlist.cover_url}
              <img class="playlist-cover" src={playlist.cover_url} alt="" style="object-fit: cover;" />
            {:else}
              <div class="playlist-cover placeholder"><ListMusic size={48} /></div>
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
    <div class="modal-backdrop fade-in" role="dialog" aria-modal="true" tabindex="-1" onclick={(e) => { if (e.target === e.currentTarget) showCreateModal = false; }} onkeydown={(e) => { if (e.key === 'Escape') showCreateModal = false; }}>
      <div class="modal-content glass pop-in">
        <h2>Create Playlist</h2>
        <form onsubmit={handleCreatePlaylist}>
          <div class="form-group">
            <label for="pname">Name</label>
            <input type="text" id="pname" bind:value={newPlaylistName} placeholder="My Awesome Playlist" required />
          </div>
          <div class="form-group">
            <label for="pdesc">Description</label>
            <textarea id="pdesc" bind:value={newPlaylistDesc} placeholder="Optional description..." rows="3"></textarea>
          </div>
          <div class="form-group">
            <label for="pcover">Cover URL</label>
            <input type="text" id="pcover" bind:value={newPlaylistCover} placeholder="Optional image URL..." />
          </div>
          <div class="modal-actions">
            <button type="button" class="btn-secondary press" onclick={() => showCreateModal = false}>Cancel</button>
            <button type="submit" class="btn-primary press" disabled={!newPlaylistName.trim()}>Create</button>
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
    padding: 24px 32px;
    height: 100%;
    overflow-y: auto;
    box-sizing: border-box;
    position: relative;
  }

  .header {
    display: flex;
    align-items: center;
    gap: 24px;
    margin-bottom: 32px;
  }

  .detail-cover {
    width: 120px;
    height: 120px;
    border-radius: 8px;
    object-fit: cover;
    box-shadow: var(--shadow-soft);
    flex-shrink: 0;
  }

  .header h1 {
    margin: 0;
    font-size: 32px;
    font-weight: 800;
    letter-spacing: -0.02em;
    color: var(--text-h);
    flex: 1;
  }

  .btn-primary {
    background: var(--accent);
    color: #000;
    border: none;
    border-radius: 999px;
    padding: 10px 20px;
    font-weight: 700;
    font-size: 14px;
    cursor: pointer;
    display: flex;
    align-items: center;
    gap: 8px;
    box-shadow: var(--shadow-soft);
  }

  .btn-primary:hover:not(:disabled) {
    background: #2bf07a;
  }
  
  .btn-primary:disabled {
    opacity: 0.5;
    cursor: not-allowed;
  }

  .btn-secondary {
    background: transparent;
    color: var(--text-primary);
    border: 1px solid var(--glass-border);
    border-radius: 999px;
    padding: 10px 20px;
    font-weight: 600;
    font-size: 14px;
    cursor: pointer;
  }
  
  .btn-secondary:hover {
    background: rgba(255, 255, 255, 0.05);
  }

  .icon-btn {
    background: transparent;
    border: none;
    color: var(--text-secondary);
    cursor: pointer;
    display: flex;
    align-items: center;
    justify-content: center;
    width: 40px;
    height: 40px;
    border-radius: 50%;
    transition: color 0.2s, background 0.2s;
  }

  .icon-btn:hover {
    color: var(--text-h);
    background: var(--glass-raised);
  }
  
  .icon-btn.danger:hover {
    color: #ff6b6b;
    background: rgba(255, 107, 107, 0.1);
  }

  .playlists-grid {
    display: grid;
    grid-template-columns: repeat(auto-fill, minmax(160px, 1fr));
    gap: 24px;
  }

  .playlist-card {
    display: flex;
    flex-direction: column;
    gap: 12px;
    padding: 16px;
    border-radius: 12px;
    background: var(--glass-surface);
    border: 1px solid var(--glass-border);
    cursor: pointer;
    transition: transform 0.2s ease, background 0.2s ease, box-shadow 0.2s ease;
  }

  .playlist-card:hover {
    background: var(--glass-raised);
    box-shadow: var(--shadow-soft);
  }

  .playlist-cover {
    width: 100%;
    aspect-ratio: 1;
    border-radius: 8px;
    box-shadow: 0 4px 12px rgba(0,0,0,0.3);
  }

  .placeholder {
    display: flex;
    align-items: center;
    justify-content: center;
    background: rgba(255, 255, 255, 0.05);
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
    font-size: 15px;
    white-space: nowrap;
    overflow: hidden;
    text-overflow: ellipsis;
  }

  /* Detail View */
  .meta {
    display: flex;
    flex-direction: column;
    gap: 8px;
    flex: 1;
  }

  .meta .type {
    font-size: 12px;
    font-weight: 700;
    text-transform: uppercase;
    letter-spacing: 0.1em;
    color: var(--text-secondary);
  }

  .meta .title {
    font-size: 48px;
    font-weight: 900;
    margin: 0;
    color: var(--text-h);
    letter-spacing: -0.02em;
    line-height: 1.1;
  }
  
  .meta .edit-input {
    font-size: 48px;
    font-weight: 900;
    margin: 0 0 10px 0;
    color: var(--text-h);
    letter-spacing: -0.02em;
    line-height: 1.1;
    background: rgba(255, 255, 255, 0.1);
    border: 1px solid rgba(255, 255, 255, 0.2);
    border-radius: 8px;
    padding: 4px 10px;
    outline: none;
    width: 100%;
    font-family: inherit;
  }
  
  .meta .edit-input:focus {
    border-color: var(--accent);
  }

  .meta .description {
    color: var(--text-secondary);
    font-size: 15px;
    margin: 10px 0 0 0;
    opacity: 0.8;
  }
  
  .meta .edit-textarea {
    color: var(--text-primary);
    font-size: 15px;
    margin: 0;
    background: rgba(255, 255, 255, 0.1);
    border: 1px solid rgba(255, 255, 255, 0.2);
    border-radius: 8px;
    padding: 8px 10px;
    outline: none;
    width: 100%;
    resize: none;
    font-family: inherit;
  }
  
  .meta .edit-textarea:focus {
    border-color: var(--accent);
  }

  .track-list {
    margin-top: 32px;
    display: flex;
    flex-direction: column;
  }

  .track-row {
    display: grid;
    grid-template-columns: 40px 48px 1fr 60px;
    align-items: center;
    gap: 16px;
    padding: 10px 16px;
    border-radius: 8px;
    border: 1px solid transparent;
    cursor: pointer;
    transition: background 0.2s, border-color 0.2s;
  }

  .track-row:hover {
    background: var(--glass-raised);
    border-color: var(--glass-border);
  }

  .track-num {
    color: var(--text-muted);
    font-variant-numeric: tabular-nums;
  }

  .track-cover img {
    width: 48px;
    height: 48px;
    border-radius: 4px;
    object-fit: cover;
  }

  .track-cover .placeholder {
    width: 48px;
    height: 48px;
    border-radius: 4px;
    background: rgba(255, 255, 255, 0.05);
  }

  .track-title-col {
    display: flex;
    flex-direction: column;
    gap: 4px;
  }

  .track-title-col .title {
    color: var(--text-h);
    font-weight: 500;
  }

  .track-title-col .artist {
    color: var(--text-secondary);
    font-size: 13px;
  }

  .track-duration {
    text-align: right;
    color: var(--text-secondary);
    font-variant-numeric: tabular-nums;
    font-size: 13px;
  }

  .empty-state {
    display: flex;
    flex-direction: column;
    align-items: center;
    justify-content: center;
    padding: 64px 24px;
    color: var(--text-secondary);
    text-align: center;
  }

  .empty-state h2 {
    color: var(--text-h);
    margin: 16px 0 8px;
  }

  /* Modal */
  .modal-backdrop {
    position: fixed;
    top: 0;
    left: 0;
    width: 100%;
    height: 100%;
    background: rgba(0, 0, 0, 0.6);
    backdrop-filter: blur(4px);
    display: flex;
    align-items: center;
    justify-content: center;
    z-index: 1000;
  }

  .modal-content {
    background: var(--glass-surface);
    border: 1px solid var(--glass-border);
    padding: 32px;
    border-radius: 16px;
    width: 100%;
    max-width: 400px;
    box-shadow: 0 16px 48px rgba(0,0,0,0.4);
  }

  .modal-content h2 {
    margin: 0 0 24px;
    color: var(--text-h);
  }

  .form-group {
    margin-bottom: 20px;
    display: flex;
    flex-direction: column;
    gap: 8px;
  }

  .form-group label {
    font-size: 13px;
    font-weight: 600;
    color: var(--text-secondary);
  }

  .form-group input, .form-group textarea {
    background: rgba(255,255,255,0.05);
    border: 1px solid var(--glass-border);
    border-radius: 8px;
    padding: 12px;
    color: var(--text-primary);
    font-family: inherit;
    font-size: 14px;
    outline: none;
    transition: border-color 0.2s, background 0.2s;
  }
  
  .form-group textarea {
    resize: vertical;
  }

  .form-group input:focus, .form-group textarea:focus {
    border-color: var(--accent);
    background: rgba(255,255,255,0.08);
  }

  .modal-actions {
    display: flex;
    justify-content: flex-end;
    gap: 12px;
    margin-top: 32px;
  }
</style>
