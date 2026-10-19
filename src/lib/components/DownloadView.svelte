<script lang="ts">
  import { call } from '../backend'
  import { onMount } from 'svelte';
  import { Download, Link2, RefreshCw, CircleCheck, CircleAlert, Music, Search, Check } from '@lucide/svelte';
  import { downloadState } from '../downloadState.svelte.ts';
  import { i18n } from '../i18n/index.svelte.ts';
  import { isYouTubeUrl, formatViewCount } from '../youtubeUtils';
  import { getDownloadQuality, getAutoFixMetadata } from '../settingsState.svelte.ts';

  interface YouTubeResult {
    id: string
    title: string
    url: string
    channel: string
    duration_string: string
    thumbnail_url: string
    view_count: number
  }

  let url = $state('');
  let isPlaylist = $state(false);
  let playlistLimitType = $state('all');
  let playlistCustomLimit = $state(30);
  let statusMessage = $state('');

  // YouTube search state
  let searchResults: YouTubeResult[] = $state([]);
  let isSearching = $state(false);
  let searchError = $state('');
  let allTracks: any[] = $state([]);

  async function refreshAllTracks() {
    try {
      // The registered command is `get_tracks` — `get_all_tracks` does not
      // exist, and the empty catch hid the error, so `allTracks` stayed empty
      // and isResultDownloaded() always returned false.
      allTracks = await call('get_tracks');
    } catch (e) {
      console.error('Failed to load library tracks:', e);
      allTracks = [];
    }
  }

  onMount(() => {
    refreshAllTracks()
    
    const reloadListener = () => {
      refreshAllTracks()
    }
    window.addEventListener('reloadTracks', reloadListener)
    
    return () => {
      window.removeEventListener('reloadTracks', reloadListener)
    }
  })

  function normalizeString(str: string): string {
    return str.toLowerCase()
      .replace(/&/g, 'and')
      .replace(/\s*\([^)]*\)/g, '') // remove text in parens
      .replace(/\s*\[[^\]]*\]/g, '') // remove text in brackets
      .replace(/[^a-z0-9]/g, ''); // remove non-alphanumeric
  }

  function isResultDownloaded(youtubeResult: YouTubeResult): boolean {
    const ytTitle = normalizeString(youtubeResult.title);
    const ytChannel = normalizeString(youtubeResult.channel);
    
    return allTracks.some(t => {
      const tTitle = normalizeString(t.title);
      const tArtist = normalizeString(t.artist);
      
      // Check if the normalized local title is contained in the normalized youtube title
      // and if the normalized local artist is contained in the youtube title or channel
      if (tTitle.length > 2 && ytTitle.includes(tTitle) && (ytTitle.includes(tArtist) || ytChannel.includes(tArtist))) {
        return true;
      }
      return false;
    });
  }

  async function handleSearchOrDownload() {
    const input = url.trim();
    if (!input) return;

    if (isYouTubeUrl(input)) {
      // Direct URL → download immediately
      handleDownload(input);
    } else {
      // Text query → search YouTube
      await searchYouTube(input);
    }
  }

  async function searchYouTube(query: string) {
    isSearching = true;
    searchError = '';
    searchResults = [];

    try {
      const results = (await call('search_youtube', { query, limit: 8 })) as YouTubeResult[];
      searchResults = results;
      if (results.length === 0) {
        searchError = 'No results found. Try a different search term.';
      }
    } catch (err: any) {
      searchError = String(err);
    } finally {
      isSearching = false;
    }
  }

  async function handleDownload(downloadUrl?: string) {
    const targetUrl = downloadUrl || url.trim();
    if (!targetUrl) return;
    
    statusMessage = '';
    try {
      const agentModel = /* resolved by the backend from shared settings */ '';
      const apiKey = /* API key lives in the OS keychain; Rust resolves it. */ '';
      const apiBaseUrl = /* resolved by the backend from shared settings */ '';
      
      let playlistLimit: number | null = null;
      if (isPlaylist) {
        if (playlistLimitType !== 'all') {
          playlistLimit = playlistLimitType === 'custom' ? playlistCustomLimit : parseInt(playlistLimitType, 10);
        }
      }

      await call('download_youtube', { 
        url: targetUrl, 
        agentModel, 
        apiKey,
        apiBaseUrl,
        isPlaylist,
        playlistLimit,
        audioQuality: getDownloadQuality(),
        autoFixMetadata: getAutoFixMetadata()
      });
      if (!downloadUrl) url = ''; // clear input only if it was the direct input
      isPlaylist = false;
    } catch (err) {
      statusMessage = i18n.t('views.download_error', { error: String(err) });
    }
  }

  function downloadResult(result: YouTubeResult) {
    handleDownload(result.url);
  }

  const phaseKeys: Record<string, string> = {
    downloading: 'views.phase_downloading',
    converting: 'views.phase_converting',
    processing: 'views.phase_processing',
    done: 'views.phase_done',
    error: 'views.phase_error',
  };
