<script lang="ts">
  import { call, subscribe } from '../backend'
  import { onMount } from 'svelte'
  import { Download, RefreshCw, Check, Music, Mic } from '@lucide/svelte'
  import { downloadState } from '../downloadState.svelte.ts'
  import { getDownloadQuality, getAutoFixMetadata } from '../settingsState.svelte.ts'
  import {
    formatShazamError,
    isAlreadyDownloaded,
    type ShazamResult,
    type ShazamState,
  } from '../shazamUtils'
  import { resolveCoverUrl } from '../audio.svelte.ts'
  import { createBrokenImageTracker } from '../brokenImages.svelte.ts'
  import { safeExternalHref } from '../security'
  import { safeLocalGet, safeLocalSet, safeLocalRemove } from '../storage'
  import { i18n } from '../i18n/index.svelte.ts'

  const covers = createBrokenImageTracker()

  let recState: ShazamState = $state('idle')
  let result: ShazamResult | null = $state(null)
  let errorMsg = $state('')
  let recordingDurationSecs = $state(8)
  let countdown = $state(8)
  let inputLevel = $state(0)
  let activeMicName = $state('')
  let availableMics: string[] = $state([])
  let selectedMic = $state(safeLocalGet('omni_shazam_input_device') || '')
  let history: ShazamResult[] = $state([])
  let countdownInterval: ReturnType<typeof setInterval> | null = null
  let isDownloading = $state(false)
  let allTracks: any[] = $state([])
  let currentAgentSessionId: string | null = null
  let recognitionSeq = 0

  let downloaded = $derived(isAlreadyDownloaded(result, allTracks))

  async function refreshTracks() {
    try {
      // `get_all_tracks` is not a registered command; the silent catch meant
      // the "already in library" check never worked.
      allTracks = await call('get_tracks')
    } catch (e) {
      console.error('Failed to load library tracks:', e)
      allTracks = []
    }
  }

  function selectMic(name: string) {
    selectedMic = name
    if (name) {
      safeLocalSet('omni_shazam_input_device', name)
    } else {
      safeLocalRemove('omni_shazam_input_device')
    }
  }

  onMount(() => {
    void refreshTracks()

    // Load history from localStorage
    try {
      const saved = safeLocalGet('shazam_history')
      if (saved) history = JSON.parse(saved)
    } catch {}

    // Listen for state changes from backend
    const unlistenState = subscribe<string>('shazam-state', (event: any) => {
      if (event.payload === 'processing' && recState === 'listening') {
        recState = 'processing'
        inputLevel = 0
        stopCountdown()
      }
    })

    const unlistenLevel = subscribe<{
      level?: number
      peak?: number
      device?: string
      devices?: string[]
      duration_secs?: number
    }>('shazam-level', (event: any) => {
      const p = event.payload || {}
      if (typeof p.level === 'number' && Number.isFinite(p.level)) {
        inputLevel = Math.max(0, Math.min(1, p.level))
      }
      if (typeof p.device === 'string' && p.device.trim()) {
        activeMicName = p.device.trim()
      }
      if (Array.isArray(p.devices)) {
        availableMics = p.devices.filter((d: unknown): d is string => typeof d === 'string' && d.trim().length > 0)
      }
      if (typeof p.duration_secs === 'number' && Number.isFinite(p.duration_secs) && p.duration_secs >= 3) {
        const rounded = Math.ceil(p.duration_secs)
        if (rounded !== recordingDurationSecs) {
          recordingDurationSecs = rounded
          if (recState === 'listening' && countdown > rounded) {
            countdown = rounded
          }
        }
      }
    })

    const unlistenMeta = subscribe('metadata_fixed', () => {
      void refreshTracks()
    })
    const unlistenLib = subscribe('library-updated', () => {
      void refreshTracks()
    })

    const triggerHandler = (e: Event) => {
      currentAgentSessionId = (e as CustomEvent)?.detail?.agent_session_id || null
      if (recState !== 'listening' && recState !== 'processing') {
        void startRecognition()
      }
    }
    window.addEventListener('shazam-start', triggerHandler)

    return () => {
      window.removeEventListener('shazam-start', triggerHandler)
      unlistenState.then((fn: any) => fn?.()).catch(() => {})
      unlistenLevel.then((fn: any) => fn?.()).catch(() => {})
      unlistenMeta.then((fn: any) => fn?.()).catch(() => {})
      unlistenLib.then((fn: any) => fn?.()).catch(() => {})
      stopCountdown()
      if (recState === 'listening' && !currentAgentSessionId) {
        call('shazam_stop').catch(() => {})
      }
    }
  })

  function startCountdown() {
    stopCountdown()
    countdown = recordingDurationSecs
    countdownInterval = setInterval(() => {
      if (countdown <= 1) {
        countdown = 0
        stopCountdown()
        return
      }
      countdown -= 1
    }, 1000)
  }

  function stopCountdown() {
    if (countdownInterval) {
      clearInterval(countdownInterval)
      countdownInterval = null
    }
  }

  async function startRecognition() {
    if (recState === 'listening' || recState === 'processing') return
    const seq = ++recognitionSeq
    recState = 'listening'
    result = null
    errorMsg = ''
    inputLevel = 0
    startCountdown()

    try {
      const res = (selectedMic
        ? await call('shazam_recognize', { deviceName: selectedMic })
        : await call('shazam_recognize')) as ShazamResult | null
      if (seq !== recognitionSeq) return
      stopCountdown()
      inputLevel = 0

      if (res) {
        result = res
        recState = 'found'
        // Add to history
        history = [
          res,
          ...history.filter((h) => h.title !== res.title || h.artist !== res.artist).slice(0, 19),
        ]
        safeLocalSet('shazam_history', JSON.stringify(history))
        // Notify agent (audio.svelte.ts singleton) of the recognition result
        const agentSessionIdToReport = currentAgentSessionId
        currentAgentSessionId = null
        window.dispatchEvent(new CustomEvent('shazam-agent-result', {
          detail: { found: true, title: res.title, artist: res.artist, album: res.album, agent_session_id: agentSessionIdToReport }
        }))
      } else {
        recState = 'not_found'
        const agentSessionIdToReport = currentAgentSessionId
        currentAgentSessionId = null
        window.dispatchEvent(new CustomEvent('shazam-agent-result', {
          detail: { found: false, agent_session_id: agentSessionIdToReport }
        }))
      }
    } catch (e: any) {
      if (seq !== recognitionSeq) return
      stopCountdown()
      if (e?.toString().includes('cancelled')) {
        currentAgentSessionId = null
        inputLevel = 0
        recState = 'idle'
      } else {
        errorMsg = formatShazamError(e)
        inputLevel = 0
        recState = 'error'
        const agentSessionIdToReport = currentAgentSessionId
        currentAgentSessionId = null
        window.dispatchEvent(new CustomEvent('shazam-agent-result', {
          detail: { found: false, error: errorMsg, agent_session_id: agentSessionIdToReport }
        }))
      }
    }
  }

  async function cancelRecognition() {
    recognitionSeq += 1
    stopCountdown()
    currentAgentSessionId = null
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
        throw new Error(i18n.t('shazam.not_found_youtube'))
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
      try {
        allTracks = await call('get_tracks')
      } catch {}
      
    } catch (e: any) {
      errorMsg = formatShazamError(e, i18n.t('shazam.download_failed'))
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
    safeLocalRemove('shazam_history')
  }
