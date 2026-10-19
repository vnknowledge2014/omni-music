<script lang="ts">
  import { call, subscribe } from '../backend'
  import { Heart, ArrowLeft, Play, Music } from '@lucide/svelte';
  import { audioState, mapRustTrack, type Track } from '../audio.svelte.ts';
  import { onMount, onDestroy } from 'svelte';
  import VirtualList from './VirtualList.svelte';
  import { openContextMenu } from '../contextMenu.svelte.ts';

  let tracks: Track[] = $state([]);
  let isLoading = $state(true);

  async function loadFavorites() {
    try {
      const raw = (await call('get_favorite_tracks')) as any[];
      tracks = raw.map(mapRustTrack);
    } catch (e) {
      console.error('Failed to load favorite tracks', e);
    } finally {
      isLoading = false;
    }
  }

  onMount(() => {
    loadFavorites();
    // A heart tapped on the phone, in the browser, or by the assistant has to
    // show up here too — this list used to refresh only for whoever tapped it.
    const unlistenFav = subscribe('favorites-updated', () => {
      loadFavorites();
    });
    const unlistenMeta = subscribe('metadata_fixed', async () => {
      await loadFavorites();
    });
    return () => {
      unlistenFav.then((f) => f?.()).catch(() => {});
      unlistenMeta.then((f) => f?.()).catch(() => {});
    };
  });

  function playFavorite(track: Track) {
    audioState.playTrack(track, tracks);
  }

  function handleRightClick(e: MouseEvent, track: Track) {
    e.preventDefault();
    openContextMenu(e, track);
  }
</script>

