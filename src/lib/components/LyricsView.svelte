<script lang="ts">
  import { call, isTauri } from '../backend'
  import { Sparkles } from '@lucide/svelte';
  import { audioState } from '../audio.svelte.ts';
  import { Mic, LoaderCircle, Music } from '@lucide/svelte';

  let currentTrackId = $state('');
  let lyricsText = $state('');
  let isSynced = $state(false);
  let isLoading = $state(false);
  let errorMsg = $state('');

  // For synced lyrics
  let syncedLines: { time: number; text: string }[] = $state([]);

  $effect(() => {
    if (audioState.currentTrack && audioState.currentTrack.id !== currentTrackId) {
      currentTrackId = audioState.currentTrack.id;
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
        const cached = localStorage.getItem(cacheKey);
        if (cached) {
          try {
            const res = JSON.parse(cached);
            if (res.syncedLyrics) {
              isSynced = true;
              syncedLines = parseSyncedLyrics(res.syncedLyrics);
            } else if (res.plainLyrics) {
              lyricsText = res.plainLyrics;
            }
          } catch (e) {}
        }
      }
    };
    window.addEventListener('omni-lyrics-applied', handleLyricsApplied);
    return () => window.removeEventListener('omni-lyrics-applied', handleLyricsApplied);
  });

  function getCleanedMetadata(title: string, artist: string) {
    let t = title.toLowerCase();
    let a = artist.toLowerCase().replace(/official/ig, '').trim();

    t = t.replace(/[\(\[].*?[\)\]]/g, '');
    if (t.includes('|')) t = t.split('|')[0];
    t = t.split(/ ft\. | featuring | x /i)[0];

    const artistParts = a.split(/[,&]/);
    for (const part of artistParts) {
      const p = part.trim();
      if (p.length > 2) {
        t = t.split(p).join('');
      }
    }

    t = t.replace(/-/g, ' ').replace(/\s+/g, ' ').trim();
    return { cleanTitle: t, cleanArtist: a };
  }

  function parseDurationToSeconds(durationStr: string | null | undefined): number | null {
    if (!durationStr) return null;
    const parts = durationStr.split(':');
    if (parts.length === 2) {
      return parseInt(parts[0], 10) * 60 + parseInt(parts[1], 10);
    } else if (parts.length === 3) {
      return parseInt(parts[0], 10) * 3600 + parseInt(parts[1], 10) * 60 + parseInt(parts[2], 10);
    }
    return null;
  }

  async function loadLyrics() {
    if (!audioState.currentTrack) return;
    
    isLoading = true;
    errorMsg = '';
    lyricsText = '';
    syncedLines = [];
    isSynced = false;
    
    // Restore offset from localStorage or default to 0
    const savedOffset = localStorage.getItem(`lyricsOffset_${currentTrackId}`);
    lyricsOffset = savedOffset ? parseFloat(savedOffset) : 0;

    const cacheKey = `lyricsCache_${currentTrackId}`;
    const cached = localStorage.getItem(cacheKey);
    if (cached) {
      try {
        const res = JSON.parse(cached);
        if (res.syncedLyrics) {
          isSynced = true;
          syncedLines = parseSyncedLyrics(res.syncedLyrics);
          isLoading = false;
          return;
        } else if (res.plainLyrics) {
          lyricsText = res.plainLyrics;
          isLoading = false;
          return;
        }
        // If cached item doesn't have lyrics, ignore cache and fetch again
        localStorage.removeItem(cacheKey);
      } catch (e) {
        localStorage.removeItem(cacheKey);
      }
    }

    try {
      const { cleanTitle, cleanArtist } = getCleanedMetadata(
        audioState.currentTrack.title, 
        audioState.currentTrack.artist
      );

      const res: any = await call('fetch_lyrics', {
        title: cleanTitle,
        artist: cleanArtist,
        duration: parseDurationToSeconds(audioState.currentTrack?.duration)
      });

      if (res) {
        if (res.syncedLyrics) {
          localStorage.setItem(cacheKey, JSON.stringify(res));
          isSynced = true;
          syncedLines = parseSyncedLyrics(res.syncedLyrics);
        } else if (res.plainLyrics) {
          localStorage.setItem(cacheKey, JSON.stringify(res));
          lyricsText = res.plainLyrics;
        } else {
          errorMsg = `Không tìm thấy lời bài hát cho: ${cleanTitle} - ${cleanArtist}`;
        }
      } else {
        errorMsg = `Không tìm thấy lời bài hát cho: ${cleanTitle} - ${cleanArtist} trên LRCLIB.`;
      }
    } catch (e) {
      errorMsg = 'Lỗi khi lấy lời bài hát: ' + e;
    }

    isLoading = false;
  }

  function parseSyncedLyrics(lrc: string) {
    const lines = lrc.split('\n');
    const result = [];
    const timeRegex = /\[(\d{2,}):(\d{2}(?:\.\d+)?)\]/;
    
    for (const line of lines) {
      const match = timeRegex.exec(line);
      if (match) {
        const mins = parseInt(match[1]);
        const secs = parseFloat(match[2]);
        const text = line.replace(timeRegex, '').trim();
        if (text) {
          result.push({ time: mins * 60 + secs, text });
        }
      }
    }
    return result;
  }

  let lyricsOffset = $state(0);

  function adjustOffset(delta: number) {
    lyricsOffset += delta;
    if (currentTrackId) {
      localStorage.setItem(`lyricsOffset_${currentTrackId}`, lyricsOffset.toString());
    }
  }

  // Find the active synced line index based on current playback time
  let activeLineIndex = $derived(isSynced ? 
    syncedLines.findIndex((line, i) => {
      const nextLine = syncedLines[i + 1];
      const adjustedTime = audioState.currentTime - lyricsOffset;
      return adjustedTime >= line.time && (!nextLine || adjustedTime < nextLine.time);
    }) : -1);

  let containerRef: HTMLElement | null = $state(null);
  let isAiSyncing = $state(false);

  async function triggerAiSync() {
    if (!audioState.currentTrack?.file_path || !lyricsText) return;
    
    isAiSyncing = true;
    errorMsg = '';
    
    try {
      const synced = (await call('align_lyrics_with_ai', {
        audioPath: audioState.currentTrack.file_path,
        plainLyrics: lyricsText
      })) as string;
      
      if (synced) {
        isSynced = true;
        syncedLines = parseSyncedLyrics(synced);
        
        // Save to cache
        if (currentTrackId) {
          const cacheKey = `lyricsCache_${currentTrackId}`;
          const cached = localStorage.getItem(cacheKey);
          let res = cached ? JSON.parse(cached) : {};
          res.syncedLyrics = synced;
          localStorage.setItem(cacheKey, JSON.stringify(res));
        }
      }
    } catch (e: any) {
      errorMsg = e.toString();
    } finally {
      isAiSyncing = false;
    }
  }

  $effect(() => {
    // We reference activeLineIndex so this effect runs when it changes
    if (activeLineIndex >= 0 && containerRef) {
      const activeEl = containerRef.querySelector('.active') as HTMLElement;
      if (activeEl) {
        activeEl.scrollIntoView({ behavior: 'smooth', block: 'center' });
      }
    }
  });

