<script lang="ts">
  import { call, isTauri } from '../backend'
  import { authState } from '../authState.svelte.ts'
  import { Sparkles, Mic, LoaderCircle, Music, RefreshCw } from '@lucide/svelte';
  import { audioState, mapRustTrack } from '../audio.svelte.ts';
  import { roomSync } from '../roomSync.svelte.ts';
  import { parseDurationSeconds } from '../trackNormalize';
  import { safeLocalGet, safeLocalSet, safeLocalRemove } from '../storage';
  import { i18n } from '../i18n/index.svelte.ts';

  const isRoomMode = $derived(roomSync.activePlaybackSource === 'room');
  const activeTrack = $derived(
    isRoomMode
      ? roomSync.currentTrack
        ? mapRustTrack(roomSync.currentTrack)
        : null
      : audioState.currentTrack
  );
  const activeCurrentTime = $derived(
    isRoomMode && roomSync.currentTrack
      ? roomSync.localCurrentTime
      : audioState.currentTime
  );

  let currentTrackId = $state('');
  let lyricsText = $state('');
  let isSynced = $state(false);
  let isLoading = $state(false);
  let errorMsg = $state('');
  let activeLoadSeq = 0;
  let aiSyncSeq = 0;

  // For synced lyrics
  let syncedLines: { time: number; text: string }[] = $state([]);

  $effect(() => {
    const track = activeTrack;
    if (!track) {
      activeLoadSeq++;
      aiSyncSeq++;
      currentTrackId = '';
      lyricsText = '';
      syncedLines = [];
      isSynced = false;
      errorMsg = '';
      isLoading = false;
      isAiSyncing = false;
      return;
    }
    if (track.id !== currentTrackId) {
      currentTrackId = track.id;
      aiSyncSeq++;
      isAiSyncing = false;
      loadLyrics();
    }
  });

  $effect(() => {
    const handleLyricsApplied = (e: any) => {
      if (e.detail.track_id === currentTrackId) {
        // Clear ALL display states so the template renders new lyrics
        isSynced = false;
        syncedLines = [];
        lyricsText = '';
        errorMsg = '';
        isLoading = false;
        
        const cacheKey = `lyricsCache_${currentTrackId}`;
        const cached = safeLocalGet(cacheKey);
        if (cached) {
          try {
            const res = JSON.parse(cached);
            if (typeof res?.syncedLyrics === 'string' && res.syncedLyrics) {
              isSynced = true;
              syncedLines = parseSyncedLyrics(res.syncedLyrics);
            } else if (res?.plainLyrics) {
              lyricsText = res.plainLyrics;
            }
          } catch {}
        }
      }
    };
    window.addEventListener('omni-lyrics-applied', handleLyricsApplied);
    return () => window.removeEventListener('omni-lyrics-applied', handleLyricsApplied);
  });

  async function loadLyrics() {
    const track = activeTrack;
    if (!track) return;
    const seq = ++activeLoadSeq;

    isLoading = true;
    errorMsg = '';
    lyricsText = '';
    syncedLines = [];
    isSynced = false;

    // Restore offset from localStorage or default to 0
    const savedOffset = safeLocalGet(`lyricsOffset_${currentTrackId}`);
    const parsedOffset = savedOffset ? parseFloat(savedOffset) : 0;
    lyricsOffset = Number.isFinite(parsedOffset) ? parsedOffset : 0;

    const cacheKey = `lyricsCache_${currentTrackId}`;
    const cached = safeLocalGet(cacheKey);
    if (cached) {
      try {
        const res = JSON.parse(cached);
        if (typeof res?.syncedLyrics === 'string' && res.syncedLyrics) {
          if (seq !== activeLoadSeq) return;
          isSynced = true;
          syncedLines = parseSyncedLyrics(res.syncedLyrics);
          isLoading = false;
          return;
        } else if (res?.plainLyrics) {
          if (seq !== activeLoadSeq) return;
          lyricsText = res.plainLyrics;
          isLoading = false;
          return;
        }
        // If cached item doesn't have lyrics, ignore cache and fetch again
        safeLocalRemove(cacheKey);
      } catch {
        safeLocalRemove(cacheKey);
      }
    }

    try {
      const trackTitle = track.title || '';
      const trackArtist = track.artist || '';
      const parsedSecs = parseDurationSeconds(track?.duration);
      const filePath = track.file_path || '';

      const res: any = await call('fetch_lyrics', {
        title: trackTitle,
        artist: trackArtist,
        duration: parsedSecs,
        trackId: currentTrackId,
        track_id: currentTrackId,
        filePath: filePath,
        file_path: filePath,
      });

      if (seq !== activeLoadSeq) return;

      if (res) {
        if (typeof res.syncedLyrics === 'string' && res.syncedLyrics) {
          localStorage.setItem(cacheKey, JSON.stringify(res));
          isSynced = true;
          syncedLines = parseSyncedLyrics(res.syncedLyrics);
        } else if (res.plainLyrics) {
          localStorage.setItem(cacheKey, JSON.stringify(res));
          lyricsText = res.plainLyrics;
        } else {
          errorMsg = i18n.t('lyrics.not_found', { title: trackTitle, artist: trackArtist });
        }
      } else {
        errorMsg = i18n.t('lyrics.not_found_lrclib', { title: trackTitle, artist: trackArtist });
      }
    } catch (e: any) {
      if (seq !== activeLoadSeq) return;
      const errStr = typeof e === 'string' ? e
        : (e instanceof Error ? e.message : String(e ?? 'Unknown error'));
      errorMsg = i18n.t('lyrics.error_fetch', { error: errStr });
    }

    if (seq === activeLoadSeq) {
      isLoading = false;
    }
  }

  function parseSyncedLyrics(lrc: string) {
    if (typeof lrc !== 'string' || !lrc) return [];
    const lines = lrc.split(/\r?\n/);
    const result: { time: number; text: string }[] = [];
    const timeRegex = /\[(\d{1,}):(\d{2}(?:\.\d+)?)\]/g;

    for (const line of lines) {
      const matches = [...line.matchAll(timeRegex)];
      if (matches.length === 0) continue;
      const text = line.replace(timeRegex, '').trim();
      for (const match of matches) {
        const mins = parseInt(match[1], 10);
        const secs = parseFloat(match[2]);
        result.push({ time: mins * 60 + secs, text });
      }
    }
    result.sort((a, b) => a.time - b.time);
    return result;
  }

  let lyricsOffset = $state(0);

  function adjustOffset(delta: number) {
    lyricsOffset += delta;
    if (currentTrackId) {
      safeLocalSet(`lyricsOffset_${currentTrackId}`, lyricsOffset.toString());
    }
  }

  // Find the active synced line index based on current playback time
  let activeLineIndex = $derived(isSynced ? 
    syncedLines.findIndex((line, i) => {
      const nextLine = syncedLines[i + 1];
      const adjustedTime = activeCurrentTime - lyricsOffset;
      return adjustedTime >= line.time && (!nextLine || adjustedTime < nextLine.time);
    }) : -1);

  let containerRef: HTMLElement | null = $state(null);
  let isAiSyncing = $state(false);

  async function triggerAiSync() {
    if (!authState.canWrite) return;
    const track = activeTrack;
    if (!track?.file_path || !lyricsText) return;
    
    const syncSeq = ++aiSyncSeq;
    const targetTrackId = currentTrackId;
    const targetTitle = track.title || '';
    const targetArtist = track.artist || '';

    isAiSyncing = true;
    errorMsg = '';
    
    try {
      const synced = (await call('align_lyrics_with_ai', {
        audioPath: track.file_path,
        plainLyrics: lyricsText
      })) as string;
      
      if (typeof synced === 'string' && synced && targetTrackId) {
        if (syncSeq === aiSyncSeq && currentTrackId === targetTrackId) {
          isSynced = true;
          syncedLines = parseSyncedLyrics(synced);
        }
        
        // Save to cache
        const cacheKey = `lyricsCache_${targetTrackId}`;
        const cached = safeLocalGet(cacheKey);
        let res: Record<string, any> = {};
        if (cached) {
          try {
            const parsed = JSON.parse(cached);
            if (parsed && typeof parsed === 'object') res = parsed;
          } catch {}
        }
        res.syncedLyrics = synced;
        safeLocalSet(cacheKey, JSON.stringify(res));

        // Persist to backend SQLite so it survives Clear Cache & LAN sessions
        if (authState.canWrite) {
          try {
            await call('save_track_lyrics', {
              trackId: targetTrackId,
              track_id: targetTrackId,
              title: targetTitle,
              artist: targetArtist,
              lrcContent: synced,
              lrc_content: synced,
              source: 'ai_sync',
            });
          } catch (saveErr) {
            console.warn('Failed to persist AI synced lyrics to SQLite:', saveErr);
          }
        }
      }
    } catch (e: any) {
      if (syncSeq === aiSyncSeq && currentTrackId === targetTrackId) {
        errorMsg = e.toString();
      }
    } finally {
      if (syncSeq === aiSyncSeq) {
        isAiSyncing = false;
      }
    }
  }

  $effect(() => {
    // We reference activeLineIndex so this effect runs when it changes
    if (activeLineIndex >= 0 && containerRef) {
      const activeEl = containerRef.querySelector('.active') as HTMLElement | null;
      if (activeEl) {
        // Scroll only the lyrics `.content` viewport — never use scrollIntoView(),
        // which in Chromium/WebKit also scrolls ancestor `overflow: hidden` shells.
        const containerRect = containerRef.getBoundingClientRect();
        const activeRect = activeEl.getBoundingClientRect();
        const targetTop = Math.max(
          0,
          containerRef.scrollTop +
            (activeRect.top - containerRect.top) -
            (containerRef.clientHeight - activeRect.height) / 2,
        );
        if (typeof containerRef.scrollTo === 'function') {
          containerRef.scrollTo({ top: targetTop, behavior: 'smooth' });
        } else {
          containerRef.scrollTop = targetTop;
        }
      }
    }
  });

