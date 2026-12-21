<script lang="ts">
  import { call, subscribe } from '../backend'
  import { Heart, ArrowLeft, Play, Music } from '@lucide/svelte';
  import { audioState, mapRustTrack, type Track } from '../audio.svelte.ts';
  import { createBrokenImageTracker } from '../brokenImages.svelte.ts';
  import { onMount, onDestroy } from 'svelte';
  import VirtualList from './VirtualList.svelte';
  import { openContextMenu } from '../contextMenu.svelte.ts';
  import { i18n } from '../i18n/index.svelte.ts';

  let tracks: Track[] = $state([]);
  let isLoading = $state(true);
  const covers = createBrokenImageTracker();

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
    let mounted = true;
    let reloadTimer: ReturnType<typeof setTimeout> | null = null;
    const scheduleReload = () => {
      if (reloadTimer) return;
      reloadTimer = setTimeout(() => {
        reloadTimer = null;
        if (mounted) void loadFavorites();
      }, 80);
    };
    const track = (ev: string) =>
      subscribe(ev, scheduleReload).then((u) => {
        if (!mounted) {
          try { u?.(); } catch {}
          return undefined;
        }
        return u;
      });

    loadFavorites();
    // A heart tapped on the phone, in the browser, or by the assistant has to
    // show up here too — this list used to refresh only for whoever tapped it.
    const unlisteners = [
      track('favorites-updated'),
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
      <div class="icon-container">
        <Heart size="40" color="#ff5566" fill="#ff5566" aria-hidden="true" />
      </div>
      <div class="meta">
        <span class="type">{i18n.t('favorites.type')}</span>
        <h1 class="title">{i18n.t('favorites.title')}</h1>
        <p class="description">{i18n.t('favorites.songs_count', { count: tracks.length })}</p>
      </div>
    </div>
    
    <div class="actions">
      <button 
        type="button"
        class="play-btn-large hover-scale press" 
        aria-label={i18n.t('favorites.play_all')}
        disabled={tracks.length === 0}
        onclick={() => tracks.length > 0 && playFavorite(tracks[0])}
      >
        <Play fill="#06130b" size="22" color="#06130b" style="margin-left: 2px;" aria-hidden="true" />
      </button>
    </div>
  </div>

  <div class="track-table">
    <div class="track-list-header">
      <div class="col-title">{i18n.t('favorites.col_title')}</div>
      <div class="col-album">{i18n.t('favorites.col_album')}</div>
      <div class="col-duration">{i18n.t('favorites.col_duration')}</div>
    </div>

    <div class="track-list">
      {#if isLoading}
        <div class="empty-state">{i18n.t('favorites.loading')}</div>
      {:else if tracks.length === 0}
        <div class="empty-state">
          <div class="empty-state-icon"><Heart size="24" aria-hidden="true" /></div>
          <p>{i18n.t('favorites.empty')}</p>
        </div>
      {:else}
        <VirtualList items={tracks} itemHeight={58}>
          {#snippet row(track, index)}
            <div 
              class="track-row hover-lift {audioState.currentTrack?.id === track.id ? 'playing' : ''}" 
              role="button" 
              tabindex="0"
              onclick={() => playFavorite(track)}
              onkeydown={(e) => {
                if (e.target !== e.currentTarget) return;
                if (e.key === 'Enter' || e.key === ' ') {
                  e.preventDefault();
                  e.stopPropagation();
                  playFavorite(track);
                }
              }}
              oncontextmenu={(e) => handleRightClick(e, track)}
            >
              <div class="col-title">
                <div class="cover-wrapper">
                  {#if covers.usable(track.cover)}
                    <img src={covers.usable(track.cover)} alt={track.title} class="track-cover" loading="lazy" decoding="async" onerror={covers.handleError} />
                  {:else}
                    <div class="track-cover placeholder" aria-hidden="true"><Music size="16" /></div>
                  {/if}
                  <div class="play-overlay" aria-hidden="true">
                    <Play fill="white" size="15" />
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
</div>

<style>
  .favorites-view {
    display: flex;
    flex-direction: column;
    height: 100%;
    overflow-y: auto;
    padding: 28px 32px;
    box-sizing: border-box;
  }

  .header {
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: 20px;
    padding: 20px 24px;
    border-radius: 16px;
    background: linear-gradient(135deg, rgba(255, 85, 102, 0.14) 0%, rgba(255, 255, 255, 0.03) 100%);
    border: 1px solid var(--glass-border);
    margin-bottom: 24px;
    flex-shrink: 0;
  }

  .header-content {
    display: flex;
    align-items: center;
    gap: 20px;
    min-width: 0;
  }

  .icon-container {
    width: 96px;
    height: 96px;
    border-radius: 14px;
    display: flex;
    align-items: center;
    justify-content: center;
    background: linear-gradient(135deg, rgba(255, 85, 102, 0.22) 0%, rgba(255, 85, 102, 0.06) 100%);
    box-shadow: 0 8px 24px rgba(0, 0, 0, 0.28);
    border: 1px solid rgba(255, 85, 102, 0.24);
    flex-shrink: 0;
  }

  .meta {
    display: flex;
    flex-direction: column;
    gap: 4px;
    min-width: 0;
  }

  .type {
    font-size: 11px;
    font-weight: 700;
    text-transform: uppercase;
    letter-spacing: 0.1em;
    color: #ff7b88;
  }

  .title {
    font-size: 30px;
    font-weight: 800;
    letter-spacing: -0.03em;
    color: var(--text-h);
    margin: 0;
    line-height: 1.15;
  }

  .description {
    color: var(--text-secondary);
    font-size: 13.5px;
    margin: 0;
  }

  .actions {
    display: flex;
    align-items: center;
    gap: 12px;
    flex-shrink: 0;
  }

  .play-btn-large {
    width: 50px;
    height: 50px;
    border-radius: 50%;
    background: var(--accent);
    border: none;
    display: flex;
    align-items: center;
    justify-content: center;
    cursor: pointer;
    box-shadow: 0 8px 18px var(--accent-glow);
    transition: background 0.2s ease, transform 0.2s ease;
  }

  .play-btn-large:hover:not(:disabled) {
    background: var(--accent-bright);
  }

  .play-btn-large:disabled {
    background: rgba(255, 255, 255, 0.12);
    opacity: 0.45;
    cursor: not-allowed;
    box-shadow: none;
  }

  .track-table {
    display: flex;
    flex-direction: column;
    flex: 1 1 auto;
    min-height: 0;
    border: 1px solid var(--glass-border);
    border-radius: 16px;
    background: var(--glass-raised);
    overflow: hidden;
  }

  .track-list-header {
    display: flex;
    align-items: center;
    padding: 14px 20px;
    border-bottom: 1px solid var(--glass-border);
    color: var(--text-muted);
    font-size: 12px;
    font-weight: 600;
    letter-spacing: 0.08em;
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
    height: 58px;
    padding: 0 20px;
    border-radius: 10px;
    border: 1px solid transparent;
    cursor: pointer;
    box-sizing: border-box;
    transition:
      background 0.2s ease,
      border-color 0.2s ease;
  }

  .track-row:hover {
    background: var(--glass-hover);
    border-color: var(--glass-border);
  }

  .track-row.playing {
    background: var(--accent-soft);
    border-color: var(--accent-border);
  }

  .track-row.playing .name {
    color: var(--accent);
  }

  .track-row.playing .artist {
    color: var(--accent);
    opacity: 0.85;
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
    border-radius: 6px;
    overflow: hidden;
    flex-shrink: 0;
  }

  .track-cover {
    width: 100%;
    height: 100%;
    object-fit: cover;
  }

  .track-cover.placeholder {
    background: rgba(255, 255, 255, 0.05);
    border: 1px solid var(--glass-border);
    border-radius: 6px;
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
    gap: 2px;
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
    font-size: 12px;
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
    gap: 12px;
    height: 100%;
    min-height: 220px;
    color: var(--text-secondary);
    font-size: 14px;
  }

  @container app-main (inline-size < 640px) {
    .favorites-view {
      padding: 18px 16px;
    }

    .header {
      padding: 16px;
      flex-wrap: wrap;
    }

    .header-content {
      gap: 14px;
    }

    .icon-container {
      width: 72px;
      height: 72px;
    }

    .title {
      font-size: 24px;
    }

    .track-list-header,
    .track-row {
      padding-inline: 12px;
      gap: 10px;
    }

    .col-album {
      display: none;
    }

    .col-duration {
      flex: 0 0 auto;
      min-inline-size: 44px;
    }
  }

  @media (max-width: 720px) {
    .favorites-view {
      padding: 18px 16px;
    }

    .header {
      padding: 16px;
      flex-wrap: wrap;
    }

    .header-content {
      gap: 14px;
    }

    .icon-container {
      width: 72px;
      height: 72px;
    }

    .title {
      font-size: 24px;
    }

    .track-list-header,
    .track-row {
      padding-inline: 12px;
      gap: 10px;
    }

    .col-album {
      display: none;
    }

    .col-duration {
      flex: 0 0 auto;
      min-inline-size: 44px;
    }
  }
</style>