</script>

<div class="lyrics-container">
  <div class="header">
    <div class="title-wrap">
      <Mic size={24} /> <h2>Lời bài hát</h2>
    </div>
    {#if isSynced}
      <div class="sync-controls" title="Chỉnh độ trễ (nếu video dài/ngắn hơn bản gốc)">
        <button class="offset-btn" onclick={() => adjustOffset(-0.5)}>-0.5s</button>
        <span class="offset-val">{lyricsOffset > 0 ? '+' : ''}{lyricsOffset.toFixed(1)}s</span>
        <button class="offset-btn" onclick={() => adjustOffset(0.5)}>+0.5s</button>
      </div>
    {/if}
  </div>

  <div class="content">
    {#if !audioState.currentTrack}
      <div class="empty-state">
        <Music size={48} opacity={0.3} />
        <p>Phát một bài hát để xem lời</p>
      </div>
    {:else if isLoading}
      <div class="empty-state">
        <LoaderCircle size={48} class="spin" />
        <p>Đang tìm kiếm lời bài hát...</p>
      </div>
    {:else if errorMsg && !lyricsText}
      <div class="empty-state">
        <p class="error">{errorMsg}</p>
      </div>
    {:else if isSynced}
      <div class="synced-lyrics" bind:this={containerRef}>
        {#each syncedLines as line, i}
          <p class:active={i === activeLineIndex} 
             class:passed={i < activeLineIndex}
             class:upcoming={i > activeLineIndex}
          >
            {line.text}
          </p>
        {/each}
      </div>
    {:else if lyricsText}
      <div class="plain-lyrics">
        <div class="ai-sync-banner">
          <p>Bài hát này chưa có lời đồng bộ nhịp.</p>
          <!-- AI alignment runs local Python + PyTorch on this machine. -->
          {#if isTauri()}
          <button class="btn-ai-sync" onclick={triggerAiSync} disabled={isAiSyncing}>
            {#if isAiSyncing}
              <LoaderCircle size={16} class="spin" /> Đang dùng AI căn nhịp...
            {:else}
              <Sparkles size={16} /> AI Auto-Sync
            {/if}
          </button>
          {/if}
        </div>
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
    padding: 24px 32px;
    height: 100%;
    box-sizing: border-box;
    display: flex;
    flex-direction: column;
    overflow: hidden;
  }

  .header {
    display: flex;
    align-items: center;
    justify-content: space-between;
    margin-bottom: 24px;
    flex-shrink: 0;
  }

  .title-wrap {
    display: flex;
    align-items: center;
    gap: 12px;
  }

  .header h2 {
    margin: 0;
    font-size: 1.5rem;
  }

  .error {
    color: #ff4b4b;
    font-size: 1.1rem;
    padding: 20px;
    background: rgba(255, 75, 75, 0.1);
    border-radius: 8px;
    border: 1px solid rgba(255, 75, 75, 0.2);
  }

  .sync-error {
    color: #ff4b4b;
    font-size: 0.95rem;
    padding: 12px 16px;
    background: rgba(255, 75, 75, 0.1);
    border-radius: 8px;
    border: 1px solid rgba(255, 75, 75, 0.2);
    margin-bottom: 20px;
    text-align: left;
  }

  .offset-btn {
    background: transparent;
    border: none;
    color: var(--text-muted);
    cursor: pointer;
    font-weight: bold;
    padding: 4px 8px;
    border-radius: 8px;
    white-space: pre-line;
    position: relative;
  }

  .ai-sync-banner {
    display: flex;
    justify-content: space-between;
    align-items: center;
    background: rgba(29, 185, 84, 0.1);
    border: 1px solid rgba(29, 185, 84, 0.3);
    padding: 12px 16px;
    border-radius: 8px;
    margin-bottom: 20px;
    font-size: 0.9rem;
  }
  
  .ai-sync-banner p {
    margin: 0;
    color: rgba(255, 255, 255, 0.8);
  }

  .btn-ai-sync {
    background: linear-gradient(135deg, #1DB954 0%, #158A3E 100%);
    color: white;
    border: none;
    border-radius: 20px;
    padding: 8px 16px;
    font-size: 0.85rem;
    font-weight: 600;
    display: flex;
    align-items: center;
    gap: 6px;
    cursor: pointer;
    transition: all 0.2s;
  }

  .btn-ai-sync:hover:not(:disabled) {
    transform: scale(1.05);
    box-shadow: 0 4px 12px rgba(29, 185, 84, 0.3);
  }

  .btn-ai-sync:disabled {
    opacity: 0.7;
    cursor: not-allowed;
    background: #555;
  }

  .offset-btn:hover {
    color: var(--text);
    background: var(--glass-hover);
  }

  .offset-val {
    font-size: 0.9rem;
    color: var(--text);
    min-width: 45px;
    text-align: center;
    font-variant-numeric: tabular-nums;
  }

  .content {
    flex: 1;
    overflow-y: auto;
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
    font-size: 1.5rem;
    font-weight: bold;
    line-height: 1.4;
    margin: 0 0 16px 0;
    transition: all 0.3s ease;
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
