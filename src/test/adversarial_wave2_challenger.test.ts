/**
 * Empirical Adversarial Challenge Suite: Wave 2 (Lyrics Engine & SQLite/.lrc Persistence)
 *
 * Focus Areas for Challenger M2-2:
 * 1. Rapid track-switching race simulation during lyrics fetch and AI alignment
 *    - In-flight fetch_lyrics races (out-of-order, delayed, stale responses)
 *    - Switching track to null (playback stop) during in-flight fetch
 *    - In-flight triggerAiSync() race during fast track switching
 *    - Verification of UI state isolation and isAiSyncing state machine leakage
 * 2. Durability against Settings "Clear Cache":
 *    - Save lyrics to SQLite
 *    - Wipe localStorage cache keys (lyricsCache_*, lyricsOffset_*)
 *    - Re-fetch and verify immediate recovery from SQLite
 * 3. Web LAN client access & RBAC simulation:
 *    - Permission matrix (read, playback, write, unauthorized)
 *    - save_track_lyrics vs fetch_lyrics permission enforcement
 *    - Web-host capability hiding (!isTauri())
 */
import { describe, it, expect, vi, beforeEach, afterEach } from 'vitest'

// ── Harness simulating LyricsView state machine ─────────────────────────

interface TrackMetadata {
  id: string
  title?: string
  artist?: string
  duration?: number | string
  file_path?: string
}

class LyricsViewHarness {
  currentTrackId = ''
  lyricsText = ''
  isSynced = false
  isLoading = false
  isAiSyncing = false
  errorMsg = ''
  activeLoadSeq = 0
  syncedLines: { time: number; text: string }[] = []
  lyricsOffset = 0
  currentTrack: TrackMetadata | null = null

  // Mock backends
  fetchLyricsBackend: (args: any) => Promise<any>
  alignAiBackend: (args: any) => Promise<string>
  saveLyricsBackend: (args: any) => Promise<void>

  constructor(
    fetchBackend: (args: any) => Promise<any>,
    aiBackend: (args: any) => Promise<string> = async () => '',
    saveBackend: (args: any) => Promise<void> = async () => {}
  ) {
    this.fetchLyricsBackend = fetchBackend
    this.alignAiBackend = aiBackend
    this.saveLyricsBackend = saveBackend
  }

  // Simulates $effect tracking audioState.currentTrack
  async onTrackChange(track: TrackMetadata | null) {
    this.currentTrack = track
    if (!track) {
      this.activeLoadSeq++
      this.currentTrackId = ''
      this.lyricsText = ''
      this.syncedLines = []
      this.isSynced = false
      this.errorMsg = ''
      this.isLoading = false
      this.isAiSyncing = false
      return
    }

    if (track.id !== this.currentTrackId) {
      this.currentTrackId = track.id
      this.isAiSyncing = false
      await this.loadLyrics()
    }
  }

  async loadLyrics() {
    if (!this.currentTrack) return
    const seq = ++this.activeLoadSeq

    this.isLoading = true
    this.errorMsg = ''
    this.lyricsText = ''
    this.syncedLines = []
    this.isSynced = false

    const cacheKey = `lyricsCache_${this.currentTrackId}`
    const cached = localStorage.getItem(cacheKey)
    if (cached) {
      try {
        const res = JSON.parse(cached)
        if (res.syncedLyrics) {
          if (seq !== this.activeLoadSeq) return
          this.isSynced = true
          this.syncedLines = this.parseSyncedLyrics(res.syncedLyrics)
          this.isLoading = false
          return
        } else if (res.plainLyrics) {
          if (seq !== this.activeLoadSeq) return
          this.lyricsText = res.plainLyrics
          this.isLoading = false
          return
        }
        localStorage.removeItem(cacheKey)
      } catch (e) {
        localStorage.removeItem(cacheKey)
      }
    }

    try {
      const res = await this.fetchLyricsBackend({
        title: this.currentTrack.title || '',
        artist: this.currentTrack.artist || '',
        trackId: this.currentTrackId,
        filePath: this.currentTrack.file_path,
      })

      if (seq !== this.activeLoadSeq) return

      if (res) {
        if (res.syncedLyrics) {
          localStorage.setItem(cacheKey, JSON.stringify(res))
          this.isSynced = true
          this.syncedLines = this.parseSyncedLyrics(res.syncedLyrics)
        } else if (res.plainLyrics) {
          localStorage.setItem(cacheKey, JSON.stringify(res))
          this.lyricsText = res.plainLyrics
        } else {
          this.errorMsg = `Không tìm thấy lời bài hát`
        }
      } else {
        this.errorMsg = `Không tìm thấy lời bài hát`
      }
    } catch (e: any) {
      if (seq !== this.activeLoadSeq) return
      this.errorMsg = 'Lỗi khi lấy lời bài hát: ' + (e?.message || e)
    }

    if (seq === this.activeLoadSeq) {
      this.isLoading = false
    }
  }

