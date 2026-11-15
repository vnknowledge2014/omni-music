/**
 * Empirical Adversarial Challenge Suite: Wave 1 (Track & Duration Normalization)
 *
 * Focus Areas:
 * 1. localStorage['omni_player_state'] self-healing, rehydration, and re-persistence
 * 2. Rapid track switching race conditions in LyricsView logic
 * 3. fromWireTrack and LAN snapshot resilience under extreme/malformed payloads
 * 4. Fuzzing and boundary stress testing of duration parsing and track normalization
 */
import { describe, it, expect, vi, beforeEach, afterEach } from 'vitest'
import {
  parseDurationSeconds,
  formatDuration,
  plausibleDuration,
  normalizeTrack,
  MAX_PLAUSIBLE_DURATION,
  type Track,
} from '../lib/trackNormalize'
import { fromWireTrack, toWireTrack, type PlaybackSnapshot } from '../lib/deviceSync'
import { durationSeconds } from '../lib/recordingIdentity'

describe('Adversarial Challenge 1: localStorage self-healing & re-persistence', () => {
  beforeEach(() => {
    localStorage.clear()
    vi.resetModules()
  })

  afterEach(() => {
    localStorage.clear()
  })

  it('heals corrupted storage with numeric duration and immediately re-persists clean string duration', async () => {
    // Simulate turn 11 screenshot bug state in localStorage:
    // currentTrack has duration: 162 (number) and top-level duration is 162
    const corruptedState = {
      currentTrack: {
        id: 'track-ava',
        title: 'Kings & Queens',
        artist: 'Ava Max',
        album: 'Heaven & Hell',
        duration: 162, // numeric bug
      },
      duration: 162,
      baseQueue: [
        { id: 'q1', title: 'Next Up', artist: 'Artist', duration: 200 },
      ],
      unplayed: [
        { id: 'q1', title: 'Next Up', artist: 'Artist', duration: 200 },
      ],
      playbackHistory: [
        { id: 'h1', title: 'Previous', artist: 'Artist', duration: 180 },
      ],
      isShuffle: false,
      repeatMode: 'none',
      volume: 85,
      currentTime: 12,
    }

    localStorage.setItem('omni_player_state', JSON.stringify(corruptedState))

    // Import audio module so restoreState() executes on startup
    const { audioState } = await import('../lib/audio.svelte')

    // 1. Verify in-memory state is normalized
    expect(audioState.currentTrack).not.toBeNull()
    expect(typeof audioState.currentTrack?.duration).toBe('string')
    expect(audioState.currentTrack?.duration).toBe('2:42')
    expect(audioState.duration).toBe(162)

    // Verify queue tracks are also healed
    expect(audioState.queue[0]?.duration).toBe('3:20')
    expect(typeof audioState.queue[0]?.duration).toBe('string')
    expect(audioState.unplayed[0]?.duration).toBe('3:20')
    expect(audioState.playbackHistory[0]?.duration).toBe('3:00')

    // 2. Verify self-healing persisted clean data BACK to localStorage immediately
    const persistedRaw = localStorage.getItem('omni_player_state')
    expect(persistedRaw).not.toBeNull()

    const persisted = JSON.parse(persistedRaw!)
    expect(persisted.currentTrack).toBeDefined()
    expect(typeof persisted.currentTrack.duration).toBe('string')
    expect(persisted.currentTrack.duration).toBe('2:42')
    expect(persisted.duration).toBe(162)

    // Queues in localStorage must also be healed
    expect(typeof persisted.baseQueue[0].duration).toBe('string')
    expect(persisted.baseQueue[0].duration).toBe('3:20')
    expect(typeof persisted.unplayed[0].duration).toBe('string')
    expect(persisted.unplayed[0].duration).toBe('3:20')
    expect(typeof persisted.playbackHistory[0].duration).toBe('string')
    expect(persisted.playbackHistory[0].duration).toBe('3:00')
  })

  it('heals currentTrack with missing/zero duration using savedDurationSec (3600s)', async () => {
    const corruptedState = {
      currentTrack: {
        id: 'track-long',
        title: 'Epic Mix',
        artist: 'DJ',
        album: 'Live',
        duration: '0:00', // missing / zero
      },
      duration: 3600, // savedDurationSec is 1 hour
    }

    localStorage.setItem('omni_player_state', JSON.stringify(corruptedState))

    const { audioState } = await import('../lib/audio.svelte')

    expect(audioState.currentTrack).not.toBeNull()
    expect(audioState.currentTrack?.duration).toBe('60:00')
    expect(audioState.duration).toBe(3600)

    const persisted = JSON.parse(localStorage.getItem('omni_player_state')!)
    expect(persisted.currentTrack.duration).toBe('60:00')
    expect(persisted.duration).toBe(3600)
  })

  it('heals string numeric duration ("162") in storage and re-persists formatted "2:42"', async () => {
    const corruptedState = {
      currentTrack: {
        id: 'track-str-num',
        title: 'Song',
        artist: 'Artist',
        duration: '162', // string number
      },
      duration: 162,
    }

    localStorage.setItem('omni_player_state', JSON.stringify(corruptedState))

    const { audioState } = await import('../lib/audio.svelte')

    expect(audioState.currentTrack?.duration).toBe('2:42')

    const persisted = JSON.parse(localStorage.getItem('omni_player_state')!)
    expect(persisted.currentTrack.duration).toBe('2:42')
  })

  it('safely handles extreme out-of-bounds duration in storage without crashing or producing NaN', async () => {
    const corruptedState = {
      currentTrack: {
        id: 'track-extreme',
        title: 'Corrupted Track',
        artist: 'Bug',
        duration: 999999999, // > 24 hours
      },
      duration: 999999999,
    }

    localStorage.setItem('omni_player_state', JSON.stringify(corruptedState))

    const { audioState } = await import('../lib/audio.svelte')

    expect(audioState.currentTrack).not.toBeNull()
    // Invalid duration clamped to 0:00
    expect(audioState.currentTrack?.duration).toBe('0:00')
    expect(audioState.duration).toBe(0)
  })

  it('safely handles negative duration and NaN in storage', async () => {
    const corruptedState = {
      currentTrack: {
        id: 'track-neg',
        title: 'Negative Track',
        artist: 'Bug',
        duration: -100,
      },
      duration: -100,
    }

    localStorage.setItem('omni_player_state', JSON.stringify(corruptedState))

    const { audioState } = await import('../lib/audio.svelte')

    expect(audioState.currentTrack?.duration).toBe('0:00')
    expect(audioState.duration).toBe(0)
  })

  it('handles completely malformed non-JSON in localStorage gracefully', async () => {
    localStorage.setItem('omni_player_state', '{ broken json: true, ')

    const { audioState } = await import('../lib/audio.svelte')

    // Module should load cleanly without throwing an unhandled exception
    expect(audioState).toBeDefined()
  })
})

