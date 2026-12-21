<script lang="ts">
  import { call, isTauri, subscribe } from '../backend'
  import { authState } from '../authState.svelte.ts'
  import { Sparkles, LoaderCircle, Music, RefreshCw, Search, X, Trash2, AudioWaveform } from '@lucide/svelte';
  import { audioState, mapRustTrack } from '../audio.svelte.ts';
  import { roomSync } from '../roomSync.svelte.ts';
  import { parseDurationSeconds } from '../trackNormalize';
  import { safeLocalGet, safeLocalSet, safeLocalRemove } from '../storage';
  import { getAutoAiLyricsSync } from '../settingsState.svelte.ts';
  import { i18n } from '../i18n/index.svelte.ts';

  const CURRENT_LYRICS_MATCHER_VERSION = 2;

  interface LyricsCandidate {
    id: number;
    trackName: string;
    artistName: string;
    albumName: string;
    duration: number;
    hasSynced: boolean;
    hasPlain: boolean;
  }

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
  let matchedTrackName = $state('');
  let matchedArtistName = $state('');
  let lyricsSource = $state('');
  let activeLoadSeq = 0;
  let aiSyncSeq = 0;
  let pickerSearchSeq = 0;
  let selfSavedTrackId = '';
  let selfSavedAt = 0;
  const autoSyncedAttemptedIds = new Set<string>();

  // For synced lyrics
  let syncedLines: { time: number; text: string }[] = $state([]);
  let lyricsOffset = $state(0);
  let containerRef: HTMLElement | null = $state(null);
  let isAiSyncing = $state(false);
  let isAiTranscribing = $state(false);

  // Picker modal state
  let pickerDialog: HTMLDialogElement | null = $state(null);
  let pickerTab = $state<'search' | 'paste'>('search');
  let pickerSearchInput: HTMLInputElement | null = $state(null);
  let pickerQuery = $state('');
  let pickerLoading = $state(false);
  let pickerError = $state('');
  let pickerCandidates = $state<LyricsCandidate[]>([]);
  let pickerApplyingId = $state<number | null>(null);
  let pasteDraft = $state('');
  let pasteSaving = $state(false);

  function isStaleLyricsCache(res: any): boolean {
    if (!res || typeof res !== 'object') return true;
    const src = typeof res.source === 'string' ? res.source : '';
    const ver = typeof res.matcherVersion === 'number' ? res.matcherVersion : 0;
    return (!src || src === 'lrclib') && ver < CURRENT_LYRICS_MATCHER_VERSION;
  }

  function formatSourceLabel(src: string): string {
    switch (src) {
      case 'web_lyrics':
        return i18n.t('lyrics.matched_source_web_lyrics');
      case 'web_search':
        return i18n.t('lyrics.matched_source_web_search');
      case 'ai_sync':
        return i18n.t('lyrics.matched_source_ai_sync');
      case 'ai_transcribe':
        return i18n.t('lyrics.matched_source_ai_transcribe');
      case 'user':
        return i18n.t('lyrics.matched_source_user');
      case 'local_sidecar':
        return i18n.t('lyrics.matched_source_local_sidecar');
      case 'lrclib':
      default:
        return i18n.t('lyrics.matched_source_lrclib');
    }
  }

  function formatCandidateDuration(sec: number): string {
    if (!Number.isFinite(sec) || sec <= 0) return '--:--';
    const total = Math.round(sec);
    const m = Math.floor(total / 60);
    const s = total % 60;
    return `${m}:${s.toString().padStart(2, '0')}`;
  }

  function clearDisplayState() {
    lyricsText = '';
    syncedLines = [];
    isSynced = false;
    matchedTrackName = '';
    matchedArtistName = '';
    lyricsSource = '';
    errorMsg = '';
  }

  function applyLyricsObject(res: any, fallbackTitle: string, fallbackArtist: string): boolean {
    if (!res || typeof res !== 'object') return false;
    matchedTrackName = typeof res.trackName === 'string' && res.trackName.trim() ? res.trackName : fallbackTitle;
    matchedArtistName = typeof res.artistName === 'string' && res.artistName.trim() ? res.artistName : fallbackArtist;
    lyricsSource = typeof res.source === 'string' && res.source.trim() ? res.source : 'lrclib';

    if (typeof res.syncedLyrics === 'string' && res.syncedLyrics.trim()) {
      isSynced = true;
      syncedLines = parseSyncedLyrics(res.syncedLyrics);
      lyricsText = '';
      return true;
    }
    if (typeof res.plainLyrics === 'string' && res.plainLyrics.trim()) {
      isSynced = false;
      syncedLines = [];
      lyricsText = res.plainLyrics;
      return true;
    }
    return false;
  }

  function getPlainTextFromCurrent(): string {
    if (lyricsText.trim()) return lyricsText.trim();
    if (syncedLines.length > 0) {
      return syncedLines
        .map((l) => l.text.trim())
        .filter(Boolean)
        .join('\n');
    }
    return '';
  }

  $effect(() => {
    const track = activeTrack;
    if (!track) {
      activeLoadSeq++;
      aiSyncSeq++;
      currentTrackId = '';
      clearDisplayState();
      isLoading = false;
      isAiSyncing = false;
      isAiTranscribing = false;
      return;
    }
    if (track.id !== currentTrackId) {
      currentTrackId = track.id;
      aiSyncSeq++;
      isAiSyncing = false;
      isAiTranscribing = false;
      loadLyrics();
    }
  });

  $effect(() => {
    const handleLyricsApplied = (e: any) => {
      if (e?.detail?.track_id !== currentTrackId) return;
      if (e?.detail?.deleted) {
        safeLocalRemove(`lyricsCache_${currentTrackId}`);
        clearDisplayState();
        isLoading = false;
        return;
      }
      clearDisplayState();
      isLoading = false;

      const cacheKey = `lyricsCache_${currentTrackId}`;
      const cached = safeLocalGet(cacheKey);
      if (cached) {
        try {
          const res = JSON.parse(cached);
          if (!isStaleLyricsCache(res)) {
            applyLyricsObject(res, activeTrack?.title || '', activeTrack?.artist || '');
          }
        } catch {}
      }
    };
    window.addEventListener('omni-lyrics-applied', handleLyricsApplied);

    let unlisten: (() => void) | null = null;
    let disposed = false;
    subscribe<{ track_id?: string; deleted?: boolean }>('lyrics-updated', (ev) => {
      const p = ev?.payload;
      if (!p?.track_id) return;
      if (p.track_id !== currentTrackId) {
        safeLocalRemove(`lyricsCache_${p.track_id}`);
        return;
      }
      if (p.deleted) {
        safeLocalRemove(`lyricsCache_${currentTrackId}`);
        clearDisplayState();
        isLoading = false;
        return;
      }
      if (selfSavedTrackId === currentTrackId && Date.now() - selfSavedAt < 1500) {
        selfSavedTrackId = '';
        selfSavedAt = 0;
        return;
      }
      safeLocalRemove(`lyricsCache_${currentTrackId}`);
      void loadLyrics();
    }).then((fn) => {
      if (disposed) {
        fn();
      } else {
        unlisten = fn;
      }
    }).catch(() => {});

    return () => {
      disposed = true;
      window.removeEventListener('omni-lyrics-applied', handleLyricsApplied);
      if (unlisten) unlisten();
    };
  });

  // Safari fallback for `<dialog closedby="any">` light-dismiss.
  $effect(() => {
    const dialog = pickerDialog;
    if (!dialog || 'closedBy' in HTMLDialogElement.prototype) return;
    const isOutside = (e: PointerEvent) => {
      const r = dialog.getBoundingClientRect();
      return e.clientX < r.left || e.clientX > r.right || e.clientY < r.top || e.clientY > r.bottom;
    };
    let pressedOutside = false;
    const onDown = (e: PointerEvent) => {
      pressedOutside = isOutside(e);
    };
    const onUp = (e: PointerEvent) => {
      if (pressedOutside && isOutside(e)) dialog.close();
      pressedOutside = false;
    };
    dialog.addEventListener('pointerdown', onDown);
    dialog.addEventListener('pointerup', onUp);
    return () => {
      dialog.removeEventListener('pointerdown', onDown);
      dialog.removeEventListener('pointerup', onUp);
    };
  });

  // Optional debounced background AI forced alignment (when opted in via Settings).
  $effect(() => {
    const track = activeTrack;
    const ready =
      isTauri() &&
      authState.canWrite &&
      getAutoAiLyricsSync() &&
      !isLoading &&
      !isAiSyncing &&
      !isAiTranscribing &&
      !isSynced &&
      lyricsText.trim().length > 0 &&
      Boolean(track?.file_path) &&
      track?.id === currentTrackId;
    if (!ready || !track || autoSyncedAttemptedIds.has(track.id)) return;
    const targetId = track.id;
    const timer = window.setTimeout(() => {
      if (currentTrackId === targetId && !isSynced && lyricsText.trim() && !isAiSyncing) {
        autoSyncedAttemptedIds.add(targetId);
        void triggerAiSync({ silent: true });
      }
    }, 4000);
    return () => window.clearTimeout(timer);
  });

  async function loadLyrics(opts: { forceRefresh?: boolean } = {}) {
    const track = activeTrack;
    if (!track) return;
    const seq = ++activeLoadSeq;
    const forceRefresh = Boolean(opts.forceRefresh);

    isLoading = true;
    clearDisplayState();

    const savedOffset = safeLocalGet(`lyricsOffset_${currentTrackId}`);
    const parsedOffset = savedOffset ? parseFloat(savedOffset) : 0;
    lyricsOffset = Number.isFinite(parsedOffset) ? parsedOffset : 0;

    const cacheKey = `lyricsCache_${currentTrackId}`;
    if (forceRefresh) {
      safeLocalRemove(cacheKey);
    } else {
      const cached = safeLocalGet(cacheKey);
      if (cached) {
        try {
          const res = JSON.parse(cached);
          if (!isStaleLyricsCache(res) && applyLyricsObject(res, track.title || '', track.artist || '')) {
            if (seq !== activeLoadSeq) return;
            isLoading = false;
            return;
          }
          safeLocalRemove(cacheKey);
        } catch {
          safeLocalRemove(cacheKey);
        }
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
        ...(forceRefresh ? { forceRefresh: true, force_refresh: true } : {}),
      });

      if (seq !== activeLoadSeq) return;

      if (res && applyLyricsObject(res, trackTitle, trackArtist)) {
        safeLocalSet(cacheKey, JSON.stringify(res));
      } else {
        errorMsg = i18n.t('lyrics.not_found_verified', { title: trackTitle, artist: trackArtist });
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

  function adjustOffset(delta: number) {
    lyricsOffset += delta;
    if (currentTrackId) {
      safeLocalSet(`lyricsOffset_${currentTrackId}`, lyricsOffset.toString());
    }
  }

  let activeLineIndex = $derived(isSynced ?
    syncedLines.findIndex((line, i) => {
      const nextLine = syncedLines[i + 1];
      const adjustedTime = activeCurrentTime - lyricsOffset;
      return adjustedTime >= line.time && (!nextLine || adjustedTime < nextLine.time);
    }) : -1);

  async function triggerAiSync(opts: { silent?: boolean; plainOverride?: string } = {}) {
    if (!authState.canWrite) return;
    const track = activeTrack;
    const plain = (opts.plainOverride ?? getPlainTextFromCurrent()).trim();
    if (!track?.file_path || !plain) return;

    const syncSeq = ++aiSyncSeq;
    const targetTrackId = currentTrackId;
    const targetTitle = track.title || '';
    const targetArtist = track.artist || '';

    isAiSyncing = true;
    if (!opts.silent) errorMsg = '';

    try {
      const synced = (await call('align_lyrics_with_ai', {
        audioPath: track.file_path,
        plainLyrics: plain,
      })) as string;

      if (typeof synced === 'string' && synced.trim() && targetTrackId) {
        const cacheKey = `lyricsCache_${targetTrackId}`;
        const existingRaw = safeLocalGet(cacheKey);
        let res: Record<string, any> = {};
        if (existingRaw) {
          try {
            const parsed = JSON.parse(existingRaw);
            if (parsed && typeof parsed === 'object') res = parsed;
          } catch {}
        }
        res.syncedLyrics = synced;
        res.plainLyrics = plain;
        res.source = 'ai_sync';
        res.matcherVersion = CURRENT_LYRICS_MATCHER_VERSION;
        res.trackName = matchedTrackName || targetTitle;
        res.artistName = matchedArtistName || targetArtist;
        safeLocalSet(cacheKey, JSON.stringify(res));

        if (syncSeq === aiSyncSeq && currentTrackId === targetTrackId) {
          applyLyricsObject(res, targetTitle, targetArtist);
        }

        if (authState.canWrite) {
          selfSavedTrackId = targetTrackId;
          selfSavedAt = Date.now();
          try {
            await call('save_track_lyrics', {
              trackId: targetTrackId,
              track_id: targetTrackId,
              title: targetTitle,
              artist: targetArtist,
              lrcContent: synced,
              lrc_content: synced,
              source: 'ai_sync',
              matchedTitle: res.trackName,
              matchedArtist: res.artistName,
            });
          } catch (saveErr) {
            if (selfSavedTrackId === targetTrackId) {
              selfSavedTrackId = '';
              selfSavedAt = 0;
            }
            console.warn('Failed to persist AI synced lyrics to SQLite:', saveErr);
          }
        }
      }
    } catch (e: any) {
      if (!opts.silent && syncSeq === aiSyncSeq && currentTrackId === targetTrackId) {
        errorMsg = e.toString();
      }
    } finally {
      if (syncSeq === aiSyncSeq) {
        isAiSyncing = false;
      }
    }
  }

  async function triggerAiTranscribe() {
    if (!isTauri() || !authState.canWrite) return;
    const track = activeTrack;
    if (!track?.file_path) {
      errorMsg = i18n.t('lyrics.audio_unavailable');
      return;
    }

    const syncSeq = ++aiSyncSeq;
    const targetTrackId = currentTrackId;
    const targetTitle = track.title || '';
    const targetArtist = track.artist || '';

    isAiTranscribing = true;
    errorMsg = '';

    try {
      const lrc = (await call('align_lyrics_with_ai', {
        audioPath: track.file_path,
        mode: 'transcribe',
      })) as string;

      if (typeof lrc === 'string' && lrc.trim() && targetTrackId) {
        const res = {
          id: 0,
          trackName: targetTitle,
          artistName: targetArtist,
          syncedLyrics: lrc,
          source: 'ai_transcribe',
          matcherVersion: CURRENT_LYRICS_MATCHER_VERSION,
        };
        safeLocalSet(`lyricsCache_${targetTrackId}`, JSON.stringify(res));
        if (syncSeq === aiSyncSeq && currentTrackId === targetTrackId) {
          applyLyricsObject(res, targetTitle, targetArtist);
        }
        selfSavedTrackId = targetTrackId;
        selfSavedAt = Date.now();
        try {
          await call('save_track_lyrics', {
            trackId: targetTrackId,
            track_id: targetTrackId,
            title: targetTitle,
            artist: targetArtist,
            lrcContent: lrc,
            lrc_content: lrc,
            source: 'ai_transcribe',
            matchedTitle: targetTitle,
            matchedArtist: targetArtist,
          });
        } catch (saveErr) {
          if (selfSavedTrackId === targetTrackId) {
            selfSavedTrackId = '';
            selfSavedAt = 0;
          }
          throw saveErr;
        }
      }
    } catch (e: any) {
      if (syncSeq === aiSyncSeq && currentTrackId === targetTrackId) {
        errorMsg = e.toString();
      }
    } finally {
      if (syncSeq === aiSyncSeq) {
        isAiTranscribing = false;
      }
    }
  }

  function openPickerModal(initialTab: 'search' | 'paste' = 'search') {
    const track = activeTrack;
    if (!track) return;
    pickerTab = initialTab;
    pickerError = '';
    pickerQuery = [track.title, track.artist].filter(Boolean).join(' ').trim();
    if (initialTab === 'paste') {
      pasteDraft = getPlainTextFromCurrent();
    }
    pickerDialog?.showModal();
    if (initialTab === 'search') {
      void searchCandidates();
      window.setTimeout(() => pickerSearchInput?.focus(), 0);
    }
  }

  function closePickerModal() {
    pickerDialog?.close();
  }

  async function searchCandidates() {
    const track = activeTrack;
    if (!track) return;
    const seq = ++pickerSearchSeq;
    pickerLoading = true;
    pickerError = '';
    pickerCandidates = [];

    try {
      const res: any = await call('fetch_lyrics', {
        title: track.title || '',
        artist: track.artist || '',
        duration: parseDurationSeconds(track?.duration),
        trackId: currentTrackId,
        searchQuery: pickerQuery.trim(),
      });
      if (seq !== pickerSearchSeq) return;
      pickerCandidates = Array.isArray(res?.candidates) ? res.candidates : [];
    } catch (e: any) {
      if (seq !== pickerSearchSeq) return;
      pickerError = typeof e === 'string' ? e : (e instanceof Error ? e.message : String(e));
    } finally {
      if (seq === pickerSearchSeq) pickerLoading = false;
    }
  }

  async function applyCandidate(candidate: LyricsCandidate) {
    const track = activeTrack;
    if (!track) return;
    pickerApplyingId = candidate.id;
    pickerError = '';
    try {
      selfSavedTrackId = currentTrackId;
      selfSavedAt = Date.now();
      const res: any = await call('fetch_lyrics', {
        title: track.title || '',
        artist: track.artist || '',
        duration: parseDurationSeconds(track?.duration),
        trackId: currentTrackId,
        lrclibId: candidate.id,
      });
      if (res && applyLyricsObject(res, track.title || '', track.artist || '')) {
        safeLocalSet(`lyricsCache_${currentTrackId}`, JSON.stringify(res));
        errorMsg = '';
        closePickerModal();
      } else {
        pickerError = i18n.t('lyrics.picker_no_results');
      }
    } catch (e: any) {
      selfSavedTrackId = '';
      selfSavedAt = 0;
      pickerError = typeof e === 'string' ? e : (e instanceof Error ? e.message : String(e));
    } finally {
      pickerApplyingId = null;
    }
  }

  async function savePastedLyrics(andSync: boolean) {
    if (!authState.canWrite) return;
    const track = activeTrack;
    const trimmed = pasteDraft.trim();
    if (!track || !trimmed) return;
    pasteSaving = true;
    pickerError = '';
    try {
      selfSavedTrackId = currentTrackId;
      selfSavedAt = Date.now();
      await call('save_track_lyrics', {
        trackId: currentTrackId,
        track_id: currentTrackId,
        title: track.title || '',
        artist: track.artist || '',
        lrcContent: trimmed,
        lrc_content: trimmed,
        source: 'user',
        matchedTitle: track.title || '',
        matchedArtist: track.artist || '',
      });
      const isLrc = /\[\d{1,}:\d{2}(?:\.\d+)?\]/.test(trimmed);
      const savedObj = {
        id: 0,
        trackName: track.title || '',
        artistName: track.artist || '',
        syncedLyrics: isLrc ? trimmed : undefined,
        plainLyrics: isLrc ? undefined : trimmed,
        source: 'user',
        matcherVersion: CURRENT_LYRICS_MATCHER_VERSION,
      };
      safeLocalSet(`lyricsCache_${currentTrackId}`, JSON.stringify(savedObj));
      applyLyricsObject(savedObj, track.title || '', track.artist || '');
      errorMsg = '';
      closePickerModal();
      if (andSync && !isLrc && isTauri() && track.file_path) {
        void triggerAiSync({ plainOverride: trimmed });
      }
    } catch (e: any) {
      selfSavedTrackId = '';
      selfSavedAt = 0;
      pickerError = typeof e === 'string' ? e : (e instanceof Error ? e.message : String(e));
    } finally {
      pasteSaving = false;
    }
  }

  async function clearTrackLyrics() {
    if (!authState.canWrite || !currentTrackId) return;
    pickerError = '';
    try {
      await call('save_track_lyrics', {
        trackId: currentTrackId,
        track_id: currentTrackId,
        clear: true,
      });
      safeLocalRemove(`lyricsCache_${currentTrackId}`);
      clearDisplayState();
      errorMsg = i18n.t('lyrics.not_found_verified', {
        title: activeTrack?.title || '',
        artist: activeTrack?.artist || '',
      });
      closePickerModal();
    } catch (e: any) {
      pickerError = typeof e === 'string' ? e : (e instanceof Error ? e.message : String(e));
    }
  }

  $effect(() => {
    if (activeLineIndex >= 0 && containerRef) {
      const activeEl = containerRef.querySelector('.active') as HTMLElement | null;
      if (activeEl) {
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
      {#if (isSynced || lyricsText) && (matchedTrackName || matchedArtistName)}
        <p class="matched-meta">
          {i18n.t('lyrics.matched_meta', {
            title: matchedTrackName || activeTrack?.title || '',
            artist: matchedArtistName || activeTrack?.artist || '',
            source: formatSourceLabel(lyricsSource),
          })}
        </p>
      {/if}
    </div>
    <div class="header-actions">
      {#if isSynced}
        <div class="sync-controls" title={i18n.t('lyrics.sync_controls_title')}>
          <button type="button" class="offset-btn" onclick={() => adjustOffset(-0.5)}>-0.5s</button>
          <span class="offset-val">{lyricsOffset > 0 ? '+' : ''}{lyricsOffset.toFixed(1)}s</span>
          <button type="button" class="offset-btn" onclick={() => adjustOffset(0.5)}>+0.5s</button>
        </div>
      {/if}
      {#if activeTrack}
        <button
          type="button"
          class="header-action-btn"
          onclick={() => openPickerModal('search')}
          title={i18n.t('lyrics.search_pick_btn')}
        >
          <Search size={14} aria-hidden="true" />
          <span>{i18n.t('lyrics.search_pick_btn')}</span>
        </button>
        <button
          type="button"
          class="header-action-btn icon-only"
          onclick={() => loadLyrics({ forceRefresh: true })}
          disabled={isLoading}
          title={i18n.t('lyrics.refresh_btn')}
          aria-label={i18n.t('lyrics.refresh_btn')}
        >
          <RefreshCw size={14} class={isLoading ? 'spin' : ''} aria-hidden="true" />
        </button>
      {/if}
    </div>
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
    {:else if errorMsg && !lyricsText && !isSynced}
      <div class="empty-state">
        <p class="error">{errorMsg}</p>
        <div class="empty-actions">
          <button type="button" class="btn-secondary small btn-retry" onclick={() => loadLyrics({ forceRefresh: true })}>
            <RefreshCw size={15} aria-hidden="true" /> {i18n.t('lyrics.retry')}
          </button>
          <button type="button" class="btn-secondary small btn-retry" onclick={() => openPickerModal('search')}>
            <Search size={15} aria-hidden="true" /> {i18n.t('lyrics.search_pick_btn')}
          </button>
          {#if isTauri() && authState.canWrite && activeTrack?.file_path}
            <button
              type="button"
              class="btn-ai-sync"
              onclick={triggerAiTranscribe}
              disabled={isAiTranscribing}
            >
              {#if isAiTranscribing}
                <LoaderCircle size={15} class="spin" aria-hidden="true" /> {i18n.t('lyrics.ai_transcribing')}
              {:else}
                <AudioWaveform size={15} aria-hidden="true" /> {i18n.t('lyrics.ai_transcribe_btn')}
              {/if}
            </button>
          {/if}
        </div>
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
            <p>
              {lyricsSource === 'web_lyrics' || lyricsSource === 'web_search'
                ? i18n.t('lyrics.web_lyrics_banner')
                : i18n.t('lyrics.unsynced_banner')}
            </p>
            <button
              type="button"
              class="btn-ai-sync"
              onclick={() => triggerAiSync()}
              disabled={isAiSyncing || !activeTrack?.file_path}
              title={!activeTrack?.file_path ? i18n.t('lyrics.audio_unavailable') : i18n.t('lyrics.ai_sync_btn')}
            >
              {#if isAiSyncing}
                <LoaderCircle size={16} class="spin" aria-hidden="true" /> {i18n.t('lyrics.ai_syncing')}
              {:else}
                <Sparkles size={16} aria-hidden="true" /> {i18n.t('lyrics.ai_sync_btn')}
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

<dialog
  bind:this={pickerDialog}
  class="lyrics-picker-dialog"
  closedby="any"
  aria-labelledby="lyrics-picker-title"
>
  <div class="picker-shell">
    <div class="picker-header">
      <h2 id="lyrics-picker-title">{i18n.t('lyrics.picker_title')}</h2>
      <button
        type="button"
        class="picker-close-btn"
        onclick={closePickerModal}
        aria-label={i18n.t('lyrics.picker_close_btn')}
      >
        <X size={18} aria-hidden="true" />
      </button>
    </div>

    <div class="segmented-control picker-tabs" role="tablist">
      <button
        type="button"
        role="tab"
        aria-selected={pickerTab === 'search'}
        class:active={pickerTab === 'search'}
        onclick={() => {
          pickerTab = 'search';
          pickerError = '';
        }}
      >
        {i18n.t('lyrics.picker_tab_search')}
      </button>
      <button
        type="button"
        role="tab"
        aria-selected={pickerTab === 'paste'}
        class:active={pickerTab === 'paste'}
        onclick={() => {
          pickerTab = 'paste';
          pickerError = '';
          if (!pasteDraft) pasteDraft = getPlainTextFromCurrent();
        }}
      >
        {i18n.t('lyrics.picker_tab_paste')}
      </button>
    </div>

    {#if pickerError}
      <div class="picker-error">{pickerError}</div>
    {/if}

    {#if pickerTab === 'search'}
      <form
        class="picker-search-form"
        onsubmit={(e) => {
          e.preventDefault();
          void searchCandidates();
        }}
      >
        <input
          bind:this={pickerSearchInput}
          type="search"
          class="picker-search-input"
          bind:value={pickerQuery}
          placeholder={i18n.t('lyrics.picker_search_placeholder')}
        />
        <button type="submit" class="btn-ai-sync" disabled={pickerLoading}>
          <Search size={14} aria-hidden="true" />
          <span>{i18n.t('lyrics.picker_search_btn')}</span>
        </button>
      </form>

      <div class="picker-results">
        {#if pickerLoading}
          <div class="picker-status">
            <LoaderCircle size={20} class="spin" aria-hidden="true" />
            <span>{i18n.t('lyrics.picker_searching')}</span>
          </div>
        {:else if pickerCandidates.length === 0}
          <div class="picker-status">{i18n.t('lyrics.picker_no_results')}</div>
        {:else}
          {#each pickerCandidates as cand (cand.id)}
            <div class="candidate-row">
              <div class="candidate-meta">
                <div class="candidate-title">{cand.trackName}</div>
                <div class="candidate-sub">
                  <span>{cand.artistName}</span>
                  {#if cand.albumName}
                    <span>· {cand.albumName}</span>
                  {/if}
                  <span>· {formatCandidateDuration(cand.duration)}</span>
                </div>
              </div>
              <div class="candidate-actions">
                <span class="cand-badge" class:synced={cand.hasSynced}>
                  {cand.hasSynced ? i18n.t('lyrics.picker_synced_badge') : i18n.t('lyrics.picker_plain_badge')}
                </span>
                <button
                  type="button"
                  class="btn-retry small"
                  onclick={() => applyCandidate(cand)}
                  disabled={pickerApplyingId !== null}
                >
                  {#if pickerApplyingId === cand.id}
                    <LoaderCircle size={13} class="spin" aria-hidden="true" />
                  {:else}
                    {i18n.t('lyrics.picker_apply_btn')}
                  {/if}
                </button>
              </div>
            </div>
          {/each}
        {/if}
      </div>
    {:else}
      <div class="picker-paste-pane">
        <textarea
          class="picker-textarea"
          bind:value={pasteDraft}
          placeholder={i18n.t('lyrics.picker_paste_placeholder')}
          rows={10}
        ></textarea>
        <div class="picker-paste-actions">
          <button
            type="button"
            class="btn-retry small"
            onclick={() => savePastedLyrics(false)}
            disabled={pasteSaving || !pasteDraft.trim() || !authState.canWrite}
          >
            {i18n.t('lyrics.picker_save_btn')}
          </button>
          {#if isTauri() && authState.canWrite && activeTrack?.file_path}
            <button
              type="button"
              class="btn-ai-sync"
              onclick={() => savePastedLyrics(true)}
              disabled={pasteSaving || !pasteDraft.trim()}
            >
              <Sparkles size={14} aria-hidden="true" />
              <span>{i18n.t('lyrics.picker_save_sync_btn')}</span>
            </button>
          {/if}
        </div>
      </div>
    {/if}

    {#if authState.canWrite && (isSynced || lyricsText)}
      <div class="picker-footer">
        {#if isSynced && isTauri() && activeTrack?.file_path}
          <button
            type="button"
            class="btn-retry small"
            onclick={() => {
              closePickerModal();
              void triggerAiSync();
            }}
            disabled={isAiSyncing}
          >
            <Sparkles size={14} aria-hidden="true" />
            <span>{i18n.t('lyrics.picker_realign_btn')}</span>
          </button>
        {/if}
        <button
          type="button"
          class="btn-danger-ghost"
          onclick={clearTrackLyrics}
        >
          <Trash2 size={14} aria-hidden="true" />
          <span>{i18n.t('lyrics.picker_clear_btn')}</span>
        </button>
      </div>
    {/if}
  </div>
</dialog>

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
    flex-direction: column;
    gap: 4px;
    min-width: 0;
  }

  .header h1 {
    margin: 0;
    font-size: 30px;
    font-weight: 800;
    letter-spacing: -0.03em;
    line-height: 1.15;
    color: var(--text-h);
  }

  .matched-meta {
    margin: 0;
    font-size: 12.5px;
    color: var(--text-secondary);
    white-space: nowrap;
    overflow: hidden;
    text-overflow: ellipsis;
  }

  .header-actions {
    display: inline-flex;
    align-items: center;
    gap: 8px;
    flex-wrap: wrap;
  }

  .header-action-btn {
    display: inline-flex;
    align-items: center;
    gap: 6px;
    height: 34px;
    padding: 0 12px;
    border-radius: 999px;
    border: 1px solid var(--glass-border);
    background: var(--glass-raised);
    color: var(--text-h);
    font-size: 12.5px;
    font-weight: 600;
    cursor: pointer;
    transition: background 0.18s ease, border-color 0.18s ease, color 0.18s ease;
  }

  .header-action-btn.icon-only {
    padding: 0 10px;
  }

  .header-action-btn:hover:not(:disabled) {
    background: var(--glass-hover);
    border-color: var(--accent-border);
    color: var(--accent);
  }

  .header-action-btn:disabled {
    opacity: 0.5;
    cursor: not-allowed;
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
    text-align: center;
  }

  .empty-actions {
    display: flex;
    align-items: center;
    justify-content: center;
    flex-wrap: wrap;
    gap: 10px;
  }

  .btn-retry {
    display: inline-flex;
    align-items: center;
    gap: 8px;
    padding: 8px 18px;
    background: var(--surface-light);
    color: var(--text-h);
    border: 1px solid var(--border);
    border-radius: 20px;
    font-size: 0.9rem;
    font-weight: 500;
    cursor: pointer;
    transition: all 0.2s ease;
  }

  .btn-retry.small {
    padding: 6px 14px;
    font-size: 12.5px;
  }

  .btn-retry:hover:not(:disabled) {
    background: var(--glass-hover);
    color: var(--accent);
    border-color: var(--accent);
  }

  .btn-retry:disabled {
    opacity: 0.5;
    cursor: not-allowed;
  }

  .btn-danger-ghost {
    display: inline-flex;
    align-items: center;
    gap: 6px;
    padding: 6px 12px;
    border-radius: 999px;
    background: transparent;
    border: 1px solid rgba(255, 75, 75, 0.35);
    color: #ff6b6b;
    font-size: 12.5px;
    font-weight: 600;
    cursor: pointer;
    transition: background 0.18s ease;
  }

  .btn-danger-ghost:hover {
    background: rgba(255, 75, 75, 0.14);
  }

  /* Native modal dialog */
  dialog.lyrics-picker-dialog {
    padding: 0;
    border: 1px solid var(--glass-border);
    border-radius: 18px;
    background: var(--bg-elevated, #151817);
    color: var(--text-h);
    width: min(640px, 92vw);
    max-height: 82vh;
    box-shadow: 0 24px 64px rgba(0, 0, 0, 0.55);
  }

  dialog.lyrics-picker-dialog:modal {
    overscroll-behavior: contain;
  }

  dialog.lyrics-picker-dialog::backdrop {
    background: rgba(0, 0, 0, 0.58);
    backdrop-filter: blur(4px);
    overflow: hidden;
    overscroll-behavior: contain;
  }

  .picker-shell {
    display: flex;
    flex-direction: column;
    gap: 14px;
    padding: 20px;
    max-height: 82vh;
    box-sizing: border-box;
  }

  .picker-header {
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: 12px;
  }

  .picker-header h2 {
    margin: 0;
    font-size: 18px;
    font-weight: 700;
  }

  .picker-close-btn {
    display: inline-flex;
    align-items: center;
    justify-content: center;
    width: 32px;
    height: 32px;
    border-radius: 999px;
    border: 1px solid var(--glass-border);
    background: var(--glass-raised);
    color: var(--text-secondary);
    cursor: pointer;
  }

  .picker-close-btn:hover {
    color: var(--text-h);
    background: var(--glass-hover);
  }

  .picker-tabs {
    align-self: flex-start;
  }

  .picker-tabs button {
    background: transparent;
    border: none;
    color: var(--text-secondary);
    padding: 6px 14px;
    border-radius: 999px;
    font-size: 12.5px;
    font-weight: 600;
    cursor: pointer;
  }

  .picker-tabs button.active {
    background: var(--accent);
    color: #06130b;
  }

  .picker-search-form {
    display: flex;
    gap: 8px;
  }

  .picker-search-input {
    flex: 1;
    min-width: 0;
    padding: 8px 14px;
    border-radius: 999px;
    border: 1px solid var(--glass-border);
    background: var(--glass-raised);
    color: var(--text-h);
    font-size: 13.5px;
  }

  .picker-results {
    flex: 1;
    min-height: 160px;
    max-height: 46vh;
    overflow-y: auto;
    display: flex;
    flex-direction: column;
    gap: 8px;
    padding-right: 4px;
  }

  .picker-status {
    display: flex;
    align-items: center;
    justify-content: center;
    gap: 8px;
    padding: 28px 16px;
    color: var(--text-secondary);
    font-size: 13.5px;
    text-align: center;
  }

  .picker-error {
    color: #ff6b6b;
    font-size: 13px;
    padding: 10px 12px;
    border-radius: 10px;
    background: rgba(255, 75, 75, 0.1);
    border: 1px solid rgba(255, 75, 75, 0.25);
  }

  .candidate-row {
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: 12px;
    padding: 10px 12px;
    border-radius: 12px;
    border: 1px solid var(--glass-border);
    background: var(--glass-raised);
  }

  .candidate-meta {
    min-width: 0;
    flex: 1;
  }

  .candidate-title {
    font-size: 13.5px;
    font-weight: 600;
    color: var(--text-h);
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }

  .candidate-sub {
    font-size: 12px;
    color: var(--text-secondary);
    display: flex;
    gap: 5px;
    flex-wrap: wrap;
  }

  .candidate-actions {
    display: inline-flex;
    align-items: center;
    gap: 8px;
    flex-shrink: 0;
  }

  .cand-badge {
    font-size: 11px;
    font-weight: 700;
    padding: 3px 8px;
    border-radius: 999px;
    border: 1px solid var(--glass-border);
    color: var(--text-secondary);
  }

  .cand-badge.synced {
    border-color: var(--accent-border);
    background: var(--accent-soft);
    color: var(--accent);
  }

  .picker-paste-pane {
    display: flex;
    flex-direction: column;
    gap: 10px;
  }

  .picker-textarea {
    width: 100%;
    box-sizing: border-box;
    padding: 12px;
    border-radius: 12px;
    border: 1px solid var(--glass-border);
    background: var(--glass-raised);
    color: var(--text-h);
    font-family: inherit;
    font-size: 13px;
    line-height: 1.5;
    resize: vertical;
  }

  .picker-paste-actions,
  .picker-footer {
    display: flex;
    align-items: center;
    justify-content: flex-end;
    gap: 8px;
    flex-wrap: wrap;
  }

  .picker-footer {
    border-top: 1px solid var(--glass-border);
    padding-top: 12px;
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