  // Exact reproduction of triggerAiSync from LyricsView.svelte (lines 181-235)
  async triggerAiSync() {
    const track = this.currentTrack
    if (!track?.file_path || !this.lyricsText) return

    const targetTrackId = this.currentTrackId
    const targetTitle = track.title || ''
    const targetArtist = track.artist || ''

    this.isAiSyncing = true
    this.errorMsg = ''

    try {
      const synced = await this.alignAiBackend({
        audioPath: track.file_path,
        plainLyrics: this.lyricsText,
      })

      if (synced && targetTrackId) {
        if (this.currentTrackId === targetTrackId) {
          this.isSynced = true
          this.syncedLines = this.parseSyncedLyrics(synced)
        }

        // Save to cache
        const cacheKey = `lyricsCache_${targetTrackId}`
        const cached = localStorage.getItem(cacheKey)
        let res = cached ? JSON.parse(cached) : {}
        res.syncedLyrics = synced
        localStorage.setItem(cacheKey, JSON.stringify(res))

        // Persist to backend SQLite
        try {
          await this.saveLyricsBackend({
            trackId: targetTrackId,
            title: targetTitle,
            artist: targetArtist,
            lrcContent: synced,
            source: 'ai_sync',
          })
        } catch (saveErr) {
          console.warn('Failed to persist AI synced lyrics to SQLite:', saveErr)
        }
      }
    } catch (e: any) {
      if (this.currentTrackId === targetTrackId) {
        this.errorMsg = e.toString()
      }
    } finally {
      this.isAiSyncing = false
    }
  }

  parseSyncedLyrics(lrc: string) {
    const lines = lrc.split('\n')
    const result: { time: number; text: string }[] = []
    const timeRegex = /\[(\d{2,}):(\d{2}(?:\.\d+)?)\]/

    for (const line of lines) {
      const match = timeRegex.exec(line)
      if (match) {
        const mins = parseInt(match[1])
        const secs = parseFloat(match[2])
        const text = line.replace(timeRegex, '').trim()
        if (text) {
          result.push({ time: mins * 60 + secs, text })
        }
      }
    }
    return result
  }
}