<div class="favorites-view">
  <div class="header">
    <div class="header-content">
      <div class="icon-container glass">
        <Heart size="48" color="#ff4757" fill="#ff4757" />
      </div>
      <div class="meta">
        <span class="type">Playlist</span>
        <h1 class="title">Liked Songs</h1>
        <p class="description">{tracks.length} songs</p>
      </div>
    </div>
    
    <div class="actions">
      <button 
        class="play-btn-large hover-scale press" 
        aria-label="Play Liked Songs"
        disabled={tracks.length === 0}
        onclick={() => tracks.length > 0 && playFavorite(tracks[0])}
      >
        <Play fill="black" size="24" color="black" style="margin-left: 4px;" />
      </button>
    </div>
  </div>

  <div class="track-list-header">
    <div class="col-title">Title</div>
    <div class="col-album">Album</div>
    <div class="col-duration">Time</div>
  </div>

  <div class="track-list">
    {#if isLoading}
      <div class="empty-state">Loading...</div>
    {:else if tracks.length === 0}
      <div class="empty-state">
        <Heart size="48" color="var(--text-muted)" style="margin-bottom: 16px" />
        <p>Songs you like will appear here.</p>
      </div>
    {:else}
      <VirtualList items={tracks} itemHeight={60}>
        {#snippet row(track, index)}
          <div 
            class="track-row hover-lift {audioState.currentTrack?.id === track.id ? 'playing' : ''}" 
            role="button" 
            tabindex="0"
            onclick={() => playFavorite(track)}
            onkeydown={(e) => { if (e.key === 'Enter' || e.key === ' ') playFavorite(track); }}
            oncontextmenu={(e) => handleRightClick(e, track)}
          >
            <div class="col-title">
              <div class="cover-wrapper">
                {#if track.cover}
                  <img src={track.cover} alt={track.title} class="track-cover" loading="lazy" />
                {:else}
                  <div class="track-cover placeholder"><Music size="16" /></div>
                {/if}
                <div class="play-overlay">
                  <Play fill="white" size="16" />
                </div>
              </div>
              <div class="title-artist">
                <span class="name" title={track.title}>{track.title}</span>
                <span class="artist" title={track.artist}>{track.artist}</span>
              </div>
            </div>
            <div class="col-album">
              <span class="album" title={track.album}>{track.album}</span>
            </div>
            <div class="col-duration">
              {track.duration}
            </div>
          </div>
        {/snippet}
      </VirtualList>
    {/if}
  </div>
</div>

<style>
  .favorites-view {
    display: flex;
    flex-direction: column;
    height: 100%;
    overflow-y: auto;
    padding: 32px 40px;
    box-sizing: border-box;
  }

  .header {
    margin-bottom: 32px;
  }

  .header-content {
    display: flex;
    align-items: flex-end;
    gap: 24px;
    margin-bottom: 24px;
  }

  .icon-container {
    width: 192px;
    height: 192px;
    border-radius: 12px;
    display: flex;
    align-items: center;
    justify-content: center;
    background: linear-gradient(135deg, rgba(255, 71, 87, 0.2) 0%, rgba(255, 71, 87, 0.05) 100%);
    box-shadow: 0 8px 24px rgba(0, 0, 0, 0.3);
    border: 1px solid rgba(255, 71, 87, 0.1);
  }

  .meta {
    display: flex;
    flex-direction: column;
    gap: 8px;
  }

  .type {
    font-size: 12px;
    font-weight: 600;
    text-transform: uppercase;
    letter-spacing: 0.1em;
    color: var(--text-secondary);
  }

  .title {
    font-size: 64px;
    font-weight: 800;
    letter-spacing: -0.04em;
    color: var(--text-h);
    margin: 0;
    line-height: 1.1;
  }

  .description {
    color: var(--text-secondary);
    font-size: 14px;
    margin: 0;
  }

  .actions {
    display: flex;
    align-items: center;
    gap: 16px;
  }

  .play-btn-large {
    width: 56px;
    height: 56px;
    border-radius: 50%;
    background: var(--accent);
    border: none;
    display: flex;
    align-items: center;
    justify-content: center;
    cursor: pointer;
    box-shadow: 0 8px 16px rgba(43, 240, 122, 0.3);
  }

  .play-btn-large:disabled {
    background: var(--text-disabled);
    cursor: not-allowed;
    box-shadow: none;
  }

  .track-list-header {
    display: flex;
    align-items: center;
    padding: 0 16px 12px;
    border-bottom: 1px solid var(--glass-border);
    margin-bottom: 12px;
    color: var(--text-secondary);
    font-size: 12px;
    font-weight: 500;
    letter-spacing: 0.05em;
    text-transform: uppercase;
  }

  .track-list {
    display: flex;
    flex-direction: column;
    flex: 1;
    min-height: 0;
  }

  .track-row {
    display: flex;
    align-items: center;
    padding: 8px 16px;
    border-radius: 8px;
    cursor: pointer;
    transition: background 0.2s;
  }

  .track-row:hover {
    background: rgba(255, 255, 255, 0.05);
  }

  .track-row.playing {
    background: rgba(43, 240, 122, 0.1);
  }

  .track-row.playing .name {
    color: var(--accent);
  }

  .col-title {
    flex: 6;
    display: flex;
    align-items: center;
    gap: 12px;
    min-width: 0;
  }

  .col-album {
    flex: 4;
    min-width: 0;
    color: var(--text-secondary);
    font-size: 13px;
  }

  .col-duration {
    flex: 1;
    text-align: right;
    color: var(--text-secondary);
    font-size: 13px;
    font-variant-numeric: tabular-nums;
  }

  .cover-wrapper {
    position: relative;
    width: 40px;
    height: 40px;
    border-radius: 4px;
    overflow: hidden;
    flex-shrink: 0;
  }

  .track-cover {
    width: 100%;
    height: 100%;
    object-fit: cover;
  }

  .track-cover.placeholder {
    background: var(--glass-raised);
    display: flex;
    align-items: center;
    justify-content: center;
    color: var(--text-muted);
  }

  .play-overlay {
    position: absolute;
    top: 0;
    left: 0;
    width: 100%;
    height: 100%;
    background: rgba(0, 0, 0, 0.5);
    display: flex;
    align-items: center;
    justify-content: center;
    opacity: 0;
    transition: opacity 0.2s;
  }

  .track-row:hover .play-overlay {
    opacity: 1;
  }

  .title-artist {
    display: flex;
    flex-direction: column;
    gap: 4px;
    min-width: 0;
  }

  .name, .album {
    white-space: nowrap;
    overflow: hidden;
    text-overflow: ellipsis;
  }

  .name {
    font-size: 14px;
    font-weight: 500;
    color: var(--text-h);
  }

  .artist {
    font-size: 13px;
    color: var(--text-secondary);
    white-space: nowrap;
    overflow: hidden;
    text-overflow: ellipsis;
  }

  .empty-state {
    display: flex;
    flex-direction: column;
    align-items: center;
    justify-content: center;
    height: 200px;
    color: var(--text-muted);
    font-size: 14px;
  }
</style>