describe('Adversarial Challenge 2: Fast track switching race simulation in LyricsView', () => {
  /**
   * Model the exact race-prevention logic from LyricsView.svelte:
   * activeLoadSeq token guarding asynchronous responses from call('fetch_lyrics').
   */
  class LyricsViewHarness {
    activeLoadSeq = 0
    currentTrackId = ''
    lyricsText = ''
    syncedLines: { time: number; text: string }[] = []
    isSynced = false
    isLoading = false
    errorMsg = ''

    // Simulated network fetcher: returns promise resolving to payload
    fetcher: (trackId: string, seq: number) => Promise<any>

    constructor(fetcher: (trackId: string, seq: number) => Promise<any>) {
      this.fetcher = fetcher
    }

    async onTrackChange(track: { id: string; title: string; artist: string; duration?: any } | null) {
      if (!track) {
        this.currentTrackId = ''
        this.lyricsText = ''
        this.syncedLines = []
        this.isSynced = false
        this.errorMsg = ''
        this.isLoading = false
        return
      }

      if (track.id !== this.currentTrackId) {
        this.currentTrackId = track.id
        await this.loadLyrics(track)
      }
    }

    async loadLyrics(track: { id: string; title: string; artist: string; duration?: any }) {
      const seq = ++this.activeLoadSeq
      this.isLoading = true
      this.errorMsg = ''
      this.lyricsText = ''
      this.syncedLines = []
      this.isSynced = false

      try {
        const res = await this.fetcher(track.id, seq)

        // Wave 1 guard: ignore stale response
        if (seq !== this.activeLoadSeq) return

        if (res) {
          if (res.syncedLyrics) {
            this.isSynced = true
            this.syncedLines = [{ time: 0, text: res.syncedLyrics }]
          } else if (res.plainLyrics) {
            this.lyricsText = res.plainLyrics
          } else {
            this.errorMsg = 'Không tìm thấy lời bài hát'
          }
        }
      } catch (e: any) {
        if (seq !== this.activeLoadSeq) return
        this.errorMsg = 'Lỗi khi lấy lời bài hát: ' + (e?.message || e)
      }

      if (seq === this.activeLoadSeq) {
        this.isLoading = false
      }
    }
  }

  it('correctly drops 4 stale responses when 5 rapid track switches occur out of order', async () => {
    // Track 1: takes 380ms
    // Track 2: takes 280ms
    // Track 3: takes 190ms
    // Track 4: takes 100ms
    // Track 5: takes 10ms (resolves first!)
    const delays: Record<string, number> = {
      't1': 380,
      't2': 280,
      't3': 190,
      't4': 100,
      't5': 10,
    }

    const completedResolutions: string[] = []

    const harness = new LyricsViewHarness(async (trackId, _seq) => {
      const delay = delays[trackId] ?? 50
      await new Promise((resolve) => setTimeout(resolve, delay))
      completedResolutions.push(trackId)
      return {
        plainLyrics: `Lyrics for ${trackId}`,
      }
    })

    // Fire 5 rapid switches in sequence without awaiting
    const p1 = harness.onTrackChange({ id: 't1', title: 'T1', artist: 'A1' })
    const p2 = harness.onTrackChange({ id: 't2', title: 'T2', artist: 'A2' })
    const p3 = harness.onTrackChange({ id: 't3', title: 'T3', artist: 'A3' })
    const p4 = harness.onTrackChange({ id: 't4', title: 'T4', artist: 'A4' })
    const p5 = harness.onTrackChange({ id: 't5', title: 'T5', artist: 'A5' })

    // Wait for all promises to resolve
    await Promise.all([p1, p2, p3, p4, p5])

    // Wait extra for all delayed timeouts to finish
    await new Promise((resolve) => setTimeout(resolve, 250))

    // Confirm that network responses arrived in reverse order (t5 first, t1 last)
    expect(completedResolutions).toEqual(['t5', 't4', 't3', 't2', 't1'])

    // The display MUST show Track 5's lyrics, NOT Track 1's or Track 2's!
    expect(harness.lyricsText).toBe('Lyrics for t5')
    expect(harness.currentTrackId).toBe('t5')
    expect(harness.isLoading).toBe(false)
    expect(harness.errorMsg).toBe('')
  })

  it('drops earlier network errors so they never overwrite a successful later track', async () => {
    const harness = new LyricsViewHarness(async (trackId, _seq) => {
      if (trackId === 't1-fail') {
        // Slow error (100ms)
        await new Promise((resolve) => setTimeout(resolve, 100))
        throw new Error('Network timeout on t1')
      } else {
        // Fast success (20ms)
        await new Promise((resolve) => setTimeout(resolve, 20))
        return { plainLyrics: 'Success lyrics for t2' }
      }
    })

    const p1 = harness.onTrackChange({ id: 't1-fail', title: 'Fail', artist: 'A' })
    const p2 = harness.onTrackChange({ id: 't2-ok', title: 'OK', artist: 'B' })

    await Promise.allSettled([p1, p2])
    await new Promise((resolve) => setTimeout(resolve, 150))

    // T1's error must have been dropped
    expect(harness.lyricsText).toBe('Success lyrics for t2')
    expect(harness.errorMsg).toBe('')
    expect(harness.isLoading).toBe(false)
  })

  it('handles track switching back and forth (A -> B -> A) safely', async () => {
    let callCount = 0
    const harness = new LyricsViewHarness(async (trackId, seq) => {
      callCount++
      const delay = trackId === 'A' && seq === 1 ? 120 : 20
      await new Promise((resolve) => setTimeout(resolve, delay))
      return { plainLyrics: `Lyrics for ${trackId} (call ${seq})` }
    })

    // Select A (seq 1, slow 120ms)
    harness.onTrackChange({ id: 'A', title: 'A', artist: 'A' })
    // Select B (seq 2, fast 20ms)
    harness.onTrackChange({ id: 'B', title: 'B', artist: 'B' })
    // Select A again (seq 3, fast 20ms)
    harness.onTrackChange({ id: 'A', title: 'A', artist: 'A' })

    await new Promise((resolve) => setTimeout(resolve, 180))

    expect(harness.activeLoadSeq).toBe(3)
    expect(harness.lyricsText).toBe('Lyrics for A (call 3)')
    expect(harness.isLoading).toBe(false)
  })
})