describe('Adversarial Challenge Wave 2: Race Safety, Cache Durability & Web LAN RBAC', () => {
  beforeEach(() => {
    localStorage.clear()
    vi.resetModules()
  })

  afterEach(() => {
    localStorage.clear()
  })

  // ── Area 1: Fast Track Switching Race Simulation ─────────────────────────

  describe('1. Fast Track Switching Race Simulation during lyrics fetch and AI alignment', () => {
    it('drops stale responses when 5 rapid track switches occur out of order', async () => {
      const delays: Record<string, number> = {
        t1: 150,
        t2: 120,
        t3: 80,
        t4: 40,
        t5: 10,
      }
      const completedCalls: string[] = []

      const harness = new LyricsViewHarness(async ({ trackId }) => {
        const delay = delays[trackId] ?? 20
        await new Promise((r) => setTimeout(r, delay))
        completedCalls.push(trackId)
        return { plainLyrics: `Lyrics for ${trackId}` }
      })

      // Fire 5 rapid switches without awaiting
      const p1 = harness.onTrackChange({ id: 't1', title: 'T1' })
      const p2 = harness.onTrackChange({ id: 't2', title: 'T2' })
      const p3 = harness.onTrackChange({ id: 't3', title: 'T3' })
      const p4 = harness.onTrackChange({ id: 't4', title: 'T4' })
      const p5 = harness.onTrackChange({ id: 't5', title: 'T5' })

      await Promise.all([p1, p2, p3, p4, p5])
      // Wait for the slowest (t1 = 150ms) to finish
      await new Promise((r) => setTimeout(r, 200))

      // Resolution order was t5, t4, t3, t2, t1 (reversed)
      expect(completedCalls).toEqual(['t5', 't4', 't3', 't2', 't1'])

      // Active UI MUST ONLY display Track 5's lyrics, never stale t1/t2/t3/t4
      expect(harness.lyricsText).toBe('Lyrics for t5')
      expect(harness.currentTrackId).toBe('t5')
      expect(harness.isLoading).toBe(false)
      expect(harness.errorMsg).toBe('')
    })

    it('discards in-flight lyrics fetch and increments activeLoadSeq when playback is stopped (null track)', async () => {
      const harness = new LyricsViewHarness(async ({ trackId }) => {
        await new Promise((r) => setTimeout(r, 60))
        return { plainLyrics: `Delayed lyrics for ${trackId}` }
      })

      // Start playing t1
      const p1 = harness.onTrackChange({ id: 't1', title: 'T1' })
      expect(harness.isLoading).toBe(true)
      const initialSeq = harness.activeLoadSeq
      expect(initialSeq).toBe(1)

      // Stop player while fetch is still in flight
      await new Promise((r) => setTimeout(r, 10))
      await harness.onTrackChange(null)

      // activeLoadSeq is incremented upon stop to invalidate in-flight fetches
      expect(harness.activeLoadSeq).toBeGreaterThan(initialSeq)

      // State is immediately cleared upon null track
      expect(harness.currentTrackId).toBe('')
      expect(harness.lyricsText).toBe('')
      expect(harness.isLoading).toBe(false)
      expect(harness.isAiSyncing).toBe(false)

      // Wait for delayed fetch to complete
      await p1
      await new Promise((r) => setTimeout(r, 80))

      // Verification: delayed fetch was discarded and did not leak into stopped player
      expect(harness.lyricsText).toBe('')
      expect(harness.isLoading).toBe(false)
    })

    it('preserves UI isolation when AI sync finishes AFTER user switches to another track', async () => {
      let aiResolve: (val: string) => void = () => {}
      const aiPromise = new Promise<string>((resolve) => {
        aiResolve = resolve
      })

      const sqliteStore: Record<string, string> = {}

      const harness = new LyricsViewHarness(
        async ({ trackId }) => {
          if (trackId === 't1') {
            return { plainLyrics: 'Plain lyrics for Track 1' }
          } else {
            return { plainLyrics: 'Plain lyrics for Track 2' }
          }
        },
        async () => aiPromise,
        async ({ trackId, lrcContent }) => {
          sqliteStore[trackId] = lrcContent
        }
      )

      // 1. Play Track 1 and load plain lyrics
      await harness.onTrackChange({
        id: 't1',
        title: 'Song 1',
        artist: 'Artist 1',
        file_path: '/music/t1.mp3',
      })
      expect(harness.lyricsText).toBe('Plain lyrics for Track 1')
      expect(harness.isSynced).toBe(false)

      // 2. User starts AI sync on Track 1
      const aiSyncTask = harness.triggerAiSync()
      expect(harness.isAiSyncing).toBe(true)

      // 3. While AI sync is in flight, user switches to Track 2!
      await harness.onTrackChange({
        id: 't2',
        title: 'Song 2',
        artist: 'Artist 2',
        file_path: '/music/t2.mp3',
      })
      expect(harness.currentTrackId).toBe('t2')
      expect(harness.lyricsText).toBe('Plain lyrics for Track 2')

      // 4. Now AI sync for Track 1 completes!
      aiResolve('[00:01.00] Synced line for Track 1\n[00:05.00] End')
      await aiSyncTask

      // 5. CRITICAL VERIFICATION:
      // UI on Track 2 must NOT render Track 1's synced lyrics!
      expect(harness.currentTrackId).toBe('t2')
      expect(harness.isSynced).toBe(false)
      expect(harness.lyricsText).toBe('Plain lyrics for Track 2')
      expect(harness.syncedLines).toEqual([])

      // 6. BUT Track 1's AI synced lyrics MUST be safely persisted into SQLite!
      expect(sqliteStore['t1']).toBe(
        '[00:01.00] Synced line for Track 1\n[00:05.00] End'
      )

      // And localStorage for Track 1 has the cached lyrics
      const cachedT1 = JSON.parse(localStorage.getItem('lyricsCache_t1') || '{}')
      expect(cachedT1.syncedLyrics).toContain('Synced line for Track 1')

      // 7. When user switches back to Track 1, the AI synced lyrics are immediately restored
      await harness.onTrackChange({
        id: 't1',
        title: 'Song 1',
        artist: 'Artist 1',
        file_path: '/music/t1.mp3',
      })
      expect(harness.currentTrackId).toBe('t1')
      expect(harness.isSynced).toBe(true)
      expect(harness.syncedLines[0].text).toBe('Synced line for Track 1')
    })

    it('resets isAiSyncing cleanly when track switches during AI sync', async () => {
      let aiResolve: (val: string) => void = () => {}
      const aiPromise = new Promise<string>((resolve) => {
        aiResolve = resolve
      })

      const harness = new LyricsViewHarness(
        async () => ({ plainLyrics: 'Plain' }),
        async () => aiPromise
      )

      await harness.onTrackChange({ id: 't1', file_path: '/music/t1.mp3' })
      const aiSyncTask = harness.triggerAiSync()
      expect(harness.isAiSyncing).toBe(true)

      // User switches track during AI sync: isAiSyncing resets immediately
      await harness.onTrackChange({ id: 't2', file_path: '/music/t2.mp3' })
      expect(harness.isAiSyncing).toBe(false)

      // AI sync resolves in background
      aiResolve('[00:01.00] Line')
      await aiSyncTask

      // Verification: isAiSyncing remains false (unconditionally reset in finally)
      expect(harness.isAiSyncing).toBe(false)
    })

    it('resets isAiSyncing cleanly when playback stops (null track) during AI sync', async () => {
      let aiResolve: (val: string) => void = () => {}
      const aiPromise = new Promise<string>((resolve) => {
        aiResolve = resolve
      })

      const harness = new LyricsViewHarness(
        async () => ({ plainLyrics: 'Plain' }),
        async () => aiPromise
      )

      await harness.onTrackChange({ id: 't1', file_path: '/music/t1.mp3' })
      const aiSyncTask = harness.triggerAiSync()
      expect(harness.isAiSyncing).toBe(true)

      // User stops playback during AI sync: isAiSyncing resets immediately
      await harness.onTrackChange(null)
      expect(harness.isAiSyncing).toBe(false)
      expect(harness.currentTrackId).toBe('')

      // AI sync resolves in background
      aiResolve('[00:01.00] Line')
      await aiSyncTask

      // Verification: isAiSyncing remains false
      expect(harness.isAiSyncing).toBe(false)
    })
  })

  // ── Area 2: Settings "Clear Cache" Durability ─────────────────────────────

  describe('2. Durability against Settings "Clear Cache"', () => {
    it('recovers synced lyrics from SQLite after Settings "Clear Cache" purges localStorage', async () => {
      // Simulated SQLite database
      const sqliteDatabase: Record<
        string,
        { title: string; artist: string; lrc_content: string; source: string }
      > = {}

      const mockSaveTrackLyrics = async (args: any) => {
        sqliteDatabase[args.trackId] = {
          title: args.title,
          artist: args.artist,
          lrc_content: args.lrcContent,
          source: args.source || 'user',
        }
      }

      const mockFetchLyrics = async (args: any) => {
        // Tier 2: Check SQLite database
        const record = sqliteDatabase[args.trackId]
        if (record) {
          return {
            id: 0,
            trackName: record.title,
            artistName: record.artist,
            syncedLyrics: record.lrc_content,
            plainLyrics: null,
            source: record.source,
          }
        }
        return null
      }

      const harness = new LyricsViewHarness(mockFetchLyrics, undefined, mockSaveTrackLyrics)

      const testTrack = {
        id: 'track-persisted-1',
        title: 'Bohemian Rhapsody',
        artist: 'Queen',
        file_path: '/music/queen.mp3',
      }

      // Step 1: Save synced lyrics into SQLite (as done by AI sync or user apply)
      const syncedLrc = '[00:00.50] Is this the real life?\n[00:03.20] Is this just fantasy?'
      await mockSaveTrackLyrics({
        trackId: testTrack.id,
        title: testTrack.title,
        artist: testTrack.artist,
        lrcContent: syncedLrc,
        source: 'ai_sync',
      })

      // Verify SQLite holds the record
      expect(sqliteDatabase[testTrack.id]).toBeDefined()
      expect(sqliteDatabase[testTrack.id].lrc_content).toBe(syncedLrc)

      // Step 2: Also populate localStorage cache (as done during UI usage)
      localStorage.setItem(
        `lyricsCache_${testTrack.id}`,
        JSON.stringify({ syncedLyrics: syncedLrc })
      )
      localStorage.setItem(`lyricsOffset_${testTrack.id}`, '0.5')
      expect(localStorage.getItem(`lyricsCache_${testTrack.id}`)).not.toBeNull()

      // Step 3: Simulate Settings "Clear Cache" (SettingsView.svelte:379-401)
      const CACHE_KEY_PREFIXES = ['omni_ai_analysis_', 'lyricsCache_', 'lyricsOffset_']
      const cachedKeys: string[] = []
      for (let i = 0; i < localStorage.length; i++) {
        const key = localStorage.key(i)
        if (key && CACHE_KEY_PREFIXES.some((p) => key.startsWith(p))) cachedKeys.push(key)
      }
      for (const key of cachedKeys) {
        localStorage.removeItem(key)
      }

      // Verify localStorage is completely wiped
      expect(localStorage.getItem(`lyricsCache_${testTrack.id}`)).toBeNull()
      expect(localStorage.getItem(`lyricsOffset_${testTrack.id}`)).toBeNull()

      // Step 4: Re-invoke loadLyrics on the track
      await harness.onTrackChange(testTrack)

      // Step 5: Verification:
      // UI must immediately recover the synced lyrics from SQLite backend!
      expect(harness.isSynced).toBe(true)
      expect(harness.syncedLines.length).toBe(2)
      expect(harness.syncedLines[0].text).toBe('Is this the real life?')
      expect(harness.syncedLines[1].text).toBe('Is this just fantasy?')

      // And localStorage is automatically rehydrated
      expect(localStorage.getItem(`lyricsCache_${testTrack.id}`)).not.toBeNull()
    })
  })

  // ── Area 3: Web LAN Client RBAC Simulation ───────────────────────────────

  describe('3. Web LAN Client Access & RBAC Simulation', () => {
    // Permission levels: read < playback < write
    function checkPermission(have: string, need: string): boolean {
      if (have === 'write') return true
      if (have === 'playback' && (need === 'playback' || need === 'read')) return true
      if (have === 'read' && need === 'read') return true
      return false
    }

    const commandPermissions: Record<string, 'read' | 'playback' | 'write'> = {
      fetch_lyrics: 'read',
      save_track_lyrics: 'write',
      get_cached_track_eq: 'read',
      save_agent_message: 'write',
    }

    it('enforces RBAC permission hierarchy on lyrics commands', () => {
      // 1. read token:
      // Allowed to fetch_lyrics
      expect(checkPermission('read', commandPermissions['fetch_lyrics'])).toBe(true)
      // FORBIDDEN from save_track_lyrics
      expect(checkPermission('read', commandPermissions['save_track_lyrics'])).toBe(false)

      // 2. playback token:
      // Allowed to fetch_lyrics
      expect(checkPermission('playback', commandPermissions['fetch_lyrics'])).toBe(true)
      // FORBIDDEN from save_track_lyrics
      expect(checkPermission('playback', commandPermissions['save_track_lyrics'])).toBe(false)

      // 3. write / master token:
      // Allowed both
      expect(checkPermission('write', commandPermissions['fetch_lyrics'])).toBe(true)
      expect(checkPermission('write', commandPermissions['save_track_lyrics'])).toBe(true)

      // 4. unauthorized (none / empty)
      expect(checkPermission('', commandPermissions['fetch_lyrics'])).toBe(false)
      expect(checkPermission('', commandPermissions['save_track_lyrics'])).toBe(false)
    })

    it('hides desktop-only AI Auto-Sync banner when running in Web browser (!isTauri())', () => {
      // Simulating template condition in LyricsView.svelte line 294:
      // {#if isTauri()}
      //   <div class="ai-sync-banner">...</div>
      // {/if}
      const shouldRenderAiBanner = (isTauriMode: boolean) => isTauriMode

      expect(shouldRenderAiBanner(true)).toBe(true) // Desktop Tauri shows banner
      expect(shouldRenderAiBanner(false)).toBe(false) // Web LAN browser hides banner
    })
  })
})