</script>

<div class="shazam-view">
  <header class="shazam-header">
    <h1>{i18n.t('shazam.title')}</h1>
    <p class="subtitle">{i18n.t('shazam.subtitle')}</p>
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
          aria-label={recState === 'listening' || recState === 'processing' ? i18n.t('shazam.cancel') : i18n.t('shazam.start')}
        >
          {#if recState === 'idle' || recState === 'found' || recState === 'not_found' || recState === 'error'}
            <Mic size={36} aria-hidden="true" />
          {:else if recState === 'listening'}
            <span class="countdown-display">{countdown}</span>
          {:else if recState === 'processing'}
            <div class="spinner"></div>
          {/if}
        </button>
      </div>

      <p class="state-label">
        {#if recState === 'idle'}
          {i18n.t('shazam.tap_to_recognize')}
        {:else if recState === 'listening'}
          {i18n.t('shazam.listening')}
        {:else if recState === 'processing'}
          {i18n.t('shazam.identifying')}
        {:else if recState === 'found'}
          {i18n.t('shazam.found')}
        {:else if recState === 'not_found'}
          {i18n.t('shazam.not_found')}
        {:else if recState === 'error'}
          {i18n.t('shazam.error')}
        {/if}
      </p>

      {#if recState === 'listening' || activeMicName || availableMics.length > 1}
        <div class="mic-status">
          {#if recState === 'listening'}
            <div class="mic-meter" aria-hidden="true">
              <div class="mic-meter-fill" style={`width: ${Math.round(inputLevel * 100)}%`}></div>
            </div>
          {/if}
          {#if activeMicName}
            <span class="mic-active-pill">
              <Mic size={12} aria-hidden="true" />
              <span>{activeMicName}</span>
            </span>
          {/if}
          {#if availableMics.length > 1}
            <div class="mic-chips" role="group">
              <button
                type="button"
                class="mic-chip"
                class:active={!selectedMic}
                disabled={recState === 'listening' || recState === 'processing'}
                onclick={() => selectMic('')}
              >
                Auto
              </button>
              {#each availableMics as mic (mic)}
                <button
                  type="button"
                  class="mic-chip"
                  class:active={selectedMic === mic}
                  disabled={recState === 'listening' || recState === 'processing'}
                  onclick={() => selectMic(mic)}
                >
                  {mic}
                </button>
              {/each}
            </div>
          {/if}
        </div>
      {/if}
    </div>

    <!-- Result card -->
    {#if recState === 'found' && result}
      <div class="result-card fade-in">
        {#if covers.usable(resolveCoverUrl(result.cover_url))}
          <img src={covers.usable(resolveCoverUrl(result.cover_url))} alt={i18n.t('shazam.cover_alt')} class="result-cover" loading="lazy" decoding="async" onerror={covers.handleError} />
        {:else}
          <div class="result-cover-placeholder">
            <Music size={44} aria-hidden="true" />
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
              <Check size={16} /> {i18n.t('shazam.downloaded')}
            {:else if isDownloading}
              <RefreshCw class="spin" size={16} /> {i18n.t('shazam.downloading')}
            {:else}
              <Download size={16} /> {i18n.t('shazam.download')}
            {/if}
          </button>
          {#if safeExternalHref(result.shazam_url)}
            <a
              href={safeExternalHref(result.shazam_url)}
              target="_blank"
              rel="noopener noreferrer"
              class="action-btn shazam-link"
            >
              {i18n.t('shazam.open_in_shazam')}
            </a>
          {/if}
          <button type="button" class="action-btn retry-btn" onclick={retry}>
            {i18n.t('shazam.recognize_again')}
          </button>
        </div>
      </div>
    {/if}

    {#if recState === 'not_found'}
      <div class="empty-state fade-in">
        <p>
          {i18n.t('shazam.not_found_desc')}
        </p>
        <button type="button" class="action-btn retry-btn" onclick={retry}>{i18n.t('shazam.try_again')}</button>
      </div>
    {/if}

    {#if recState === 'error'}
      <div class="empty-state fade-in error-state">
        <p>{errorMsg}</p>
        <button type="button" class="action-btn retry-btn" onclick={retry}>{i18n.t('shazam.try_again')}</button>
      </div>
    {/if}
  </div>

  <!-- History -->
  {#if history.length > 0}
    <div class="history-section">
      <div class="history-header">
        <h3>{i18n.t('shazam.recent_recognitions')}</h3>
        <button type="button" class="clear-btn" onclick={clearHistory}>{i18n.t('shazam.clear_all')}</button>
      </div>
      <div class="history-list">
        {#each history as item, i (item.title + item.artist + i)}
          <div class="history-item">
            {#if covers.usable(resolveCoverUrl(item.cover_url))}
              <img src={covers.usable(resolveCoverUrl(item.cover_url))} alt="" class="history-cover" loading="lazy" decoding="async" onerror={covers.handleError} />
            {:else}
              <div class="history-cover-placeholder"><Music size={18} aria-hidden="true" /></div>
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
    gap: 28px;
    padding: 28px 32px;
    height: 100%;
    overflow-y: auto;
    box-sizing: border-box;
  }

  .shazam-header {
    text-align: left;
    display: flex;
    flex-direction: column;
    gap: 4px;
  }

  .shazam-header h1 {
    font-size: 30px;
    font-weight: 800;
    color: var(--text-h);
    margin: 0;
    letter-spacing: -0.03em;
    line-height: 1.15;
  }

  .subtitle {
    color: var(--text-secondary);
    font-size: 13.5px;
    margin: 0;
  }

  .shazam-main {
    display: flex;
    flex-direction: column;
    align-items: center;
    justify-content: center;
    flex: 1 1 auto;
    padding: 16px 0;
    gap: 28px;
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

  .mic-status {
    display: flex;
    flex-direction: column;
    align-items: center;
    gap: 10px;
    max-width: 480px;
    width: 100%;
  }

  .mic-meter {
    width: min(220px, 70vw);
    height: 6px;
    border-radius: 999px;
    background: var(--glass-raised);
    border: 1px solid var(--glass-border);
    overflow: hidden;
  }

  .mic-meter-fill {
    height: 100%;
    border-radius: 999px;
    background: var(--accent);
    transition: width 90ms linear;
  }

  .mic-active-pill {
    display: inline-flex;
    align-items: center;
    gap: 6px;
    padding: 4px 12px;
    border-radius: 999px;
    font-size: 12px;
    color: var(--text-secondary);
    background: var(--glass);
    border: 1px solid var(--glass-border);
  }

  .mic-chips {
    display: flex;
    flex-wrap: wrap;
    justify-content: center;
    gap: 6px;
  }

  .mic-chip {
    padding: 4px 11px;
    border-radius: 999px;
    font-size: 11.5px;
    font-weight: 500;
    background: var(--glass-raised);
    color: var(--text-muted);
    border: 1px solid var(--glass-border);
    cursor: pointer;
    transition: all 0.15s ease;
  }

  .mic-chip:hover:not(:disabled) {
    color: var(--text-h);
    background: var(--glass-hover);
  }

  .mic-chip.active {
    background: rgba(var(--accent-rgb), 0.18);
    color: var(--accent);
    border-color: rgba(var(--accent-rgb), 0.45);
  }

  .mic-chip:disabled {
    opacity: 0.6;
    cursor: not-allowed;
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
    color: #06130b;
    font-weight: 700;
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

  @container app-main (inline-size < 640px) {
    .shazam-view {
      padding: 18px 16px;
      gap: 20px;
    }

    .shazam-header h1 {
      font-size: 24px;
    }

    .result-card {
      padding: 20px;
    }
  }

  @media (max-width: 720px) {
    .shazam-view {
      padding: 18px 16px;
      gap: 20px;
    }

    .shazam-header h1 {
      font-size: 24px;
    }

    .result-card {
      padding: 20px;
    }
  }
</style>
