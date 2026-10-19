<script lang="ts">
  import { call, subscribe } from '../backend'
  import { onMount } from 'svelte'
  import { Download, RefreshCw, Check } from '@lucide/svelte'
  import { downloadState } from '../downloadState.svelte.ts'
  import { getDownloadQuality, getAutoFixMetadata } from '../settingsState.svelte.ts'

  type ShazamState = 'idle' | 'listening' | 'processing' | 'found' | 'not_found' | 'error'

  interface ShazamResult {
    title: string
    artist: string
    album: string
    cover_url: string
    shazam_url: string
    isrc: string
  }

  let recState: ShazamState = $state('idle')
  let result: ShazamResult | null = $state(null)
  let errorMsg = $state('')
  let countdown = $state(5)
  let history: ShazamResult[] = $state([])
  let countdownInterval: ReturnType<typeof setInterval> | null = null
  let isDownloading = $state(false)
  let allTracks: any[] = $state([])

  function normalizeString(str: string): string {
    return str.toLowerCase()
      .replace(/&/g, 'and')
      .replace(/\s*\([^)]*\)/g, '')
      .replace(/\s*\[[^\]]*\]/g, '')
      .replace(/[^a-z0-9]/g, '');
  }

  function isAlreadyDownloaded(res: ShazamResult | null): boolean {
    if (!res || !allTracks || allTracks.length === 0) return false;
    
    const sTitle = normalizeString(res.title);
    const sArtist = normalizeString(res.artist);

    return allTracks.some(t => {
      const tTitle = normalizeString(t.title);
      const tArtist = normalizeString(t.artist);
      return tTitle === sTitle && tArtist === sArtist;
    });
  }

  let downloaded = $derived(isAlreadyDownloaded(result))

  onMount(() => {
    (async () => {
      try {
        // `get_all_tracks` is not a registered command; the silent catch meant
        // the "already in library" check never worked.
        allTracks = await call('get_tracks')
      } catch (e) {
        console.error('Failed to load library tracks:', e)
        allTracks = []
      }
    })()

    // Load history from localStorage
    try {
      const saved = localStorage.getItem('shazam_history')
      if (saved) history = JSON.parse(saved)
    } catch {}

    // Listen for state changes from backend
    const unlisten = subscribe<string>('shazam-state', (event: any) => {
      if (event.payload === 'processing') {
        recState = 'processing'
        stopCountdown()
      }
    })

    const triggerHandler = () => {
      if (recState !== 'listening') {
        startRecognition()
      }
    }
    window.addEventListener('shazam-start', triggerHandler)

    return () => {
      window.removeEventListener('shazam-start', triggerHandler)
      unlisten.then((fn: any) => fn?.()).catch(() => {})
      stopCountdown()
    }
  })

  function startCountdown() {
    countdown = 5
    countdownInterval = setInterval(() => {
      countdown -= 1
      if (countdown <= 0) stopCountdown()
    }, 1000)
  }

  function stopCountdown() {
    if (countdownInterval) {
      clearInterval(countdownInterval)
      countdownInterval = null
    }
  }

  async function startRecognition() {
    recState = 'listening'
    result = null
    errorMsg = ''
    startCountdown()

    try {
      const res = await call('shazam_recognize') as ShazamResult | null
      stopCountdown()

      if (res) {
        result = res
        recState = 'found'
        // Add to history
        history = [
          res,
          ...history.filter((h) => h.title !== res.title || h.artist !== res.artist).slice(0, 19),
        ]
        localStorage.setItem('shazam_history', JSON.stringify(history))
        // Notify agent (audio.svelte.ts singleton) of the recognition result
        window.dispatchEvent(new CustomEvent('shazam-agent-result', {
          detail: { found: true, title: res.title, artist: res.artist, album: res.album }
        }))
      } else {
        recState = 'not_found'
        window.dispatchEvent(new CustomEvent('shazam-agent-result', {
          detail: { found: false }
        }))
      }
    } catch (e: any) {
      stopCountdown()
      if (e?.toString().includes('cancelled')) {
        recState = 'idle'
      } else {
        errorMsg = e?.toString() || 'Unknown error'
        recState = 'error'
        window.dispatchEvent(new CustomEvent('shazam-agent-result', {
          detail: { found: false, error: errorMsg }
        }))
      }
    }
  }

  async function cancelRecognition() {
    stopCountdown()
    try {
      await call('shazam_stop')
    } catch {}
    recState = 'idle'
  }

  async function downloadTrack() {
    if (!result || isDownloading) return
    isDownloading = true
    errorMsg = ''
    try {
      // 1. Search YouTube for the song
      const query = `${result.title} ${result.artist} audio`
      const searchResults = (await call('search_youtube', { query, limit: 1 })) as any[]
      
      if (searchResults.length === 0) {
        throw new Error("Could not find this track on YouTube to download.")
      }
      
      const targetUrl = searchResults[0].url
      const agentModel = /* resolved by the backend from shared settings */ ''
      const apiKey = /* API key lives in the OS keychain; Rust resolves it. */ ''
      const apiBaseUrl = /* resolved by the backend from shared settings */ ''
      
      // 2. Start download
      await call('download_youtube', { 
        url: targetUrl, 
        agentModel, 
        apiKey,
        apiBaseUrl,
        isPlaylist: false,
        playlistLimit: null,
        audioQuality: getDownloadQuality(),
        autoFixMetadata: getAutoFixMetadata()
      })
      
    } catch (e: any) {
      errorMsg = e?.toString() || 'Failed to download track'
      recState = 'error'
    } finally {
      isDownloading = false
    }
  }

  function retry() {
    startRecognition()
  }

  function clearHistory() {
    history = []
    localStorage.removeItem('shazam_history')
  }