</script>

<div class="lyrics-container">
  <div class="header">
    <div class="title-wrap">
      <h1>{i18n.t('lyrics.title')}</h1>
    </div>
    {#if isSynced}
      <div class="sync-controls" title={i18n.t('lyrics.sync_controls_title')}>
        <button type="button" class="offset-btn" onclick={() => adjustOffset(-0.5)}>-0.5s</button>
        <span class="offset-val">{lyricsOffset > 0 ? '+' : ''}{lyricsOffset.toFixed(1)}s</span>
        <button type="button" class="offset-btn" onclick={() => adjustOffset(0.5)}>+0.5s</button>
      </div>
    {/if}
  </div>

  <div class="content" bind:this={containerRef}>
    {#if !activeTrack}
      <div class="empty-state">
        <div class="empty-state-icon"><Music size={26} aria-hidden="true" /></div>
        <p>{i18n.t('lyrics.play_to_view')}</p>
      </div>
    {:else if isLoading}
      <div class="empty-state">
        <LoaderCircle size={40} class="spin text-accent" aria-hidden="true" />
        <p>{i18n.t('lyrics.searching')}</p>
      </div>
    {:else if errorMsg && !lyricsText}
      <div class="empty-state">
        <p class="error">{errorMsg}</p>
        <button type="button" class="btn-secondary small btn-retry" onclick={() => loadLyrics()}>
          <RefreshCw size={15} aria-hidden="true" /> {i18n.t('lyrics.retry')}
        </button>
      </div>
    {:else if isSynced}
      <div class="synced-lyrics">
        {#each syncedLines as line, i}
          <p class:active={i === activeLineIndex} 
             class:passed={i < activeLineIndex}
             class:upcoming={i > activeLineIndex}
          >
            {#if line.text}
              {line.text}
            {:else}
              <Music size={16} aria-hidden="true" /><span class="sr-only">Instrumental</span>
            {/if}
          </p>
        {/each}
      </div>
    {:else if lyricsText}
      <div class="plain-lyrics">
        {#if isTauri() && authState.canWrite}
          <div class="ai-sync-banner">
            <p>{i18n.t('lyrics.unsynced_banner')}</p>
            <!-- AI alignment runs local Python + PyTorch on this machine. -->
            <button
              class="btn-ai-sync"
              onclick={triggerAiSync}
              disabled={isAiSyncing || !activeTrack?.file_path}
              title={!activeTrack?.file_path ? i18n.t('lyrics.local_file_only') : i18n.t('lyrics.ai_sync_btn')}
            >
              {#if isAiSyncing}
                <LoaderCircle size={16} class="spin" /> {i18n.t('lyrics.ai_syncing')}
              {:else}
                <Sparkles size={16} /> {i18n.t('lyrics.ai_sync_btn')}
              {/if}
            </button>
          </div>
        {/if}
        {#if errorMsg}
          <div class="sync-error">{errorMsg}</div>
        {/if}
        {lyricsText}
      </div>
    {/if}
  </div>
</div>

<style>
  .lyrics-container {
    padding: 28px 32px;
    height: 100%;
    min-height: 0;
    box-sizing: border-box;
    display: flex;
    flex-direction: column;
    overflow: hidden;
    overflow: clip;
  }

  .header {
    display: flex;
    align-items: center;
    align-items: safe center;
    justify-content: space-between;
    gap: 16px;
    flex-wrap: wrap;
    margin-bottom: 24px;
    flex-shrink: 0;
  }

  .title-wrap {
    display: flex;
    align-items: center;
    gap: 10px;
  }

  .header h1 {
    margin: 0;
    font-size: 30px;
    font-weight: 800;
    letter-spacing: -0.03em;
    line-height: 1.15;
    color: var(--text-h);
  }

  .sync-controls {
    display: inline-flex;
    align-items: center;
    gap: 4px;
    padding: 4px 6px;
    border-radius: 999px;
    background: var(--glass-raised);
    border: 1px solid var(--glass-border);
  }

  .error {
    color: #ff6b6b;
    font-size: 14px;
    padding: 14px 18px;
    background: rgba(255, 75, 75, 0.1);
    border-radius: 12px;
    border: 1px solid rgba(255, 75, 75, 0.25);
  }

  .sync-error {
    color: #ff6b6b;
    font-size: 13.5px;
    padding: 12px 16px;
    background: rgba(255, 75, 75, 0.1);
    border-radius: 12px;
    border: 1px solid rgba(255, 75, 75, 0.25);
    margin-bottom: 20px;
    text-align: left;
  }

  .offset-btn {
    background: transparent;
    border: none;
    color: var(--text-secondary);
    cursor: pointer;
    font-size: 12.5px;
    font-weight: 600;
    padding: 5px 10px;
    border-radius: 999px;
    transition: background 0.18s ease, color 0.18s ease;
  }

  .ai-sync-banner {
    display: flex;
    justify-content: space-between;
    align-items: center;
    flex-wrap: wrap;
    gap: 12px;
    background: var(--accent-soft);
    border: 1px solid var(--accent-border);
    padding: 14px 18px;
    border-radius: 14px;
    margin-bottom: 20px;
    font-size: 13.5px;
  }
  
  .ai-sync-banner p {
    margin: 0;
    color: var(--text-h);
  }

  .btn-ai-sync {
    background: var(--accent);
    color: #06130b;
    border: none;
    border-radius: 999px;
    padding: 8px 16px;
    font-size: 13px;
    font-weight: 700;
    display: inline-flex;
    align-items: center;
    gap: 6px;
    cursor: pointer;
    box-shadow: var(--shadow-soft);
    transition: background 0.2s ease, transform 0.2s ease;
  }

  .btn-ai-sync:hover:not(:disabled) {
    background: var(--accent-bright);
    transform: translateY(-1px);
  }

  .btn-ai-sync:disabled {
    opacity: 0.5;
    cursor: not-allowed;
  }

  .offset-btn:hover {
    color: var(--text-h);
    background: var(--glass-hover);
  }

  .offset-val {
    font-size: 13px;
    font-weight: 600;
    color: var(--text-h);
    min-width: 48px;
    text-align: center;
    font-variant-numeric: tabular-nums;
  }

  .content {
    flex: 1;
    min-height: 0;
    overflow-y: auto;
    overscroll-behavior: contain;
    padding-right: 16px;
  }

  /* Custom Scrollbar for lyrics */
  .content::-webkit-scrollbar {
    width: 6px;
  }
  .content::-webkit-scrollbar-thumb {
    background-color: var(--surface-light);
    border-radius: 10px;
  }

  .empty-state {
    display: flex;
    flex-direction: column;
    align-items: center;
    justify-content: center;
    height: 100%;
    color: var(--text-secondary);
    gap: 16px;
  }

  .error {
    color: #ff5555;
  }

  .btn-retry {
    display: inline-flex;
    align-items: center;
    gap: 8px;
    padding: 8px 18px;
    background: var(--surface-light);
    color: var(--text);
    border: 1px solid var(--border);
    border-radius: 20px;
    font-size: 0.9rem;
    font-weight: 500;
    cursor: pointer;
    transition: all 0.2s ease;
  }

  .btn-retry:hover {
    background: var(--glass-hover);
    color: var(--accent);
    border-color: var(--accent);
  }

  :global(.spin) {
    animation: spin 1s linear infinite;
  }
  @keyframes spin {
    100% { transform: rotate(360deg); }
  }

  .plain-lyrics {
    white-space: pre-wrap;
    font-size: 1.1rem;
    line-height: 2;
    color: var(--text-h);
  }

  .synced-lyrics p {
    font-size: clamp(1.15rem, 0.95rem + 1.4cqi, 1.5rem);
    font-weight: bold;
    line-height: 1.4;
    margin: 0 0 16px 0;
    transition: all 0.3s ease;
  }

  @container app-main (inline-size < 640px) {
    .lyrics-container {
      padding: 18px 16px;
    }

    .header h1 {
      font-size: 24px;
    }
  }

  @media (max-width: 720px) {
    .lyrics-container {
      padding: 18px 16px;
    }

    .header h1 {
      font-size: 24px;
    }
  }

  .synced-lyrics p.active {
    color: var(--accent);
    transform: scale(1.05);
    transform-origin: left;
  }

  .synced-lyrics p.passed {
    color: var(--text-h);
    opacity: 0.8;
  }

  .synced-lyrics p.upcoming {
    color: var(--text-secondary);
    opacity: 0.5;
  }
</style>
