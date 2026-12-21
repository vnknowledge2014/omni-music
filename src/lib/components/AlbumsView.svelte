<script lang="ts">
  import { call, subscribe } from '../backend'
  import { onMount } from 'svelte';
  import { Music, ArrowLeft } from '@lucide/svelte';
  import { audioState, mapRustTrack, type Track, resolveCoverUrl } from '../audio.svelte.ts';
  import { createBrokenImageTracker } from '../brokenImages.svelte.ts';
  import { openContextMenu } from '../contextMenu.svelte.ts';
  import { i18n } from '../i18n/index.svelte.ts';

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
  const covers = createBrokenImageTracker();

  async function loadAlbums() {
    loading = true;
    error = '';
    covers.reset();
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
    error = '';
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
    error = '';
    selectedAlbum = null;
    albumTracks = [];
  }

  function playTrack(track: Track) {
    audioState.playTrack(track, albumTracks);
  }

  onMount(() => {
    let mounted = true;
    let reloadTimer: ReturnType<typeof setTimeout> | null = null;
    const runReload = async () => {
      await loadAlbums();
      if (!mounted || !selectedAlbum) return;
      const fresh = albums.find((a) => a.id === selectedAlbum?.id);
      if (!fresh) {
        backToAlbums();
      } else {
        await openAlbum(fresh);
      }
    };
    const scheduleReload = () => {
      if (reloadTimer) return;
      reloadTimer = setTimeout(() => {
        reloadTimer = null;
        if (mounted) void runReload();
      }, 100);
    };
    const track = (ev: string) =>
      subscribe(ev, scheduleReload).then((u) => {
        if (!mounted) {
          try { u?.(); } catch {}
          return undefined;
        }
        return u;
      });

    loadAlbums();
    const unlisteners = [
      track('metadata_fixed'),
      track('library-updated'),
      track('audio-library-updated'),
      track('sse-resync'),
    ];
    return () => {
      mounted = false;
      if (reloadTimer) {
        clearTimeout(reloadTimer);
        reloadTimer = null;
      }
      for (const p of unlisteners) {
        p.then((f) => f?.()).catch(() => {});
      }
    };
  });
</script>