</script>

<div class="shazam-view">
  <header class="shazam-header">
    <h1>Song Recognition</h1>
    <p class="subtitle">Tap the button and hold your device near the music</p>
  </header>

  <div class="shazam-main">
    <!-- Central recognition button -->
    <div class="recognition-area">
      <div
        class="orb-container"
        class:listening={recState === 'listening'}
        class:processing={recState === 'processing'}
      >
        <!-- Animated rings -->
        {#if recState === 'listening' || recState === 'processing'}
          <div class="ring ring-1"></div>
          <div class="ring ring-2"></div>
          <div class="ring ring-3"></div>
        {/if}

        <button
          type="button"
          class="orb-button"
          class:active={recState === 'listening' || recState === 'processing'}
          onclick={() => {
            if (recState === 'listening' || recState === 'processing') {
              cancelRecognition()
            } else {
              startRecognition()
            }
          }}
          aria-label={recState === 'listening' ? 'Cancel recognition' : 'Start song recognition'}
        >
          {#if recState === 'idle' || recState === 'found' || recState === 'not_found' || recState === 'error'}
            <svg
              class="mic-icon"
              viewBox="0 0 24 24"
              fill="none"
              stroke="currentColor"
              stroke-width="2"
              stroke-linecap="round"
              stroke-linejoin="round"
            >
              <path d="M12 2a3 3 0 0 0-3 3v7a3 3 0 0 0 6 0V5a3 3 0 0 0-3-3Z" />
              <path d="M19 10v2a7 7 0 0 1-14 0v-2" />
              <line x1="12" x2="12" y1="19" y2="22" />
            </svg>
          {:else if recState === 'listening'}
            <span class="countdown-display">{countdown}</span>
          {:else if recState === 'processing'}
            <div class="spinner"></div>
          {/if}
        </button>
      </div>

      <p class="state-label">
        {#if recState === 'idle'}
          Tap to recognize
        {:else if recState === 'listening'}
          Listening…
        {:else if recState === 'processing'}
          Identifying song…
        {:else if recState === 'found'}
          Song found!
        {:else if recState === 'not_found'}
          No match found
        {:else if recState === 'error'}
          Something went wrong
        {/if}
      </p>
    </div>

    <!-- Result card -->
    {#if recState === 'found' && result}
      <div class="result-card fade-in">
        {#if result.cover_url}
          <img src={result.cover_url} alt="Cover art" class="result-cover" />
        {:else}
          <div class="result-cover-placeholder">
            <svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.5">
              <path d="M9 18V5l12-2v13" />
              <circle cx="6" cy="18" r="3" /><circle cx="18" cy="16" r="3" />
            </svg>
          </div>
        {/if}
        <div class="result-info">
          <h2 class="result-title">{result.title}</h2>
          <p class="result-artist">{result.artist}</p>
          {#if result.album}
            <p class="result-album">{result.album}</p>
          {/if}
        </div>
        <div class="result-actions">
          <button 
            type="button" 
            class="action-btn download-btn" 
            class:is-downloaded={downloaded}
            onclick={downloadTrack}
            disabled={downloaded || isDownloading || downloadState.phase === 'downloading' || downloadState.phase === 'converting'}
          >
            {#if downloaded}
              <Check size={16} /> Downloaded
            {:else if isDownloading}
              <RefreshCw class="spin" size={16} /> Downloading...
            {:else}
              <Download size={16} /> Download
            {/if}
          </button>
          {#if result.shazam_url}
            <a
              href={result.shazam_url}
              target="_blank"
              rel="noopener"
              class="action-btn shazam-link"
            >
              Open in Shazam
            </a>
          {/if}
          <button type="button" class="action-btn retry-btn" onclick={retry}>
            Recognize again
          </button>
        </div>
      </div>
    {/if}

    {#if recState === 'not_found'}
      <div class="empty-state fade-in">
        <p>
          We couldn't identify this song. Try again with clearer audio or move closer to the source.
        </p>
        <button type="button" class="action-btn retry-btn" onclick={retry}>Try again</button>
      </div>
    {/if}

    {#if recState === 'error'}
      <div class="empty-state fade-in error-state">
        <p>{errorMsg}</p>
        <button type="button" class="action-btn retry-btn" onclick={retry}>Try again</button>
      </div>
    {/if}
  </div>

  <!-- History -->
  {#if history.length > 0}
    <div class="history-section">
      <div class="history-header">
        <h3>Recent recognitions</h3>
        <button type="button" class="clear-btn" onclick={clearHistory}>Clear all</button>
      </div>
      <div class="history-list">
        {#each history as item, i (item.title + item.artist + i)}
          <div class="history-item">
            {#if item.cover_url}
              <img src={item.cover_url} alt="" class="history-cover" />
            {:else}
              <div class="history-cover-placeholder">♪</div>
            {/if}
            <div class="history-info">
              <span class="history-title">{item.title}</span>
              <span class="history-artist">{item.artist}</span>
            </div>
          </div>
        {/each}
      </div>
    </div>
  {/if}
</div>

<style>
  .shazam-view {
    display: flex;
    flex-direction: column;
    gap: 32px;
    padding: 32px;
    height: 100%;
    overflow-y: auto;
    box-sizing: border-box;
  }

  .shazam-header {
    text-align: center;
  }

  .shazam-header h1 {
    font-size: 28px;
    font-weight: 800;
    color: var(--text-h);
    margin: 0;
    letter-spacing: -0.02em;
  }

  .subtitle {
    color: var(--text-muted);
    font-size: 14px;
    margin: 8px 0 0;
  }

  .shazam-main {
    display: flex;
    flex-direction: column;
    align-items: center;
    gap: 32px;
  }

  .recognition-area {
    display: flex;
    flex-direction: column;
    align-items: center;
    gap: 20px;
  }

  /* ── Orb button with animated rings ── */
  .orb-container {
    position: relative;
    width: 180px;
    height: 180px;
    display: flex;
    align-items: center;
    justify-content: center;
  }

  .ring {
    position: absolute;
    inset: 0;
    border-radius: 50%;
    border: 2px solid var(--accent);
    opacity: 0;
    animation: pulse-ring 2s ease-out infinite;
  }

  .ring-1 {
    animation-delay: 0s;
  }
  .ring-2 {
    animation-delay: 0.6s;
  }
  .ring-3 {
    animation-delay: 1.2s;
  }

  @keyframes pulse-ring {
    0% {
      transform: scale(0.6);
      opacity: 0.6;
    }
    100% {
      transform: scale(1.4);
      opacity: 0;
    }
  }

  .orb-button {
    width: 120px;
    height: 120px;
    border-radius: 50%;
    border: none;
    background: radial-gradient(
      circle at 35% 35%,
      rgba(var(--accent-rgb), 0.35),
      rgba(var(--accent-rgb), 0.12)
    );
    backdrop-filter: var(--glass-blur);
    border: 2px solid rgba(var(--accent-rgb), 0.4);
    color: var(--accent);
    cursor: pointer;
    display: flex;
    align-items: center;
    justify-content: center;
    transition: all 0.35s cubic-bezier(0.4, 0, 0.2, 1);
    box-shadow:
      0 0 40px rgba(var(--accent-rgb), 0.15),
      0 0 80px rgba(var(--accent-rgb), 0.05);
    z-index: 2;
  }

  .orb-button:hover {
    transform: scale(1.06);
    box-shadow:
      0 0 50px rgba(var(--accent-rgb), 0.25),
      0 0 100px rgba(var(--accent-rgb), 0.1);
    border-color: rgba(var(--accent-rgb), 0.7);
  }

  .orb-button:active {
    transform: scale(0.96);
  }

  .orb-button.active {
    background: radial-gradient(
      circle at 35% 35%,
      rgba(var(--accent-rgb), 0.55),
      rgba(var(--accent-rgb), 0.25)
    );
    border-color: var(--accent);
    box-shadow:
      0 0 60px rgba(var(--accent-rgb), 0.3),
      0 0 120px rgba(var(--accent-rgb), 0.1);
  }

  .mic-icon {
    width: 36px;
    height: 36px;
  }

  .countdown-display {
    font-size: 36px;
    font-weight: 800;
    color: var(--text-h);
    animation: countdown-pulse 1s ease-in-out infinite;
  }

  @keyframes countdown-pulse {
    0%,
    100% {
      transform: scale(1);
      opacity: 1;
    }
    50% {
      transform: scale(1.15);
      opacity: 0.7;
    }
  }

  .spinner {
    width: 32px;
    height: 32px;
    border: 3px solid rgba(255, 255, 255, 0.15);
    border-top-color: var(--accent);
    border-radius: 50%;
    animation: spin 0.8s linear infinite;
  }

  @keyframes spin {
    to {
      transform: rotate(360deg);
    }
  }

  .state-label {
    font-size: 15px;
    font-weight: 600;
    color: var(--text-secondary);
    text-align: center;
    min-height: 22px;
  }

  /* ── Result card ── */
  .result-card {
    display: flex;
    flex-direction: column;
    align-items: center;
    gap: 20px;
    padding: 28px;
    border-radius: 20px;
    background: var(--glass);
    backdrop-filter: var(--glass-blur);
    border: 1px solid var(--glass-border-strong);
    max-width: 380px;
    width: 100%;
    box-shadow: var(--shadow-glass);
  }

  .result-cover {
    width: 160px;
    height: 160px;
    border-radius: 16px;
    object-fit: cover;
    box-shadow: 0 12px 40px rgba(0, 0, 0, 0.5);
  }

  .result-cover-placeholder {
    width: 160px;
    height: 160px;
    border-radius: 16px;
    background: var(--glass-raised);
    display: flex;
    align-items: center;
    justify-content: center;
    color: var(--text-muted);
  }

  .result-cover-placeholder svg {
    width: 48px;
    height: 48px;
  }

  .result-info {
    text-align: center;
  }

  .result-title {
    font-size: 22px;
    font-weight: 700;
    color: var(--text-h);
    margin: 0;
    letter-spacing: -0.01em;
  }

  .result-artist {
    font-size: 15px;
    color: var(--text-secondary);
    margin: 6px 0 0;
  }

  .result-album {
    font-size: 13px;
    color: var(--text-muted);
    margin: 4px 0 0;
  }

  .result-actions {
    display: flex;
    gap: 12px;
    flex-wrap: wrap;
    justify-content: center;
  }

  .action-btn {
    padding: 10px 22px;
    border-radius: 999px;
    font-size: 13px;
    font-weight: 600;
    cursor: pointer;
    transition: all 0.2s ease;
    text-decoration: none;
    display: inline-flex;
    align-items: center;
  }

  .shazam-link {
    background: var(--glass-raised);
    color: var(--text-secondary);
    border: 1px solid var(--glass-border);
  }

  .shazam-link:hover {
    background: var(--glass-hover);
    color: var(--text-h);
  }

  .download-btn {
    background: var(--accent);
    color: #000;
    border: none;
    gap: 6px;
  }

  .download-btn:hover:not(:disabled) {
    transform: translateY(-1px);
    box-shadow: 0 4px 12px rgba(var(--accent-rgb), 0.3);
  }
  
  .download-btn.is-downloaded {
    background: var(--glass-raised);
    color: var(--text-secondary);
    border: 1px solid var(--glass-border);
    cursor: default;
  }
  
  .download-btn:disabled {
    opacity: 0.5;
    cursor: not-allowed;
  }
  
  :global(.spin) {
    animation: spin 1s linear infinite;
  }

  .retry-btn {
    background: var(--glass-raised);
    color: var(--text-secondary);
    border: 1px solid var(--glass-border);
  }

  .retry-btn:hover {
    background: var(--glass-hover);
    color: var(--text-h);
  }

  /* ── Empty / error states ── */
  .empty-state {
    text-align: center;
    max-width: 380px;
    display: flex;
    flex-direction: column;
    align-items: center;
    gap: 16px;
  }

  .empty-state p {
    color: var(--text-muted);
    font-size: 14px;
    line-height: 1.6;
  }

  .error-state p {
    color: var(--text-error);
  }

  /* ── History section ── */
  .history-section {
    display: flex;
    flex-direction: column;
    gap: 14px;
    border-top: 1px solid var(--glass-border);
    padding-top: 24px;
  }

  .history-header {
    display: flex;
    align-items: center;
    justify-content: space-between;
  }

  .history-header h3 {
    font-size: 16px;
    font-weight: 700;
    color: var(--text-h);
    margin: 0;
  }

  .clear-btn {
    background: none;
    border: none;
    color: var(--text-muted);
    font-size: 12px;
    font-weight: 500;
    cursor: pointer;
    transition: color 0.2s;
    padding: 4px 8px;
  }

  .clear-btn:hover {
    color: var(--text-error);
  }

  .history-list {
    display: flex;
    flex-direction: column;
    gap: 4px;
  }

  .history-item {
    display: flex;
    align-items: center;
    gap: 14px;
    padding: 10px 14px;
    border-radius: 12px;
    transition: background 0.2s;
  }

  .history-item:hover {
    background: var(--glass-raised);
  }

  .history-cover {
    width: 44px;
    height: 44px;
    border-radius: 8px;
    object-fit: cover;
    flex-shrink: 0;
  }

  .history-cover-placeholder {
    width: 44px;
    height: 44px;
    border-radius: 8px;
    background: var(--glass-raised);
    display: flex;
    align-items: center;
    justify-content: center;
    font-size: 18px;
    color: var(--text-muted);
    flex-shrink: 0;
  }

  .history-info {
    display: flex;
    flex-direction: column;
    gap: 2px;
    min-width: 0;
  }

  .history-title {
    font-size: 14px;
    font-weight: 600;
    color: var(--text-h);
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }

  .history-artist {
    font-size: 12px;
    color: var(--text-muted);
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }
</style>
