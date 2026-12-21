<script lang="ts">
  import { call, subscribe } from '../backend'
  import { onMount, onDestroy } from 'svelte';
  import { User, Music, ArrowLeft, Play } from '@lucide/svelte';
  import { audioState, mapRustTrack, type Track, resolveCoverUrl } from '../audio.svelte.ts';
  import { createBrokenImageTracker } from '../brokenImages.svelte.ts';
  import { openContextMenu } from '../contextMenu.svelte.ts';
  import { i18n } from '../i18n/index.svelte.ts';

  interface Artist {
    id: string;
    name: string;
    cover_url?: string;
  }

  let artists: Artist[] = $state([]);
  let selectedArtist: Artist | null = $state(null);
  let artistTracks: Track[] = $state([]);
  let loading = $state(false);
  let error = $state('');
  const covers = createBrokenImageTracker();

  async function loadArtists() {
    loading = true;
    error = '';
    covers.reset();
    try {
      const rawArtists = (await call('get_artists')) as Artist[];
      artists = rawArtists.map(a => ({...a, cover_url: resolveCoverUrl(a.cover_url)}));
    } catch (err) {
      error = String(err);
    } finally {
      loading = false;
    }
  }

  async function openArtist(artist: Artist) {
    loading = true;
    error = '';
    selectedArtist = artist;
    try {
      const raw = (await call('get_artist_tracks', { artistId: artist.id })) as any[];
      artistTracks = raw.map(mapRustTrack);
    } catch (err) {
      error = String(err);
    } finally {
      loading = false;
    }
  }

  function backToArtists() {
    error = '';
    selectedArtist = null;
    artistTracks = [];
  }

  function playTrack(track: Track) {
    audioState.playTrack(track, artistTracks);
  }

  onMount(() => {
    let mounted = true;
    let reloadTimer: ReturnType<typeof setTimeout> | null = null;
    const runReload = async () => {
      await loadArtists();
      if (!mounted || !selectedArtist) return;
      const fresh = artists.find((a) => a.id === selectedArtist?.id);
      if (!fresh) {
        backToArtists();
      } else {
        await openArtist(fresh);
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

    loadArtists();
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

<div class="artists-view">
  {#if loading}
    <div class="loading">{i18n.t('common.loading')}</div>
  {:else if error}
    <div class="error">
      {#if selectedArtist}
        <button type="button" class="icon-btn hover-scale press" aria-label={i18n.t('common.back')} onclick={backToArtists}>
          <ArrowLeft size={18} aria-hidden="true" />
        </button>
      {/if}
      <span>{error}</span>
      <button type="button" class="btn-secondary small" onclick={() => selectedArtist ? openArtist(selectedArtist) : loadArtists()}>
        {i18n.t('common.retry')}
      </button>
    </div>
  {:else if selectedArtist}
    <div class="artist-details fade-in">
      <div class="detail-header">
        <button type="button" class="icon-btn hover-scale press" aria-label={i18n.t('common.back')} onclick={backToArtists}>
          <ArrowLeft size={18} aria-hidden="true" />
        </button>
        {#if covers.usable(selectedArtist.cover_url)}
          <img src={covers.usable(selectedArtist.cover_url)} alt={selectedArtist.name} class="detail-avatar" loading="lazy" decoding="async" onerror={covers.handleError} />
        {:else}
          <div class="detail-avatar placeholder" aria-hidden="true"><User size={34} /></div>
        {/if}
        <div class="meta">
          <span class="type">{i18n.t('views.artist_singular')}</span>
          <h1 class="title">{selectedArtist.name}</h1>
        </div>
      </div>
      
      <div class="track-list" class:has-tracks={artistTracks.length > 0}>
        {#each artistTracks as track, index}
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
              <span class="album">{track.album}</span>
            </div>
            <div class="track-duration">{track.duration}</div>
          </div>
        {/each}
      </div>
    </div>
  {:else}
    <div class="header">
      <h1>{i18n.t('sidebar.artists')}</h1>
    </div>
    {#if artists.length === 0}
      <div class="empty-state-box">
        <div class="empty-state-icon"><User size={26} aria-hidden="true" /></div>
        <p>{i18n.t('main.no_tracks')}</p>
      </div>
    {:else}
      <div class="artists-grid">
        {#each artists as artist}
          <div
            class="artist-card hover-lift press"
            role="button"
            tabindex="0"
            onclick={() => openArtist(artist)}
            onkeydown={(e) => {
              if (e.target !== e.currentTarget) return;
              if (e.key === 'Enter' || e.key === ' ') {
                e.preventDefault();
                e.stopPropagation();
                openArtist(artist);
              }
            }}
          >
            {#if covers.usable(artist.cover_url)}
              <img src={covers.usable(artist.cover_url)} alt={artist.name} class="artist-avatar" loading="lazy" decoding="async" onerror={covers.handleError} />
            {:else}
              <div class="artist-avatar placeholder" aria-hidden="true"><User size={40} /></div>
            {/if}
            <span class="artist-name" title={artist.name}>{artist.name}</span>
          </div>
        {/each}
      </div>
    {/if}
  {/if}
</div>

<style>
  .artists-view {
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

  .detail-avatar {
    width: 88px;
    height: 88px;
    border-radius: 50%;
    object-fit: cover;
    background: rgba(255, 255, 255, 0.05);
    border: 1px solid var(--glass-border);
    display: flex;
    align-items: center;
    justify-content: center;
    color: var(--text-muted);
    box-shadow: var(--shadow-soft);
    flex-shrink: 0;
  }

  .artists-grid {
    display: grid;
    grid-template-columns: repeat(auto-fill, minmax(172px, 1fr));
    gap: 20px;
  }

  .artist-card {
    display: flex;
    flex-direction: column;
    align-items: center;
    gap: 14px;
    padding: 20px 14px;
    border-radius: 14px;
    background: var(--glass-surface);
    border: 1px solid var(--glass-border);
    cursor: pointer;
    text-align: center;
    transition: transform 0.2s ease, background 0.2s ease, border-color 0.2s ease, box-shadow 0.2s ease;
  }

  .artist-card:hover {
    background: rgba(255, 255, 255, 0.08);
    border-color: var(--glass-border-strong);
    box-shadow: var(--shadow-soft);
  }

  .artist-avatar {
    width: 100px;
    height: 100px;
    border-radius: 50%;
    object-fit: cover;
    background: rgba(255, 255, 255, 0.05);
    border: 1px solid var(--glass-border);
    display: flex;
    align-items: center;
    justify-content: center;
    color: var(--text-muted);
    box-shadow: 0 4px 12px rgba(0, 0, 0, 0.24);
  }

  .artist-name {
    font-weight: 600;
    color: var(--text-h);
    font-size: 14.5px;
    display: -webkit-box;
    line-clamp: 2;
    -webkit-line-clamp: 2;
    -webkit-box-orient: vertical;
    overflow: hidden;
  }

  /* Detail View */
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
    grid-template-columns: 36px 40px minmax(0, 1fr) 80px;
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

  .track-row.playing .track-title-col .album {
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
    border: 1px solid var(--glass-border);
    display: flex;
    align-items: center;
    justify-content: center;
    color: var(--text-muted);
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

  .track-title-col .album {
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
    .artists-view {
      padding: 18px 16px;
    }

    .detail-header {
      padding: 16px;
      gap: 14px;
    }

    .detail-avatar {
      width: 68px;
      height: 68px;
    }

    .meta .title {
      font-size: 24px;
    }

    .track-row {
      grid-template-columns: 24px 36px minmax(0, 1fr) auto;
      gap: 10px;
      padding: 8px 10px;
    }
  }

  @media (max-width: 720px) {
    .artists-view {
      padding: 18px 16px;
    }

    .detail-header {
      padding: 16px;
      gap: 14px;
    }

    .detail-avatar {
      width: 68px;
      height: 68px;
    }

    .meta .title {
      font-size: 24px;
    }

    .track-row {
      grid-template-columns: 24px 36px minmax(0, 1fr) auto;
      gap: 10px;
      padding: 8px 10px;
    }
  }
</style>
