<script lang="ts">
  import { call, subscribe } from '../backend'
  import { onMount, onDestroy } from 'svelte';
  import { User, ArrowLeft, Play } from '@lucide/svelte';
  import { audioState, mapRustTrack, type Track, resolveCoverUrl } from '../audio.svelte.ts';
  import { openContextMenu } from '../contextMenu.svelte.ts';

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

  async function loadArtists() {
    loading = true;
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
    selectedArtist = null;
    artistTracks = [];
  }

  function playTrack(track: Track) {
    audioState.playTrack(track, artistTracks);
  }

  onMount(() => {
    loadArtists();
    const unlistenMeta = subscribe('metadata_fixed', async () => {
      await loadArtists();
      if (selectedArtist) {
        await openArtist(selectedArtist);
      }
    });
    return () => {
      unlistenMeta.then((f) => f?.()).catch(() => {});
    };
  });
</script>

<div class="artists-view">
  {#if loading}
    <div class="loading">Loading...</div>
  {:else if error}
    <div class="error">{error}</div>
  {:else if selectedArtist}
    <div class="artist-details fade-in">
      <div class="header">
        <button class="icon-btn hover-scale press" aria-label="Back" onclick={backToArtists}>
          <ArrowLeft size={24} />
        </button>
        <div class="meta">
          <span class="type">Artist</span>
          <h1 class="title">{selectedArtist.name}</h1>
        </div>
      </div>
      
      <div class="track-list">
        {#each artistTracks as track, index}
          <div class="track-row hover-lift" role="button" tabindex="0" onclick={() => playTrack(track)} onkeydown={(e) => { if (e.key === 'Enter' || e.key === ' ') playTrack(track); }} oncontextmenu={(e) => openContextMenu(e, track)}>
            <div class="track-num">{index + 1}</div>
            <div class="track-cover">
              {#if track.cover}
                <img src={track.cover} alt="" />
              {:else}
                <div class="placeholder"><User size={20} /></div>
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
      <h1>Artists</h1>
    </div>
    <div class="artists-grid">
      {#each artists as artist}
        <div class="artist-card hover-lift press" role="button" tabindex="0" onclick={() => openArtist(artist)} onkeydown={(e) => { if (e.key === 'Enter' || e.key === ' ') openArtist(artist); }}>
          {#if artist.cover_url}
            <img src={artist.cover_url} alt={artist.name} class="artist-avatar" loading="lazy" />
          {:else}
            <div class="artist-avatar placeholder"><User size={48} /></div>
          {/if}
          <span class="artist-name" title={artist.name}>{artist.name}</span>
        </div>
      {/each}
    </div>
  {/if}
</div>

<style>
  .artists-view {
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

  .artists-grid {
    display: grid;
    grid-template-columns: repeat(auto-fill, minmax(160px, 1fr));
    gap: 24px;
  }

  .artist-card {
    display: flex;
    flex-direction: column;
    align-items: center;
    gap: 16px;
    padding: 24px 16px;
    border-radius: 12px;
    background: var(--glass-surface);
    border: 1px solid var(--glass-border);
    cursor: pointer;
    text-align: center;
    transition: transform 0.2s ease, background 0.2s ease, box-shadow 0.2s ease;
  }

  .artist-card:hover {
    background: var(--glass-raised);
    box-shadow: var(--shadow-soft);
  }

  .artist-avatar {
    width: 100px;
    height: 100px;
    border-radius: 50%;
    background: rgba(255, 255, 255, 0.05);
    display: flex;
    align-items: center;
    justify-content: center;
    color: var(--text-muted);
    box-shadow: 0 4px 12px rgba(0,0,0,0.2);
  }

  .artist-name {
    font-weight: 600;
    color: var(--text-h);
    font-size: 15px;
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
    display: flex;
    align-items: center;
    justify-content: center;
    color: var(--text-muted);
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

  .track-title-col .album {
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