describe('Adversarial Challenge 3: fromWireTrack & LAN snapshot resilience', () => {
  const dummyResolver = (cover?: string | null) =>
    cover ? `http://resolved/${cover}` : undefined

  it('normalizes malformed wire tracks with numbers and undefined fields', () => {
    const rawWire = {
      id: 99999,
      title: 12345,
      artist: null,
      album: undefined,
      duration: 162, // numeric seconds
      cover: 'ava.jpg',
    }

    const normalized = fromWireTrack(rawWire as any, dummyResolver)
    expect(normalized).not.toBeNull()
    expect(normalized?.id).toBe('99999')
    expect(normalized?.title).toBe('12345')
    expect(normalized?.artist).toBe('')
    expect(normalized?.album).toBe('')
    expect(normalized?.duration).toBe('2:42')
    expect(typeof normalized?.duration).toBe('string')
    expect(normalized?.cover).toBe('http://resolved/ava.jpg')
    expect(normalized?.rawCoverUrl).toBe('ava.jpg')

    // String operations must never throw
    expect(() => normalized?.title.toLowerCase()).not.toThrow()
    expect(() => normalized?.artist.toLowerCase()).not.toThrow()
    expect(() => normalized?.album.toLowerCase()).not.toThrow()
    expect(() => normalized?.duration.split(':')).not.toThrow()
  })

  it('normalizes wire tracks with negative, NaN, and sentinel durations to "0:00"', () => {
    const neg = fromWireTrack({ id: '1', duration: -50 } as any, dummyResolver)
    expect(neg?.duration).toBe('0:00')

    const nan = fromWireTrack({ id: '2', duration: NaN } as any, dummyResolver)
    expect(nan?.duration).toBe('0:00')

    const inf = fromWireTrack({ id: '3', duration: Infinity } as any, dummyResolver)
    expect(inf?.duration).toBe('0:00')

    const sentinel = fromWireTrack({ id: '4', duration: 18446744073709551615 / 44100 } as any, dummyResolver)
    expect(sentinel?.duration).toBe('0:00')
  })

  it('handles null, undefined, empty object, and non-object wire inputs gracefully', () => {
    expect(fromWireTrack(null, dummyResolver)).toBeNull()
    expect(fromWireTrack(undefined, dummyResolver)).toBeNull()

    const empty = fromWireTrack({} as any, dummyResolver)
    expect(empty).not.toBeNull()
    expect(empty?.id).toBe('')
    expect(empty?.title).toBe('')
    expect(empty?.duration).toBe('0:00')
  })

  it('normalizes a full PlaybackSnapshot with malformed track and queue entries', () => {
    const snapshot: PlaybackSnapshot = {
      device_id: 'dev-1',
      device_name: 'Living Room',
      track: {
        id: 't-live',
        title: 'Song',
        artist: 'Artist',
        duration: 195, // numeric
      },
      position_seconds: 15,
      duration_seconds: 195,
      is_playing: true,
      volume: 75,
      shuffle: false,
      repeat_mode: 'none',
      updated_at: Date.now(),
      queue: [
        { id: 'q1', duration: 162 },
        { id: 'q2', duration: '62:03', title: null },
        { id: 'q3', duration: -10, artist: 42 },
        { id: 'q4', duration: '1:02:03' },
        null,
        undefined,
        {},
      ],
    }

    // Process snapshot track
    const current = normalizeTrack(
      fromWireTrack(snapshot.track as Track, dummyResolver),
      snapshot.duration_seconds,
    ) as Track

    expect(current.duration).toBe('3:15')
    expect(typeof current.duration).toBe('string')

    // Process snapshot queue
    const queue = (snapshot.queue ?? [])
      .map((t) => normalizeTrack(fromWireTrack(t as Track, dummyResolver)))
      .filter((t): t is Track => Boolean(t && t.id))

    expect(queue.length).toBe(4)
    expect(queue[0].duration).toBe('2:42')
    expect(queue[1].duration).toBe('62:03')
    expect(queue[1].title).toBe('')
    expect(queue[2].duration).toBe('0:00')
    expect(queue[2].artist).toBe('42')
    expect(queue[3].duration).toBe('62:03')
  })
})