</script>

<div class="download-container">
  <div class="header">
    <h1><Download size={32} class="icon" /> {i18n.t('views.download_title')}</h1>
    <p>Paste a YouTube URL or search by song name</p>
  </div>

  <div class="input-area">
    <div class="input-wrapper">
      <div class="link-icon">
        {#if !isYouTubeUrl(url) && url.trim().length > 0}
          <Search size={20} />
        {:else}
          <Link2 size={20} />
        {/if}
      </div>
      <input 
        type="text" 
        bind:value={url} 
        placeholder="Search songs or paste YouTube URL..." 
        onkeydown={(e) => e.key === 'Enter' && handleSearchOrDownload()}
        disabled={downloadState.phase === 'downloading' || downloadState.phase === 'converting'}
      />
    </div>
    
    <button class="download-btn" onclick={handleSearchOrDownload} disabled={downloadState.phase === 'downloading' || downloadState.phase === 'converting' || !url.trim()}>
      {#if downloadState.phase === 'downloading' || downloadState.phase === 'converting'}
        <RefreshCw class="spin" size={20} /> {i18n.t('views.downloading')}
      {:else if isSearching}
        <RefreshCw class="spin" size={20} /> Searching...
      {:else if !isYouTubeUrl(url) && url.trim().length > 0}
        <Search size={20} /> Search
      {:else}
        Download
      {/if}
    </button>
  </div>

  <div class="options-area">
    <label class="checkbox-label">
      <input type="checkbox" bind:checked={isPlaylist} disabled={downloadState.phase === 'downloading' || downloadState.phase === 'converting'} />
      <span>{i18n.t('views.download_playlist')}</span>
    </label>
    
    {#if isPlaylist}
      <div class="limit-selector" class:disabled={downloadState.phase === 'downloading' || downloadState.phase === 'converting'}>
        <span class="limit-label">Limit:</span>
        <select bind:value={playlistLimitType} disabled={downloadState.phase === 'downloading' || downloadState.phase === 'converting'}>
          <option value="all">All (No limit)</option>
          <option value="30">30 tracks</option>
          <option value="50">50 tracks</option>
          <option value="70">70 tracks</option>
          <option value="custom">Custom...</option>
        </select>
        
        {#if playlistLimitType === 'custom'}
          <input 
            type="number" 
            bind:value={playlistCustomLimit} 
            min="1" 
            max="1000"
            class="custom-limit-input"
            disabled={downloadState.phase === 'downloading' || downloadState.phase === 'converting'}
          />
        {/if}
      </div>
    {/if}
  </div>

  {#if statusMessage}
    <div class="status-msg error">
      <CircleAlert size={18} />
      {statusMessage}
    </div>
  {/if}

  <!-- YouTube Search Results -->
  {#if isSearching}
    <div class="search-loading">
      <div class="search-spinner"></div>
      <p>Searching YouTube...</p>
    </div>
  {/if}

  {#if searchError && !isSearching}
    <div class="status-msg error">
      <CircleAlert size={18} />
      {searchError}
    </div>
  {/if}

  {#if searchResults.length > 0}
    <div class="search-results">
      <div class="results-header">
        <h3>Search Results</h3>
        <button type="button" class="clear-results" onclick={() => { searchResults = []; searchError = ''; }}>Clear</button>
      </div>
      <div class="results-grid">
        {#each searchResults as result (result.id)}
          {@const downloaded = isResultDownloaded(result)}
          <div class="result-card">
            <div class="result-thumb-wrap">
              <img src={result.thumbnail_url} alt="" class="result-thumb" loading="lazy" />
              <span class="result-duration">{result.duration_string}</span>
            </div>
            <div class="result-body">
              <h4 class="result-title" title={result.title}>{result.title}</h4>
              <div class="result-meta">
                <span class="result-channel">{result.channel}</span>
                {#if result.view_count > 0}
                  <span class="result-views">{formatViewCount(result.view_count)} views</span>
                {/if}
              </div>
            </div>
            <button
              type="button"
              class="result-download-btn"
              class:is-downloaded={downloaded}
              onclick={() => downloadResult(result)}
              disabled={downloaded || downloadState.phase === 'downloading' || downloadState.phase === 'converting'}
              title={downloaded ? "Already downloaded" : "Download this track"}
            >
              {#if downloaded}
                <Check size={18} />
              {:else}
                <Download size={18} />
              {/if}
            </button>
          </div>
        {/each}
      </div>
    </div>
  {/if}

  {#if downloadState.isActive}
    <div class="progress-card" class:done={downloadState.phase === 'done'} class:error={downloadState.phase === 'error'}>
      <div class="progress-header">
        <div class="progress-icon">
          {#if downloadState.phase === 'done'}
            <CircleCheck size={22} />
          {:else if downloadState.phase === 'error'}
            <CircleAlert size={22} />
          {:else}
            <Music size={22} />
          {/if}
        </div>
        <div class="progress-info">
          <span class="progress-label">{i18n.t(phaseKeys[downloadState.phase] || 'views.phase_downloading')}</span>
          <span class="progress-detail">
            {#if downloadState.phase === 'processing' && downloadState.errorMessage}
              <span class="badge">{downloadState.errorMessage}</span>
            {/if}
            {downloadState.title.length > 60 ? downloadState.title.substring(0, 60) + '...' : downloadState.title}
          </span>
        </div>
        <span class="progress-pct">{downloadState.percent}%</span>
      </div>
      
      <div class="progress-bar-track">
        <div 
          class="progress-bar-fill"
          class:indeterminate={downloadState.phase === 'processing'}
          style="width: {downloadState.phase === 'processing' ? '100%' : `${downloadState.percent}%`}"
        ></div>
      </div>

      {#if downloadState.phase === 'error' && downloadState.errorMessage}
        <div class="error-detail">{downloadState.errorMessage}</div>
      {/if}
    </div>
  {/if}

  <div class="instructions">
    <h3>{i18n.t('views.how_it_works')}</h3>
    <ol>
      <li><strong>Search:</strong> Type a song name and press Enter to find it on YouTube</li>
      <li><strong>Or paste:</strong> Paste a YouTube URL directly to download</li>
      <li>{i18n.t('views.step_3')}</li>
      <li>{i18n.t('views.step_4')}</li>
    </ol>
  </div>
</div>

<style>
  .download-container {
    padding: 24px 32px;
    height: 100%;
    box-sizing: border-box;
    display: flex;
    flex-direction: column;
    gap: 32px;
    max-width: 800px;
    margin: 0 auto;
    overflow-y: auto;
  }
  .header h1 {
    font-size: 2.5rem;
    margin: 0 0 8px 0;
    display: flex;
    align-items: center;
    gap: 12px;
    letter-spacing: -0.5px;
  }
  .header p {
    color: var(--text-secondary);
    font-size: 1rem;
    margin: 0;
  }

  .input-area {
    display: flex;
    gap: 12px;
  }
  .options-area {
    margin-top: -16px;
    margin-bottom: 8px;
  }
  .checkbox-label {
    display: flex;
    align-items: center;
    gap: 8px;
    font-size: 0.9rem;
    color: var(--text-secondary);
    cursor: pointer;
  }
  .checkbox-label input {
    cursor: pointer;
    accent-color: var(--accent);
  }
  .limit-selector {
    display: flex;
    align-items: center;
    gap: 8px;
    margin-left: 24px;
    font-size: 0.9rem;
    color: var(--text-secondary);
  }
  .limit-selector.disabled {
    opacity: 0.5;
  }
  .limit-selector select, .custom-limit-input {
    background: var(--glass-surface);
    border: 1px solid var(--glass-border);
    color: var(--text-h);
    padding: 4px 8px;
    border-radius: 4px;
    outline: none;
    font-family: inherit;
  }
  .custom-limit-input {
    width: 60px;
  }
  .input-wrapper {
    flex: 1;
    position: relative;
    display: flex;
    align-items: center;
  }
  .link-icon {
    position: absolute;
    left: 16px;
    color: var(--text-secondary);
    display: flex;
    align-items: center;
    justify-content: center;
    pointer-events: none;
    transition: color 0.2s;
  }
  .input-wrapper input[type="text"] {
    width: 100%;
    padding: 16px 16px 16px 48px;
    border-radius: 8px;
    border: 1px solid var(--glass-border);
    background: var(--glass-surface);
    color: var(--text-h);
    font-size: 1.1rem;
    box-sizing: border-box;
    outline: none;
    transition: all 0.2s;
  }
  .input-wrapper input[type="text"]:focus {
    border-color: var(--accent);
    background: var(--glass-hover);
  }
  .input-wrapper input[type="text"]:disabled {
    opacity: 0.5;
    cursor: not-allowed;
  }

  .download-btn {
    padding: 0 32px;
    border-radius: 8px;
    border: none;
    background: var(--accent);
    color: #000;
    font-weight: bold;
    font-size: 1.1rem;
    cursor: pointer;
    display: flex;
    align-items: center;
    gap: 8px;
    transition: transform 0.1s, opacity 0.2s;
    white-space: nowrap;
  }
  .download-btn:hover:not(:disabled) {
    transform: scale(1.02);
  }
  .download-btn:active:not(:disabled) {
    transform: scale(0.98);
  }
  .download-btn:disabled {
    opacity: 0.5;
    cursor: not-allowed;
  }

  @keyframes spin {
    100% { transform: rotate(360deg); }
  }

  .status-msg {
    padding: 16px;
    background: var(--glass-surface);
    border-radius: 8px;
    border-left: 4px solid var(--accent);
    font-size: 0.95rem;
    color: var(--text-secondary);
    display: flex;
    align-items: center;
    gap: 10px;
  }
  .status-msg.error {
    border-left-color: #ef4444;
    color: #ef4444;
  }

  /* ─── Search Results ─── */
  .search-loading {
    display: flex;
    flex-direction: column;
    align-items: center;
    gap: 12px;
    padding: 40px 0;
    color: var(--text-muted);
    font-size: 14px;
  }

  .search-spinner {
    width: 32px;
    height: 32px;
    border: 3px solid rgba(255,255,255,0.1);
    border-top-color: var(--accent);
    border-radius: 50%;
    animation: spin 0.8s linear infinite;
  }

  .search-results {
    display: flex;
    flex-direction: column;
    gap: 12px;
  }

  .results-header {
    display: flex;
    align-items: center;
    justify-content: space-between;
  }

  .results-header h3 {
    font-size: 16px;
    font-weight: 700;
    color: var(--text-h);
    margin: 0;
  }

  .clear-results {
    background: none;
    border: none;
    color: var(--text-muted);
    font-size: 12px;
    cursor: pointer;
    padding: 4px 8px;
    transition: color 0.2s;
  }

  .clear-results:hover {
    color: var(--text-h);
  }

  .results-grid {
    display: flex;
    flex-direction: column;
    gap: 6px;
  }

  .result-card {
    display: flex;
    align-items: center;
    gap: 14px;
    padding: 10px;
    border-radius: 12px;
    background: transparent;
    transition: background 0.2s;
  }

  .result-card:hover {
    background: var(--glass-raised);
  }

  .result-thumb-wrap {
    position: relative;
    flex-shrink: 0;
    width: 120px;
    border-radius: 8px;
    overflow: hidden;
  }

  .result-thumb {
    width: 120px;
    height: 68px;
    object-fit: cover;
    display: block;
    background: var(--glass-raised);
  }

  .result-duration {
    position: absolute;
    bottom: 4px;
    right: 4px;
    background: rgba(0,0,0,0.8);
    color: #fff;
    font-size: 11px;
    font-weight: 600;
    padding: 2px 6px;
    border-radius: 4px;
    font-variant-numeric: tabular-nums;
  }

  .result-body {
    flex: 1;
    min-width: 0;
    display: flex;
    flex-direction: column;
    gap: 4px;
  }

  .result-title {
    font-size: 14px;
    font-weight: 600;
    color: var(--text-h);
    margin: 0;
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }

  .result-meta {
    display: flex;
    align-items: center;
    gap: 8px;
    font-size: 12px;
    color: var(--text-muted);
  }

  .result-channel {
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }

  .result-views::before {
    content: "•";
    margin-right: 8px;
  }

  .result-download-btn {
    flex-shrink: 0;
    width: 40px;
    height: 40px;
    border-radius: 50%;
    border: none;
    background: rgba(var(--accent-rgb), 0.15);
    color: var(--accent);
    cursor: pointer;
    display: flex;
    align-items: center;
    justify-content: center;
    transition: all 0.2s;
  }

  .result-download-btn:hover:not(:disabled) {
    background: var(--accent);
    color: #000;
    transform: scale(1.08);
  }

  .result-download-btn:active:not(:disabled) {
    transform: scale(0.95);
  }
  
  .result-download-btn.is-downloaded {
    background: transparent;
    color: var(--text-muted);
    cursor: default;
  }

  .result-download-btn:disabled {
    opacity: 0.4;
    cursor: not-allowed;
  }

  /* ─── Progress Card ─── */
  .progress-card {
    background: var(--glass-surface);
    border: 1px solid var(--glass-border);
    border-radius: 12px;
    padding: 20px;
    animation: slideIn 0.3s ease-out;
  }
  .progress-card.done {
    border-color: var(--accent);
  }
  .progress-card.error {
    border-color: #ef4444;
  }

  @keyframes slideIn {
    from { opacity: 0; transform: translateY(-8px); }
    to { opacity: 1; transform: translateY(0); }
  }

  .progress-header {
    display: flex;
    align-items: center;
    gap: 14px;
    margin-bottom: 14px;
  }
  .progress-icon {
    display: flex;
    align-items: center;
    justify-content: center;
    width: 40px;
    height: 40px;
    border-radius: 10px;
    background: rgba(var(--accent-rgb, 29, 185, 84), 0.15);
    color: var(--accent);
    flex-shrink: 0;
  }
  .progress-card.error .progress-icon {
    background: rgba(239, 68, 68, 0.15);
    color: #ef4444;
  }
  .progress-card.done .progress-icon {
    background: rgba(var(--accent-rgb, 29, 185, 84), 0.2);
  }

  .progress-info {
    flex: 1;
    display: flex;
    flex-direction: column;
    gap: 2px;
    min-width: 0;
  }
  .progress-label {
    font-weight: 600;
    font-size: 0.95rem;
    color: var(--text-h);
  }
  .progress-detail {
    display: flex;
    align-items: center;
    gap: 8px;
    font-size: 0.85rem;
    color: var(--text-secondary);
    white-space: nowrap;
    overflow: hidden;
    text-overflow: ellipsis;
  }
  .badge {
    background: rgba(29, 185, 84, 0.2);
    color: var(--accent);
    padding: 2px 6px;
    border-radius: 4px;
    font-size: 0.75rem;
    font-weight: 600;
  }
  .progress-pct {
    font-size: 1.4rem;
    font-weight: 700;
    color: var(--accent);
    font-variant-numeric: tabular-nums;
    min-width: 52px;
    text-align: right;
  }
  .progress-card.error .progress-pct {
    color: #ef4444;
  }

  .progress-bar-track {
    height: 6px;
    background: rgba(255, 255, 255, 0.08);
    border-radius: 3px;
    overflow: hidden;
  }
  .progress-bar-fill {
    height: 100%;
    background: var(--accent);
    border-radius: 3px;
    transition: width 0.4s ease;
  }
  .progress-bar-fill.indeterminate {
    animation: indeterminate 1.8s ease-in-out infinite;
    background: linear-gradient(90deg, var(--accent), rgba(var(--accent-rgb, 29, 185, 84), 0.4), var(--accent));
    background-size: 200% 100%;
  }
  .progress-card.error .progress-bar-fill {
    background: #ef4444;
  }

  @keyframes indeterminate {
    0% { background-position: 200% 0; }
    100% { background-position: -200% 0; }
  }

  .error-detail {
    margin-top: 10px;
    font-size: 0.85rem;
    color: #ef4444;
    opacity: 0.85;
  }

  .instructions {
    background: var(--glass-surface);
    padding: 24px;
    border-radius: 12px;
    margin-top: auto;
  }
  .instructions h3 {
    margin: 0 0 16px 0;
    font-size: 1.1rem;
  }
  .instructions ol {
    margin: 0;
    padding-left: 20px;
    color: var(--text-secondary);
    line-height: 1.6;
  }
  .instructions li {
    margin-bottom: 8px;
  }
</style>
