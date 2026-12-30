<script lang="ts">
  import { call, subscribe, isTauri, authToken, AUTH_TOKEN_CHANGED_EVENT } from '../backend'
  import { onMount } from 'svelte'
  import { Play, Pause, ChevronLeft, ChevronRight, Sparkles, Music } from '@lucide/svelte'
  import { audioState, mapRustTrack, type Track } from '../audio.svelte.ts'
  import { createBrokenImageTracker } from '../brokenImages.svelte.ts'
  import { openContextMenu } from '../contextMenu.svelte.ts'
  import MarqueeText from './MarqueeText.svelte'
  import { i18n } from '../i18n/index.svelte.ts'

  interface HomeViewProps {
    tracks: Track[]
    loading?: boolean
    loadError?: string
    onRetry?: () => void
  }

  let { tracks = [], loading = false, loadError = '', onRetry }: HomeViewProps = $props()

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
  const covers = createBrokenImageTracker()

  async function loadAIAndHistory() {
    if (!isTauri() && !authToken()) return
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
    let mounted = true;
    let reloadTimer: ReturnType<typeof setTimeout> | null = null;
    const scheduleReload = () => {
      if (reloadTimer) return;
      reloadTimer = setTimeout(() => {
        reloadTimer = null;
        if (mounted) void loadAIAndHistory();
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

    loadAIAndHistory();
    const handleAuthChanged = () => {
      if (isTauri() || authToken()) {
        loadAIAndHistory();
      }
    };
    window.addEventListener(AUTH_TOKEN_CHANGED_EVENT, handleAuthChanged);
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
      window.removeEventListener(AUTH_TOKEN_CHANGED_EVENT, handleAuthChanged);
      for (const p of unlisteners) {
        p.then((f) => f?.()).catch(() => {});
      }
    };
  })

  const playTrack = (track: Track, list?: Track[]) => {
    audioState.playTrack(track, list ?? tracks)
  }

  const validTrackIds = $derived(new Set(tracks.map((t) => t.id)))
  const visibleRecentTracks = $derived.by(() => {
    const filtered = recentTracks.filter((t) => validTrackIds.has(t.id))
    return filtered.length > 0 ? filtered : tracks.slice(0, 8)
  })

  // Dynamically push the current track to the top of recentTracks only when it belongs to the real library
  $effect(() => {
    const current = audioState.currentTrack
    if (current && validTrackIds.has(current.id)) {
      const trackId = current.id
      const index = recentTracks.findIndex(t => t.id === trackId)
      if (index !== 0) {
        const nextList = [...recentTracks]
        if (index > 0) {
          nextList.splice(index, 1)
        }
        nextList.unshift(current)
        recentTracks = nextList.slice(0, 20)
      }
    }
  })

  // Greeting based on time of day
  const hour = new Date().getHours()
  let greetingKey = $derived.by(() => {
    if (hour < 12) return 'home.good_morning'
    if (hour < 18) return 'home.good_afternoon'
    return 'home.good_evening'
  })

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
    <h1>{i18n.t(greetingKey)}</h1>

    {#if tracks.length === 0}
      <div class="empty-state-box">
        <div class="empty-state-icon"><Music size={26} aria-hidden="true" /></div>
        {#if loading}
          <p>{i18n.t('home.loading_library')}</p>
        {:else if loadError}
          <p>{i18n.t('home.connect_failed')}</p>
          {#if onRetry}
            <button type="button" class="btn-secondary" style="margin-top: 10px;" onclick={onRetry}>
              {i18n.t('common.retry')}
            </button>
          {/if}
        {:else}
          <p>{i18n.t('home.no_tracks')}</p>
        {/if}
      </div>
    {:else}
      <section id="tour-context-menu" class="recent-grid">
        {#each visibleRecentTracks.slice(0, 8) as track}
          <div
            class="recent-card hover-lift"
            class:now-playing={audioState.currentTrack?.id === track.id}
            role="button"
            tabindex="0"
            onclick={() => toggleOrPlay(track)}
            oncontextmenu={(e) => openContextMenu(e, track)}
            onkeydown={(e) => {
              if (e.target !== e.currentTarget) return
              if (e.key === 'Enter' || e.key === ' ') {
                e.preventDefault()
                e.stopPropagation()
                toggleOrPlay(track)
              }
            }}
          >
            {#if covers.usable(track.cover)}
              <img src={covers.usable(track.cover)} alt={track.title} class="recent-cover" loading="lazy" decoding="async" onerror={covers.handleError} />
            {:else}
              <div class="recent-cover-placeholder"><Music size={20} aria-hidden="true" /></div>
            {/if}
            <span class="recent-title"><MarqueeText text={track.title} hoverOnly={true} /></span>
            <button
              type="button"
              class="play-btn-small hover-scale press"
              class:is-playing={isTrackPlaying(track)}
              aria-label={isTrackPlaying(track) ? i18n.t('home.pause') : i18n.t('home.play')}
              onclick={(e) => {
                e.stopPropagation()
                toggleOrPlay(track)
              }}
              onkeydown={(e) => {
                if (e.key === 'Enter' || e.key === ' ') e.stopPropagation()
              }}
            >
              {#if isTrackPlaying(track)}
                <Pause fill="black" size="16" color="black" aria-hidden="true" />
              {:else}
                <Play fill="black" size="16" color="black" aria-hidden="true" />
              {/if}
            </button>
          </div>
        {/each}
      </section>

      <div id="tour-ai-spaces" class="section-header">
        <h2 class="ai-heading"><span class="ai-text"><Sparkles size={15} aria-hidden="true" /> Omni AI</span> {i18n.t('home.daily_mix')}</h2>
        <div class="scroll-buttons">
          <button type="button" class="icon-btn small round hover-lift press" aria-label={i18n.t('home.previous')} onclick={() => scrollRow(dailyMixContainer, 'left')}><ChevronLeft size={18} aria-hidden="true" /></button>
          <button type="button" class="icon-btn small round hover-lift press" aria-label={i18n.t('home.next')} onclick={() => scrollRow(dailyMixContainer, 'right')}><ChevronRight size={18} aria-hidden="true" /></button>
        </div>
      </div>
      <div class="album-scroll" bind:this={dailyMixContainer}>
        {#each dailyMixTracks as track}
          <div
            class="album-card hover-lift"
            class:now-playing={audioState.currentTrack?.id === track.id}
            role="button"
            tabindex="0"
            onclick={() => toggleOrPlay(track, dailyMixTracks)}
            oncontextmenu={(e) => openContextMenu(e, track)}
            onkeydown={(e) => {
              if (e.target !== e.currentTarget) return
              if (e.key === 'Enter' || e.key === ' ') {
                e.preventDefault()
                e.stopPropagation()
                toggleOrPlay(track, dailyMixTracks)
              }
            }}
          >
            <div class="album-cover-container">
              {#if covers.usable(track.cover)}
                <img src={covers.usable(track.cover)} alt={track.title} class="album-cover" loading="lazy" decoding="async" onerror={covers.handleError} />
              {:else}
                <div class="album-cover-placeholder"><Music size={34} aria-hidden="true" /></div>
              {/if}
              <button
                type="button"
                class="play-btn-large hover-scale press"
                class:is-playing={isTrackPlaying(track)}
                aria-label={isTrackPlaying(track) ? i18n.t('home.pause') : i18n.t('home.play')}
                onclick={(e) => {
                  e.stopPropagation()
                  toggleOrPlay(track, dailyMixTracks)
                }}
                onkeydown={(e) => {
                  if (e.key === 'Enter' || e.key === ' ') e.stopPropagation()
                }}
              >
                {#if isTrackPlaying(track)}
                  <Pause fill="black" size="24" color="black" aria-hidden="true" />
                {:else}
                  <Play fill="black" size="24" color="black" aria-hidden="true" />
                {/if}
              </button>
            </div>
            <span class="album-title"><MarqueeText text={track.title} hoverOnly={true} /></span>
            <span class="album-artist"><MarqueeText text={track.artist} hoverOnly={true} /></span>
          </div>
        {/each}
      </div>

      <div class="section-header">
        <h2 class="ai-heading"><span class="ai-text"><Sparkles size={15} aria-hidden="true" /> Omni AI</span> {i18n.t('home.focus_space')}</h2>
        <div class="scroll-buttons">
          <button type="button" class="icon-btn small round hover-lift press" aria-label={i18n.t('home.previous')} onclick={() => scrollRow(focusSpaceContainer, 'left')}><ChevronLeft size={18} aria-hidden="true" /></button>
          <button type="button" class="icon-btn small round hover-lift press" aria-label={i18n.t('home.next')} onclick={() => scrollRow(focusSpaceContainer, 'right')}><ChevronRight size={18} aria-hidden="true" /></button>
        </div>
      </div>
      <div class="album-scroll" bind:this={focusSpaceContainer}>
        {#each focusSpaceTracks as track}
          <div
            class="album-card hover-lift"
            class:now-playing={audioState.currentTrack?.id === track.id}
            role="button"
            tabindex="0"
            onclick={() => toggleOrPlay(track, focusSpaceTracks)}
            oncontextmenu={(e) => openContextMenu(e, track)}
            onkeydown={(e) => {
              if (e.target !== e.currentTarget) return
              if (e.key === 'Enter' || e.key === ' ') {
                e.preventDefault()
                e.stopPropagation()
                toggleOrPlay(track, focusSpaceTracks)
              }
            }}
          >
            <div class="album-cover-container">
              {#if covers.usable(track.cover)}
                <img src={covers.usable(track.cover)} alt={track.title} class="album-cover" loading="lazy" decoding="async" onerror={covers.handleError} />
              {:else}
                <div class="album-cover-placeholder"><Music size={34} aria-hidden="true" /></div>
              {/if}
              <button
                type="button"
                class="play-btn-large hover-scale press"
                class:is-playing={isTrackPlaying(track)}
                aria-label={isTrackPlaying(track) ? i18n.t('home.pause') : i18n.t('home.play')}
                onclick={(e) => {
                  e.stopPropagation()
                  toggleOrPlay(track, focusSpaceTracks)
                }}
                onkeydown={(e) => {
                  if (e.key === 'Enter' || e.key === ' ') e.stopPropagation()
                }}
              >
                {#if isTrackPlaying(track)}
                  <Pause fill="black" size="24" color="black" aria-hidden="true" />
                {:else}
                  <Play fill="black" size="24" color="black" aria-hidden="true" />
                {/if}
              </button>
            </div>
            <span class="album-title"><MarqueeText text={track.title} hoverOnly={true} /></span>
            <span class="album-artist"><MarqueeText text={track.artist} hoverOnly={true} /></span>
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
    height: 280px;
    background: linear-gradient(180deg, rgba(var(--accent-rgb), 0.08) 0%, rgba(11, 11, 15, 0) 100%);
    z-index: 0;
    pointer-events: none;
  }

  .content {
    position: relative;
    z-index: 1;
    padding: 28px 32px 100px;
  }

  h1 {
    font-size: 30px;
    font-weight: 800;
    color: var(--text-h);
    letter-spacing: -0.03em;
    line-height: 1.15;
    margin: 0 0 24px 0;
  }

  h2 {
    font-size: 20px;
    font-weight: 700;
    color: var(--text-h);
    letter-spacing: -0.02em;
    margin: 0;
  }

  .section-header {
    display: flex;
    align-items: center;
    justify-content: space-between;
    margin: 36px 0 18px 0;
  }

  .scroll-buttons {
    display: flex;
    gap: 8px;
  }

  .ai-heading {
    display: flex;
    align-items: center;
    gap: 8px;
  }

  .ai-text {
    display: inline-flex;
    align-items: center;
    gap: 6px;
    color: var(--accent);
    background: linear-gradient(90deg, var(--accent) 0%, #6ee7b7 100%);
    -webkit-background-clip: text;
    -webkit-text-fill-color: transparent;
    background-clip: text;
  }

  @container app-main (inline-size < 640px) {
    .content {
      padding: 18px 16px 88px;
    }

    h1 {
      font-size: 24px;
    }

    h2 {
      font-size: 18px;
    }

    .recent-grid {
      grid-template-columns: minmax(0, 1fr);
    }
  }

  @media (max-width: 720px) {
    .content {
      padding: 18px 16px 88px;
    }

    h1 {
      font-size: 24px;
    }

    h2 {
      font-size: 18px;
    }

    .recent-grid {
      grid-template-columns: minmax(0, 1fr);
    }
  }

  .recent-grid {
    display: grid;
    grid-template-columns: repeat(auto-fill, minmax(260px, 1fr));
    gap: 14px;
    margin-bottom: 36px;
  }

  .recent-card {
    display: flex;
    align-items: center;
    background: rgba(255, 255, 255, 0.04);
    border: 1px solid var(--glass-border);
    border-radius: 10px;
    overflow: hidden;
    height: 60px;
    cursor: pointer;
    transition:
      background 0.22s ease,
      border-color 0.22s ease;
    position: relative;
  }

  .recent-card:hover {
    background: rgba(255, 255, 255, 0.09);
    border-color: var(--glass-border-strong);
  }

  .recent-card.now-playing {
    background: var(--accent-soft);
    border-color: var(--accent-border);
  }

  .recent-card.now-playing .recent-title {
    color: var(--accent);
  }

  .recent-card.now-playing .play-btn-small {
    opacity: 1;
    transform: translateY(0);
  }

  .recent-cover, .recent-cover-placeholder {
    width: 60px;
    height: 60px;
    object-fit: cover;
    flex-shrink: 0;
  }

  .recent-cover-placeholder {
    background: rgba(255, 255, 255, 0.05);
    border-right: 1px solid var(--glass-border);
    display: flex;
    align-items: center;
    justify-content: center;
    color: var(--text-muted);
  }

  .recent-title {
    flex: 1;
    min-width: 0;
    padding: 0 14px;
    font-weight: 600;
    font-size: 14px;
    color: var(--text-h);
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
    transition: padding-right 0.18s ease;
  }

  .recent-card:hover .recent-title,
  .recent-card.now-playing .recent-title {
    padding-right: 54px;
  }

  .play-btn-small {
    position: absolute;
    right: 12px;
    width: 36px;
    height: 36px;
    border-radius: 50%;
    background: var(--accent);
    border: none;
    display: flex;
    align-items: center;
    justify-content: center;
    opacity: 0;
    transform: translateY(6px);
    transition: all 0.22s ease;
    box-shadow: 0 6px 14px rgba(0, 0, 0, 0.35);
    cursor: pointer;
  }

  .recent-card:hover .play-btn-small {
    opacity: 1;
    transform: translateY(0);
  }

  .album-scroll {
    display: flex;
    gap: 18px;
    overflow-x: auto;
    padding-bottom: 16px;
    scrollbar-width: none;
    -ms-overflow-style: none;
  }
  
  .album-scroll::-webkit-scrollbar {
    display: none;
  }

  .album-card {
    min-width: 184px;
    max-width: 184px;
    background: var(--glass-surface);
    border: 1px solid var(--glass-border);
    padding: 14px;
    border-radius: 14px;
    cursor: pointer;
    transition:
      background 0.22s ease,
      border-color 0.22s ease,
      transform 0.2s ease;
  }

  .album-card:hover {
    background: rgba(255, 255, 255, 0.08);
    border-color: var(--glass-border-strong);
  }

  .album-card.now-playing {
    background: var(--accent-soft);
    border-color: var(--accent-border);
  }

  /* Giữ viền sắc nét khi hover: bỏ lift 1px (rơi vào device-pixel lẻ trên
     màn hình scaled sẽ làm nhoè đường viền 1px), đổi phản hồi hover sang nền. */
  .album-card.now-playing:hover {
    transform: none;
    background: rgba(30, 215, 96, 0.24);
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
    margin-bottom: 12px;
    border-radius: 10px;
    overflow: hidden;
    box-shadow: 0 8px 20px rgba(0, 0, 0, 0.4);
  }

  .album-cover, .album-cover-placeholder {
    width: 100%;
    height: 100%;
    object-fit: cover;
  }

  .album-cover-placeholder {
    background: rgba(255, 255, 255, 0.05);
    border: 1px solid var(--glass-border);
    display: flex;
    align-items: center;
    justify-content: center;
    color: var(--text-muted);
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
</style>