describe('Adversarial Challenge 4: Fuzzing & boundary stress testing', () => {
  it('survives 10,000 random generated duration strings and numbers without throwing', () => {
    const randomChars = '0123456789:.-+eE \t\nabcxyz!@#$'

    for (let i = 0; i < 10000; i++) {
      // Generate randomized string or number
      let input: any
      const kind = i % 5

      if (kind === 0) {
        // Random number
        input = (Math.random() - 0.5) * 200000
      } else if (kind === 1) {
        // Special float
        const specials = [0, -0, NaN, Infinity, -Infinity, Number.MIN_VALUE, Number.MAX_VALUE, Number.EPSILON]
        input = specials[i % specials.length]
      } else {
        // Random string of length 0 to 15
        const len = Math.floor(Math.random() * 15)
        let str = ''
        for (let j = 0; j < len; j++) {
          str += randomChars[Math.floor(Math.random() * randomChars.length)]
        }
        input = str
      }

      // Must never throw
      expect(() => {
        const parsed = parseDurationSeconds(input)
        if (parsed !== null) {
          expect(typeof parsed).toBe('number')
          expect(Number.isFinite(parsed)).toBe(true)
          expect(parsed).toBeGreaterThanOrEqual(0)
          expect(parsed).toBeLessThanOrEqual(MAX_PLAUSIBLE_DURATION)
        }
      }).not.toThrow()
    }
  })

  it('proves bijective round-trip consistency: parse(format(s)) === s for all seconds', () => {
    // Test all edge seconds up to 86400
    const testPoints = [
      0, 1, 2, 59, 60, 61, 119, 120, 162, 599, 600, 3599, 3600, 3601,
      3723, 7200, 10000, 43200, 86399, 86400,
    ]

    for (const sec of testPoints) {
      const formatted = formatDuration(sec)
      const parsed = parseDurationSeconds(formatted)
      expect(parsed).toBe(sec)
    }

    // Also test 1,000 random valid integers in [0, 86400]
    for (let i = 0; i < 1000; i++) {
      const sec = Math.floor(Math.random() * 86401)
      const formatted = formatDuration(sec)
      const parsed = parseDurationSeconds(formatted)
      expect(parsed).toBe(sec)
    }
  })

  it('guarantees normalized tracks are impervious to prototype pollution and dangerous properties', () => {
    const maliciousPayload = JSON.parse(`{
      "id": "malicious-1",
      "title": "Clean Title",
      "__proto__": { "polluted": true },
      "constructor": { "prototype": { "hacked": true } }
    }`)

    const normalized = normalizeTrack<any>(maliciousPayload)
    expect(normalized.id).toBe('malicious-1')
    expect(normalized.title).toBe('Clean Title')
    expect(normalized.duration).toBe('0:00')
    expect((Object.prototype as any).polluted).toBeUndefined()
    expect((Object.prototype as any).hacked).toBeUndefined()
  })

  it('guarantees durationSeconds from recordingIdentity handles all types', () => {
    expect(durationSeconds({ id: '1', duration: 162 })).toBe(162)
    expect(durationSeconds({ id: '2', duration: '162' })).toBe(162)
    expect(durationSeconds({ id: '3', duration: '2:42' })).toBe(162)
    expect(durationSeconds({ id: '4', duration: '60:00' })).toBe(3600)
    expect(durationSeconds({ id: '5', duration: '1:02:03' })).toBe(3723)
    expect(durationSeconds({ id: '6', duration: -10 })).toBe(0)
    expect(durationSeconds({ id: '7', duration: NaN as any })).toBe(0)
    expect(durationSeconds({ id: '8', duration: undefined as any })).toBe(0)
    expect(durationSeconds(null as any)).toBe(0)
  })
})
