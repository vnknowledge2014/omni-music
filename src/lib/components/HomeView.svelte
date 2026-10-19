<script lang="ts">
  import { call, subscribe } from '../backend'
  import { onMount, onDestroy } from 'svelte'
  import { Play, Pause, ChevronLeft, ChevronRight } from '@lucide/svelte'
  import { audioState, mapRustTrack, type Track } from '../audio.svelte.ts'
  import MarqueeText from './MarqueeText.svelte'

  interface HomeViewProps {
    tracks: Track[]
  }

  let { tracks = [] }: HomeViewProps = $props()

  /** Check if a track is currently playing */
  function isTrackPlaying(track: Track): boolean {
    return audioState.isPlaying && audioState.currentTrack?.id === track.id
  }

  /** Toggle play/pause if same track, otherwise start playing */
  function toggleOrPlay(track: Track, trackList?: Track[]) {
    if (audioState.currentTrack?.id === track.id) {
      audioState.togglePlay()
    } else {
      audioState.playTrack(track, trackList)
    }
  }

  let dailyMixTracks: Track[] = $state([])
  let focusSpaceTracks: Track[] = $state([])
  let recentTracks: Track[] = $state([])

  async function loadAIAndHistory() {
    try {
      const dm = (await call('get_daily_mix')) as any[]
      dailyMixTracks = dm.map(mapRustTrack)
      const fs = (await call('get_focus_space')) as any[]
      focusSpaceTracks = fs.map(mapRustTrack)
      const ph = (await call('get_playback_history')) as any[]
      recentTracks = ph.map(mapRustTrack)
    } catch (e) {
      console.error('Failed to load AI Spaces or History:', e)
    }
  }

  onMount(() => {
    loadAIAndHistory();
    const unlistenMeta = subscribe('metadata_fixed', async () => {
      await loadAIAndHistory();
    });
    return () => {
      unlistenMeta.then((f) => f?.()).catch(() => {});
    };
  })

  const playTrack = (track: Track, list?: Track[]) => {
    audioState.playTrack(track, list ?? tracks)
  }

  // Dynamically push the current track to the top of recentTracks so it appears in Good Afternoon
  $effect(() => {
    if (audioState.currentTrack) {
      const trackId = audioState.currentTrack.id
      const index = recentTracks.findIndex(t => t.id === trackId)
      if (index !== 0) {
        const tracks = [...recentTracks]
        if (index > 0) {
          tracks.splice(index, 1)
        }
        tracks.unshift(audioState.currentTrack)
        recentTracks = tracks.slice(0, 20)
      }
    }
  })

  // Greeting based on time of day
  const hour = new Date().getHours()
  let greeting = $state('Good Evening');
  if (hour < 12) greeting = 'Good Morning'
  else if (hour < 18) greeting = 'Good Afternoon'

  let dailyMixContainer: HTMLElement | undefined = $state();
  let focusSpaceContainer: HTMLElement | undefined = $state();

  function scrollRow(container: HTMLElement | undefined, direction: 'left' | 'right') {
    if (!container) return;
    const scrollAmount = container.clientWidth * 0.8; // Scroll 80% of width
    container.scrollBy({
      left: direction === 'left' ? -scrollAmount : scrollAmount,
      behavior: 'smooth'
    });
  }
</script>

