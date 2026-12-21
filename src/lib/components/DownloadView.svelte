<script lang="ts">
  import { call, subscribe } from '../backend'
  import { onMount } from 'svelte';
  import { Download, Link2, RefreshCw, CircleCheck, CircleAlert, Music, Search, Check } from '@lucide/svelte';
  import { downloadState } from '../downloadState.svelte.ts';
  import { createBrokenImageTracker } from '../brokenImages.svelte.ts';
  import { i18n } from '../i18n/index.svelte.ts';

  const covers = createBrokenImageTracker();
  import { isYouTubeUrl, formatViewCount } from '../youtubeUtils';
  import { getDownloadQuality, getAutoFixMetadata } from '../settingsState.svelte.ts';
  import { authState } from '../authState.svelte';
  import { sanitizeLocaleHtml } from '../security';
  import OmniSelect from './OmniSelect.svelte';

  const playlistLimitOptions = $derived([
    { value: 'all', label: i18n.t('download.limit_all') },
    { value: '30', label: i18n.t('download.limit_tracks', { count: 30 }) },
    { value: '50', label: i18n.t('download.limit_tracks', { count: 50 }) },
    { value: '70', label: i18n.t('download.limit_tracks', { count: 70 }) },
    { value: 'custom', label: i18n.t('download.limit_custom') },
  ]);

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
    let mounted = true;
    let refreshTimer: ReturnType<typeof setTimeout> | null = null;
    const scheduleRefresh = () => {
      if (refreshTimer) return;
      refreshTimer = setTimeout(() => {
        refreshTimer = null;
        if (mounted) void refreshAllTracks();
      }, 100);
    };
    const track = (ev: string) =>
      subscribe(ev, scheduleRefresh).then((u) => {
        if (!mounted) {
          try { u?.(); } catch {}
          return undefined;
        }
        return u;
      });

    refreshAllTracks()
    
    const reloadListener = () => {
      refreshAllTracks()
    }
    window.addEventListener('reloadTracks', reloadListener)
    const unlisteners = [
      track('metadata_fixed'),
      track('library-updated'),
      track('audio-library-updated'),
      track('sse-resync'),
    ];
    
    return () => {
      mounted = false;
      if (refreshTimer) {
        clearTimeout(refreshTimer);
        refreshTimer = null;
      }
      window.removeEventListener('reloadTracks', reloadListener)
      for (const p of unlisteners) {
        p.then((u) => u?.()).catch(() => {});
      }
    }
  })

  function normalizeString(str: string): string {
    return (str || '')
      .replace(/đ/g, 'd')
      .replace(/Đ/g, 'D')
      .normalize('NFKD')
      .replace(/[\u0300-\u036f]/g, '')
      .toLowerCase()
      .replace(/&/g, 'and')
      .replace(/\s*\([^)]*\)/g, '') // remove text in parens
      .replace(/\s*\[[^\]]*\]/g, '') // remove text in brackets
      .replace(/[^\p{L}\p{N}]/gu, ''); // preserve Unicode letters & digits
  }

  function isResultDownloaded(youtubeResult: YouTubeResult): boolean {
    const ytTitle = normalizeString(youtubeResult.title);
    const ytChannel = normalizeString(youtubeResult.channel);
    
    return allTracks.some(t => {
      const tTitle = normalizeString(t.title);
      const tArtist = normalizeString(t.artist);
      const minTitleLen = /[^\u0000-\u007f]/.test(tTitle) ? 1 : 3;
      
      // Check if the normalized local title is contained in the normalized youtube title
      // and if the normalized local artist is contained in the youtube title or channel
      if (tTitle.length >= minTitleLen && ytTitle.includes(tTitle) && (!tArtist || ytTitle.includes(tArtist) || ytChannel.includes(tArtist))) {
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

  let ytSearchSeq = 0;

  async function searchYouTube(query: string) {
    const seq = ++ytSearchSeq;
    isSearching = true;
    searchError = '';
    searchResults = [];

    try {
      const results = (await call('search_youtube', { query, limit: 8 })) as YouTubeResult[];
      if (seq !== ytSearchSeq) return;
      searchResults = results;
      if (results.length === 0) {
        searchError = i18n.t('download.no_results_error');
      }
    } catch (err: any) {
      if (seq !== ytSearchSeq) return;
      searchError = String(err);
    } finally {
      if (seq === ytSearchSeq) {
        isSearching = false;
      }
    }
  }

  async function handleDownload(downloadUrl?: string) {
    if (!authState.canWrite) return;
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
    <h1>{i18n.t('views.download_title')}</h1>
    <p>{i18n.t('download.paste_or_search')}</p>
  </div>

  <div class="download-body">
    <div class="input-area">
      <div class="input-wrapper">
        <div class="link-icon" aria-hidden="true">
          {#if !isYouTubeUrl(url) && url.trim().length > 0}
            <Search size={18} />
          {:else}
            <Link2 size={18} />
          {/if}
        </div>
        <input 
          type="text" 
          bind:value={url} 
          aria-label={i18n.t('views.download_title')}
          placeholder={i18n.t('download.search_placeholder')} 
          onkeydown={(e) => {
            if (e.isComposing || e.keyCode === 229) return;
            if (e.key === 'Enter') {
              e.preventDefault();
              handleSearchOrDownload();
            }
          }}
          disabled={downloadState.phase === 'downloading' || downloadState.phase === 'converting'}
        />
      </div>
      
      <button type="button" class="download-btn hover-lift press" onclick={handleSearchOrDownload} disabled={downloadState.phase === 'downloading' || downloadState.phase === 'converting' || !url.trim()}>
        {#if downloadState.phase === 'downloading' || downloadState.phase === 'converting'}
          <RefreshCw class="spin" size={17} aria-hidden="true" /> {i18n.t('views.downloading')}
        {:else if isSearching}
          <RefreshCw class="spin" size={17} aria-hidden="true" /> {i18n.t('download.searching')}
        {:else if !isYouTubeUrl(url) && url.trim().length > 0}
          <Search size={17} aria-hidden="true" /> {i18n.t('download.search_btn')}
        {:else}
          <Download size={17} aria-hidden="true" /> {i18n.t('download.download_btn')}
        {/if}
      </button>
    </div>

    <div class="options-area">
      <label class="checkbox-label">
        <span class="toggle-switch">
          <input
            type="checkbox"
            role="switch"
            bind:checked={isPlaylist}
            disabled={downloadState.phase === 'downloading' || downloadState.phase === 'converting'}
          />
          <span class="toggle-slider"></span>
        </span>
        <span>{i18n.t('views.download_playlist')}</span>
      </label>
      
      {#if isPlaylist}
        <div class="limit-selector" class:disabled={downloadState.phase === 'downloading' || downloadState.phase === 'converting'}>
          <span class="limit-label">{i18n.t('download.limit')}</span>
          <OmniSelect
            size="sm"
            minMenuWidth={164}
            bind:value={playlistLimitType}
            ariaLabel={i18n.t('download.limit')}
            disabled={downloadState.phase === 'downloading' || downloadState.phase === 'converting'}
            options={playlistLimitOptions}
            testId="playlist-limit-select"
          />
          
          {#if playlistLimitType === 'custom'}
            <input 
              type="number" 
              bind:value={playlistCustomLimit} 
              aria-label={i18n.t('download.limit_custom')}
              min="1" 
              max="1000"
              class="form-input custom-limit-input"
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
      <p>{i18n.t('download.searching_yt')}</p>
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
        <h3>{i18n.t('download.search_results')}</h3>
        <button type="button" class="clear-results" onclick={() => { searchResults = []; searchError = ''; }}>{i18n.t('download.clear')}</button>
      </div>
      <div class="results-grid">
        {#each searchResults as result (result.id)}
          {@const downloaded = isResultDownloaded(result)}
          <div class="result-card">
            <div class="result-thumb-wrap">
              {#if covers.usable(result.thumbnail_url)}
                <img src={covers.usable(result.thumbnail_url)} alt="" class="result-thumb" loading="lazy" decoding="async" onerror={covers.handleError} />
              {:else}
                <div class="result-thumb result-thumb-placeholder" aria-hidden="true">
                  <Music size={22} aria-hidden="true" />
                </div>
              {/if}
              <span class="result-duration">{result.duration_string}</span>
            </div>
            <div class="result-body">
              <h4 class="result-title" title={result.title}>{result.title}</h4>
              <div class="result-meta">
                <span class="result-channel">{result.channel}</span>
                {#if result.view_count > 0}
                  <span class="result-views">{i18n.t('download.views_count', { count: formatViewCount(result.view_count) })}</span>
                {/if}
              </div>
            </div>
            <button
              type="button"
              class="result-download-btn"
              class:is-downloaded={downloaded}
              onclick={() => downloadResult(result)}
              disabled={downloaded || downloadState.phase === 'downloading' || downloadState.phase === 'converting'}
              aria-label={downloaded ? i18n.t('download.already_downloaded') : `${i18n.t('download.download_this_track')}: ${result.title}`}
              title={downloaded ? i18n.t('download.already_downloaded') : i18n.t('download.download_this_track')}
            >
              {#if downloaded}
                <Check size={18} aria-hidden="true" />
              {:else}
                <Download size={18} aria-hidden="true" />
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
        <li>{@html sanitizeLocaleHtml(i18n.t('download.tip_search'))}</li>
        <li>{@html sanitizeLocaleHtml(i18n.t('download.tip_paste'))}</li>
        <li>{i18n.t('views.step_3')}</li>
        <li>{i18n.t('views.step_4')}</li>
      </ol>
    </div>
  </div>
</div>

<style>
  .download-container {
    padding: 28px 32px;
    height: 100%;
    width: 100%;
    box-sizing: border-box;
    display: flex;
    flex-direction: column;
    gap: 24px;
    overflow-y: auto;
  }

  .header {
    display: flex;
    flex-direction: column;
    gap: 4px;
  }

  .header h1 {
    font-size: 30px;
    font-weight: 800;
    letter-spacing: -0.03em;
    line-height: 1.15;
    color: var(--text-h);
    margin: 0;
  }

  .header p {
    color: var(--text-secondary);
    font-size: 13.5px;
    margin: 0;
  }

  .download-body {
    display: flex;
    flex-direction: column;
    gap: 20px;
    max-width: 880px;
    width: 100%;
    flex: 1 1 auto;
  }

  .input-area {
    display: flex;
    align-items: center;
    gap: 12px;
  }

  .options-area {
    display: flex;
    align-items: center;
    flex-wrap: wrap;
    gap: 16px;
  }

  .checkbox-label {
    display: inline-flex;
    align-items: center;
    gap: 10px;
    font-size: 13.5px;
    font-weight: 500;
    color: var(--text-h);
    cursor: pointer;
    user-select: none;
  }

  .limit-selector {
    display: inline-flex;
    align-items: center;
    gap: 8px;
    font-size: 13.5px;
    color: var(--text-secondary);
  }

  .limit-selector.disabled {
    opacity: 0.5;
  }

  .custom-limit-input {
    width: 78px;
    height: 34px;
    padding: 0 10px;
    font-size: 13px;
  }

  .input-wrapper {
    flex: 1;
    position: relative;
    display: flex;
    align-items: center;
    min-width: 0;
  }

  .link-icon {
    position: absolute;
    left: 16px;
    color: var(--text-muted);
    display: flex;
    align-items: center;
    justify-content: center;
    pointer-events: none;
    transition: color 0.2s;
  }

  .input-wrapper input[type="text"] {
    width: 100%;
    height: 44px;
    padding: 0 18px 0 44px;
    border-radius: 999px;
    border: 1px solid var(--glass-border-strong);
    background: var(--surface-input);
    color: var(--text-h);
    font-size: 14px;
    box-sizing: border-box;
    outline: none;
    transition:
      border-color 0.2s ease,
      background 0.2s ease,
      box-shadow 0.2s ease;
  }

  .input-wrapper input[type="text"]:focus {
    border-color: var(--accent);
    background: rgba(255, 255, 255, 0.07);
    box-shadow: 0 0 0 3px rgba(var(--accent-rgb), 0.16);
  }

  .input-wrapper input[type="text"]:disabled {
    opacity: 0.5;
    cursor: not-allowed;
  }

  .download-btn {
    height: 44px;
    padding: 0 24px;
    border-radius: 999px;
    border: 1px solid transparent;
    background: var(--accent);
    color: #06130b;
    font-weight: 700;
    font-size: 14px;
    cursor: pointer;
    display: inline-flex;
    align-items: center;
    justify-content: center;
    gap: 8px;
    box-shadow: var(--shadow-soft);
    transition:
      background 0.2s ease,
      transform 0.2s ease,
      opacity 0.2s ease;
    white-space: nowrap;
    flex-shrink: 0;
  }

  .download-btn:hover:not(:disabled) {
    background: var(--accent-bright);
    transform: translateY(-1px);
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

  .result-thumb-placeholder {
    display: flex;
    align-items: center;
    justify-content: center;
    color: var(--text-muted);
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
    background: var(--glass-raised);
    border: 1px solid var(--glass-border);
    padding: 22px 24px;
    border-radius: 16px;
    margin-top: auto;
  }
  .instructions h3 {
    margin: 0 0 12px 0;
    font-size: 15px;
    font-weight: 700;
    color: var(--text-h);
  }
  .instructions ol {
    margin: 0;
    padding-left: 20px;
    color: var(--text-secondary);
    font-size: 13.5px;
    line-height: 1.65;
  }
  .instructions li {
    margin-bottom: 6px;
  }

  @container app-main (inline-size < 640px) {
    .download-container {
      padding: 18px 16px;
      gap: 20px;
    }

    .header h1 {
      font-size: 24px;
    }

    .input-area {
      flex-direction: column;
      align-items: stretch;
    }

    .download-btn {
      justify-content: center;
    }
  }

  @media (max-width: 720px) {
    .download-container {
      padding: 18px 16px;
      gap: 20px;
    }

    .header h1 {
      font-size: 24px;
    }

    .input-area {
      flex-direction: column;
      align-items: stretch;
    }

    .download-btn {
      justify-content: center;
    }
  }
</style>
