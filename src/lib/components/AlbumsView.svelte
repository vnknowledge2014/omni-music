<script lang="ts">
  import { call, subscribe } from '../backend'
  import { onMount, onDestroy } from 'svelte';
  import { Music, ArrowLeft, Play } from '@lucide/svelte';
  import { audioState, mapRustTrack, type Track, resolveCoverUrl } from '../audio.svelte.ts';
  import { openContextMenu } from '../contextMenu.svelte.ts';

  interface Album {
    id: string;
    title: string;
    artist_id: string;
    artist_name: string;
    year: number | null;
    cover_url: string;
  }

  let albums: Album[] = $state([]);
  let selectedAlbum: Album | null = $state(null);
  let albumTracks: Track[] = $state([]);
  let loading = $state(false);
  let error = $state('');

  async function loadAlbums() {
    loading = true;
    try {
      const rawAlbums = (await call('get_albums')) as Album[];
      albums = rawAlbums.map(a => ({...a, cover_url: resolveCoverUrl(a.cover_url) || ''}));
    } catch (err) {
      error = String(err);
    } finally {
      loading = false;
    }
  }

  async function openAlbum(album: Album) {
    loading = true;
    selectedAlbum = album;
    try {
      const raw = (await call('get_album_tracks', { albumId: album.id })) as any[];
      albumTracks = raw.map(mapRustTrack);
    } catch (err) {
      error = String(err);
    } finally {
      loading = false;
    }
  }

  function backToAlbums() {
    selectedAlbum = null;
    albumTracks = [];
  }

  function playTrack(track: Track) {
    audioState.playTrack(track, albumTracks);
  }

  onMount(() => {
    loadAlbums();
    const unlistenMeta = subscribe('metadata_fixed', async () => {
      await loadAlbums();
      if (selectedAlbum) {
        await openAlbum(selectedAlbum);
      }
    });
    return () => {
      unlistenMeta.then((f) => f?.()).catch(() => {});
    };
  });
</script>

<div class="albums-view">
  {#if loading}
    <div class="loading">Loading...</div>
  {:else if error}
    <div class="error">{error}</div>
  {:else if selectedAlbum}
    <div class="album-details fade-in">
      <div class="header">
        <button class="icon-btn hover-scale press" aria-label="Back" onclick={backToAlbums}>
          <ArrowLeft size={24} />
        </button>
        <div class="album-info">
          {#if selectedAlbum.cover_url}
            <img src={selectedAlbum.cover_url} alt={selectedAlbum.title} class="album-cover-large" />
          {:else}
            <div class="album-cover-large placeholder"><Music size={48} /></div>
          {/if}
          <div class="meta">
            <span class="type">Album</span>
            <h1 class="title">{selectedAlbum.title}</h1>
            <span class="artist">{selectedAlbum.artist_name} {#if selectedAlbum.year}• {selectedAlbum.year}{/if}</span>
          </div>
        </div>
      </div>
      
      <div class="track-list">
        {#each albumTracks as track, index}
          <div class="track-row hover-lift" role="button" tabindex="0" onclick={() => playTrack(track)} onkeydown={(e) => { if (e.key === 'Enter' || e.key === ' ') playTrack(track); }} oncontextmenu={(e) => openContextMenu(e, track)}>
            <div class="track-num">{index + 1}</div>
            <div class="track-title-col">
              <span class="title">{track.title}</span>
              <span class="artist">{track.artist}</span>
            </div>
            <div class="track-duration">{track.duration}</div>
          </div>
        {/each}
      </div>
    </div>
  {:else}
    <div class="header">
      <h1>Albums</h1>
    </div>
    <div class="albums-grid">
      {#each albums as album}
        <div class="album-card hover-lift press" role="button" tabindex="0" onclick={() => openAlbum(album)} onkeydown={(e) => { if (e.key === 'Enter' || e.key === ' ') openAlbum(album); }}>
          {#if album.cover_url}
            <img src={album.cover_url} alt={album.title} class="album-cover" />
          {:else}
            <div class="album-cover placeholder"><Music size={32} /></div>
          {/if}
          <div class="album-meta">
            <span class="album-title" title={album.title}>{album.title}</span>
            <span class="album-artist" title={album.artist_name}>{album.artist_name}</span>
          </div>
        </div>
      {/each}
    </div>
  {/if}
</div>

<style>
  .albums-view {
    padding: 24px 32px;
    height: 100%;
    overflow-y: auto;
    box-sizing: border-box;
  }

  .header {
    display: flex;
    align-items: center;
    gap: 24px;
    margin-bottom: 32px;
  }

  .header h1 {
    margin: 0;
    font-size: 32px;
    font-weight: 800;
    letter-spacing: -0.02em;
    color: var(--text-h);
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

  .albums-grid {
    display: grid;
    grid-template-columns: repeat(auto-fill, minmax(160px, 1fr));
    gap: 24px;
  }

  .album-card {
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

  .album-card:hover {
    background: var(--glass-raised);
    box-shadow: var(--shadow-soft);
  }

  .album-cover {
    width: 100%;
    aspect-ratio: 1;
    border-radius: 8px;
    object-fit: cover;
    box-shadow: 0 4px 12px rgba(0,0,0,0.3);
  }

  .placeholder {
    display: flex;
    align-items: center;
    justify-content: center;
    background: rgba(255, 255, 255, 0.05);
    color: var(--text-muted);
  }

  .album-meta {
    display: flex;
    flex-direction: column;
    gap: 4px;
  }

  .album-title {
    font-weight: 600;
    color: var(--text-h);
    font-size: 14px;
    white-space: nowrap;
    overflow: hidden;
    text-overflow: ellipsis;
  }

  .album-artist {
    font-size: 13px;
    color: var(--text-secondary);
    white-space: nowrap;
    overflow: hidden;
    text-overflow: ellipsis;
  }

  /* Detail View */
  .album-info {
    display: flex;
    align-items: flex-end;
    gap: 24px;
  }

  .album-cover-large {
    width: 180px;
    height: 180px;
    border-radius: 12px;
    object-fit: cover;
    box-shadow: 0 8px 24px rgba(0,0,0,0.4);
  }

  .meta {
    display: flex;
    flex-direction: column;
    gap: 8px;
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
    line-height: 1.1;
    color: var(--text-h);
    margin: 0;
  }

  .meta .artist {
    font-size: 14px;
    font-weight: 600;
    color: var(--text-primary);
  }

  .track-list {
    margin-top: 32px;
    display: flex;
    flex-direction: column;
  }

  .track-row {
    display: grid;
    grid-template-columns: 40px 1fr 60px;
    align-items: center;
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
</style>