<div class="home-view">
  <div class="header-gradient"></div>
  <div class="content">
    <h1>{greeting}</h1>

    {#if tracks.length === 0}
      <div class="empty-state">
        <p>No tracks found. Go to Your Library to scan a folder or Download music!</p>
      </div>
    {:else}
      <section id="tour-context-menu" class="recent-grid">
        {#each recentTracks.slice(0, 8) as track}
          <div class="recent-card hover-lift" class:now-playing={audioState.currentTrack?.id === track.id} role="button" tabindex="0" onclick={() => toggleOrPlay(track)} onkeydown={(e) => { if (e.key === 'Enter' || e.key === ' ') toggleOrPlay(track); }}>
            {#if track.cover}
              <img src={track.cover} alt={track.title} class="recent-cover" />
            {:else}
              <div class="recent-cover-placeholder"></div>
            {/if}
            <span class="recent-title"><MarqueeText text={track.title} /></span>
            <button class="play-btn-small hover-scale press" class:is-playing={isTrackPlaying(track)} aria-label={isTrackPlaying(track) ? 'Pause' : 'Play'}>
              {#if isTrackPlaying(track)}
                <Pause fill="black" size="16" color="black" />
              {:else}
                <Play fill="black" size="16" color="black" />
              {/if}
            </button>
          </div>
        {/each}
      </section>

      <div id="tour-ai-spaces" class="section-header">
        <h2 class="ai-heading"><span class="ai-text">✨ Omni AI</span> Daily Mix</h2>
        <div class="scroll-buttons">
          <button class="icon-btn hover-lift press" aria-label="Previous" onclick={() => scrollRow(dailyMixContainer, 'left')}><ChevronLeft size={20} /></button>
          <button class="icon-btn hover-lift press" aria-label="Next" onclick={() => scrollRow(dailyMixContainer, 'right')}><ChevronRight size={20} /></button>
        </div>
      </div>
      <div class="album-scroll" bind:this={dailyMixContainer}>
        {#each dailyMixTracks as track}
          <div class="album-card hover-lift" class:now-playing={audioState.currentTrack?.id === track.id} role="button" tabindex="0" onclick={() => toggleOrPlay(track, dailyMixTracks)} onkeydown={(e) => { if (e.key === 'Enter' || e.key === ' ') toggleOrPlay(track, dailyMixTracks); }}>
            <div class="album-cover-container">
              {#if track.cover}
                <img src={track.cover} alt={track.title} class="album-cover" />
              {:else}
                <div class="album-cover-placeholder"></div>
              {/if}
              <button class="play-btn-large hover-scale press" class:is-playing={isTrackPlaying(track)} aria-label={isTrackPlaying(track) ? 'Pause' : 'Play'}>
                {#if isTrackPlaying(track)}
                  <Pause fill="black" size="24" color="black" />
                {:else}
                  <Play fill="black" size="24" color="black" />
                {/if}
              </button>
            </div>
            <span class="album-title"><MarqueeText text={track.title} /></span>
            <span class="album-artist"><MarqueeText text={track.artist} /></span>
          </div>
        {/each}
      </div>

      <div class="section-header">
        <h2 class="ai-heading"><span class="ai-text">✨ Omni AI</span> Focus Space</h2>
        <div class="scroll-buttons">
          <button class="icon-btn hover-lift press" aria-label="Previous" onclick={() => scrollRow(focusSpaceContainer, 'left')}><ChevronLeft size={20} /></button>
          <button class="icon-btn hover-lift press" aria-label="Next" onclick={() => scrollRow(focusSpaceContainer, 'right')}><ChevronRight size={20} /></button>
        </div>
      </div>
      <div class="album-scroll" bind:this={focusSpaceContainer}>
        {#each focusSpaceTracks as track}
          <div class="album-card hover-lift" class:now-playing={audioState.currentTrack?.id === track.id} role="button" tabindex="0" onclick={() => toggleOrPlay(track, focusSpaceTracks)} onkeydown={(e) => { if (e.key === 'Enter' || e.key === ' ') toggleOrPlay(track, focusSpaceTracks); }}>
            <div class="album-cover-container">
              {#if track.cover}
                <img src={track.cover} alt={track.title} class="album-cover" />
              {:else}
                <div class="album-cover-placeholder"></div>
              {/if}
              <button class="play-btn-large hover-scale press" class:is-playing={isTrackPlaying(track)} aria-label={isTrackPlaying(track) ? 'Pause' : 'Play'}>
                {#if isTrackPlaying(track)}
                  <Pause fill="black" size="24" color="black" />
                {:else}
                  <Play fill="black" size="24" color="black" />
                {/if}
              </button>
            </div>
            <span class="album-title"><MarqueeText text={track.title} /></span>
            <span class="album-artist"><MarqueeText text={track.artist} /></span>
          </div>
        {/each}
      </div>
    {/if}
  </div>
</div>

<style>
  .home-view {
    position: relative;
    flex: 1 1 auto;
    min-width: 0;
    height: 100%;
    overflow-y: auto;
    overflow-x: hidden;
  }

  .header-gradient {
    position: absolute;
    top: 0;
    left: 0;
    right: 0;
    height: 332px;
    background: linear-gradient(180deg, rgba(83, 83, 83, 0.4) 0%, rgba(18, 18, 18, 0) 100%);
    z-index: 0;
    pointer-events: none;
  }

  .content {
    position: relative;
    z-index: 1;
    padding: 24px 32px 100px;
  }

  h1 {
    font-size: 32px;
    font-weight: 700;
    color: var(--text-h);
    letter-spacing: -0.04em;
    margin: 0 0 24px 0;
  }

  h2 {
    font-size: 24px;
    font-weight: 700;
    color: var(--text-h);
    letter-spacing: -0.04em;
    margin: 0;
  }

  .section-header {
    display: flex;
    align-items: center;
    justify-content: space-between;
    margin: 40px 0 20px 0;
  }

  .scroll-buttons {
    display: flex;
    gap: 8px;
  }

  .icon-btn {
    display: inline-flex;
    align-items: center;
    justify-content: center;
    width: 32px;
    height: 32px;
    border-radius: 50%;
    background: rgba(255, 255, 255, 0.05);
    border: none;
    color: var(--text-h);
    cursor: pointer;
    transition: background 0.2s, transform 0.1s;
  }

  .icon-btn:hover {
    background: rgba(255, 255, 255, 0.1);
    transform: scale(1.05);
  }

  .ai-heading {
    display: flex;
    align-items: center;
    gap: 8px;
  }

  .ai-text {
    background: linear-gradient(90deg, #2bf07a 0%, #00d4ff 100%);
    -webkit-background-clip: text;
    -webkit-text-fill-color: transparent;
    background-clip: text;
  }

  .recent-grid {
    display: grid;
    grid-template-columns: repeat(auto-fill, minmax(280px, 1fr));
    gap: 16px;
    margin-bottom: 40px;
  }

  .recent-card {
    display: flex;
    align-items: center;
    background: rgba(255, 255, 255, 0.08);
    border-radius: 4px;
    overflow: hidden;
    height: 64px;
    cursor: pointer;
    transition: background 0.3s ease;
    position: relative;
  }

  .recent-card:hover {
    background: rgba(255, 255, 255, 0.2);
  }

  .recent-card.now-playing {
    background: rgba(30, 215, 96, 0.15);
    box-shadow: inset 3px 0 0 var(--accent);
  }

  .recent-card.now-playing .recent-title {
    color: var(--accent);
  }

  .recent-card.now-playing .play-btn-small {
    opacity: 1;
    transform: translateY(0);
  }

  .recent-cover, .recent-cover-placeholder {
    width: 64px;
    height: 64px;
    object-fit: cover;
    box-shadow: 0 4px 12px rgba(0,0,0,0.5);
  }

  .recent-cover-placeholder {
    background: var(--glass-border);
  }

  .recent-title {
    flex: 1;
    padding: 0 16px;
    font-weight: 700;
    font-size: 14px;
    color: var(--text-h);
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }

  .play-btn-small {
    position: absolute;
    right: 16px;
    width: 40px;
    height: 40px;
    border-radius: 50%;
    background: var(--accent);
    border: none;
    display: flex;
    align-items: center;
    justify-content: center;
    opacity: 0;
    transform: translateY(8px);
    transition: all 0.3s ease;
    box-shadow: 0 8px 8px rgba(0,0,0,0.3);
    cursor: pointer;
  }

  .recent-card:hover .play-btn-small {
    opacity: 1;
    transform: translateY(0);
  }

  .album-scroll {
    display: flex;
    gap: 24px;
    overflow-x: auto;
    padding-bottom: 24px;
    scrollbar-width: none;
    -ms-overflow-style: none;
  }
  
  .album-scroll::-webkit-scrollbar {
    display: none;
  }

  .album-card {
    min-width: 180px;
    max-width: 180px;
    background: rgba(24, 24, 24, 0.5);
    padding: 16px;
    border-radius: 8px;
    cursor: pointer;
    transition: background 0.3s ease;
  }

  .album-card:hover {
    background: rgba(40, 40, 40, 0.8);
  }

  .album-card.now-playing {
    background: rgba(30, 215, 96, 0.12);
    box-shadow: inset 0 0 0 1px var(--accent);
  }

  /* Giữ viền sắc nét khi hover: bỏ lift 1px (rơi vào device-pixel lẻ trên
     màn hình scaled sẽ làm nhoè đường viền 1px), đổi phản hồi hover sang nền. */
  .album-card.now-playing:hover {
    transform: none;
    background: rgba(30, 215, 96, 0.2);
  }

  .album-card.now-playing .album-title {
    color: var(--accent);
  }

  .album-card.now-playing .play-btn-large {
    opacity: 1;
    transform: translateY(0);
  }

  .album-cover-container {
    position: relative;
    width: 100%;
    aspect-ratio: 1;
    margin-bottom: 16px;
    border-radius: 4px;
    overflow: hidden;
    box-shadow: 0 8px 24px rgba(0,0,0,0.5);
  }

  .album-cover, .album-cover-placeholder {
    width: 100%;
    height: 100%;
    object-fit: cover;
  }

  .album-cover-placeholder {
    background: var(--glass-border);
  }

  .play-btn-large {
    position: absolute;
    bottom: 8px;
    right: 8px;
    width: 48px;
    height: 48px;
    border-radius: 50%;
    background: var(--accent);
    border: none;
    display: flex;
    align-items: center;
    justify-content: center;
    opacity: 0;
    transform: translateY(8px);
    transition: all 0.3s ease;
    box-shadow: 0 8px 8px rgba(0,0,0,0.3);
    cursor: pointer;
  }

  .album-card:hover .play-btn-large {
    opacity: 1;
    transform: translateY(0);
  }

  .play-btn-small:hover, .play-btn-large:hover {
    transform: scale(1.05) !important;
    background: #2bf07a;
  }

  /* Keep play button visible when track is actively playing */
  .play-btn-small.is-playing,
  .play-btn-large.is-playing {
    opacity: 1;
    transform: translateY(0);
  }

  .album-title {
    display: block;
    font-weight: 700;
    font-size: 15px;
    color: var(--text-h);
    margin-bottom: 4px;
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }

  .album-artist {
    display: block;
    font-size: 13px;
    color: var(--text-secondary);
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }

  .empty-state {
    color: var(--text-secondary);
    padding: 40px 0;
  }
</style>