<div class="albums-view">
  {#if loading}
    <div class="loading">{i18n.t('common.loading')}</div>
  {:else if error}
    <div class="error">
      {#if selectedAlbum}
        <button type="button" class="icon-btn hover-scale press" aria-label={i18n.t('common.back')} onclick={backToAlbums}>
          <ArrowLeft size={18} aria-hidden="true" />
        </button>
      {/if}
      <span>{error}</span>
      <button type="button" class="btn-secondary small" onclick={() => selectedAlbum ? openAlbum(selectedAlbum) : loadAlbums()}>
        {i18n.t('common.retry')}
      </button>
    </div>
  {:else if selectedAlbum}
    <div class="album-details fade-in">
      <div class="detail-header">
        <button type="button" class="icon-btn hover-scale press" aria-label={i18n.t('common.back')} onclick={backToAlbums}>
          <ArrowLeft size={18} aria-hidden="true" />
        </button>
        <div class="album-info">
          {#if covers.usable(selectedAlbum.cover_url)}
            <img src={covers.usable(selectedAlbum.cover_url)} alt={selectedAlbum.title} class="album-cover-large" loading="lazy" decoding="async" onerror={covers.handleError} />
          {:else}
            <div class="album-cover-large placeholder" aria-hidden="true"><Music size={36} /></div>
          {/if}
          <div class="meta">
            <span class="type">{i18n.t('views.album_singular')}</span>
            <h1 class="title">{selectedAlbum.title}</h1>
            <span class="artist">{selectedAlbum.artist_name} {#if selectedAlbum.year}• {selectedAlbum.year}{/if}</span>
          </div>
        </div>
      </div>
      
      <div class="track-list" class:has-tracks={albumTracks.length > 0}>
        {#each albumTracks as track, index}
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
      <h1>{i18n.t('sidebar.albums')}</h1>
    </div>
    {#if albums.length === 0}
      <div class="empty-state-box">
        <div class="empty-state-icon"><Music size={26} aria-hidden="true" /></div>
        <p>{i18n.t('main.no_tracks')}</p>
      </div>
    {:else}
      <div class="albums-grid">
        {#each albums as album}
          <div
            class="album-card hover-lift press"
            role="button"
            tabindex="0"
            onclick={() => openAlbum(album)}
            onkeydown={(e) => {
              if (e.target !== e.currentTarget) return;
              if (e.key === 'Enter' || e.key === ' ') {
                e.preventDefault();
                e.stopPropagation();
                openAlbum(album);
              }
            }}
          >
            {#if covers.usable(album.cover_url)}
              <img src={covers.usable(album.cover_url)} alt={album.title} class="album-cover" loading="lazy" decoding="async" onerror={covers.handleError} />
            {:else}
              <div class="album-cover placeholder" aria-hidden="true"><Music size={34} /></div>
            {/if}
            <div class="album-meta">
              <span class="album-title" title={album.title}>{album.title}</span>
              <span class="album-artist" title={album.artist_name}>{album.artist_name}</span>
            </div>
          </div>
        {/each}
      </div>
    {/if}
  {/if}
</div>

<style>
  .albums-view {
    padding: 28px 32px;
    height: 100%;
    overflow-y: auto;
    box-sizing: border-box;
  }

  .header {
    display: flex;
    align-items: center;
    align-items: safe center;
    justify-content: space-between;
    gap: 16px;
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

  .albums-grid {
    display: grid;
    grid-template-columns: repeat(auto-fill, minmax(172px, 1fr));
    gap: 20px;
  }

  .album-card {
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

  .album-card:hover {
    background: rgba(255, 255, 255, 0.08);
    border-color: var(--glass-border-strong);
    box-shadow: var(--shadow-soft);
  }

  .album-cover {
    width: 100%;
    aspect-ratio: 1;
    border-radius: 10px;
    object-fit: cover;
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

  .album-meta {
    display: flex;
    flex-direction: column;
    gap: 4px;
  }

  .album-title {
    font-weight: 600;
    color: var(--text-h);
    font-size: 14.5px;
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
    align-items: center;
    gap: 20px;
    min-width: 0;
  }

  .album-cover-large {
    width: 104px;
    height: 104px;
    border-radius: 12px;
    object-fit: cover;
    box-shadow: 0 8px 24px rgba(0, 0, 0, 0.35);
    flex-shrink: 0;
  }

  .meta {
    display: flex;
    flex-direction: column;
    gap: 4px;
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
    letter-spacing: -0.03em;
    line-height: 1.15;
    color: var(--text-h);
    margin: 0;
  }

  .meta .artist {
    font-size: 13.5px;
    font-weight: 500;
    color: var(--text-secondary);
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
    grid-template-columns: 36px minmax(0, 1fr) 80px;
    align-items: center;
    gap: 14px;
    padding: 10px 14px;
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

  @container app-main (inline-size < 640px) {
    .albums-view {
      padding: 18px 16px;
    }

    .detail-header {
      align-items: flex-start;
      padding: 16px;
      gap: 14px;
    }

    .album-info {
      flex-direction: column;
      align-items: flex-start;
      gap: 14px;
    }

    .album-cover-large {
      width: 84px;
      height: 84px;
    }

    .meta .title {
      font-size: 24px;
    }

    .track-row {
      grid-template-columns: 24px minmax(0, 1fr) auto;
      gap: 10px;
      padding: 8px 10px;
    }
  }

  @media (max-width: 720px) {
    .albums-view {
      padding: 18px 16px;
    }

    .detail-header {
      align-items: flex-start;
      padding: 16px;
      gap: 14px;
    }

    .album-info {
      flex-direction: column;
      align-items: flex-start;
      gap: 14px;
    }

    .album-cover-large {
      width: 84px;
      height: 84px;
    }

    .meta .title {
      font-size: 24px;
    }

    .track-row {
      grid-template-columns: 24px minmax(0, 1fr) auto;
      gap: 10px;
      padding: 8px 10px;
    }
  }
</style>
