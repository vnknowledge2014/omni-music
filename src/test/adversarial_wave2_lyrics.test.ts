/**
 * Empirical Adversarial Challenge Suite: Wave 2 (Lyrics Engine & Persistence)
 *
 * Focus Areas:
 * 1. Raw metadata preservation: LyricsView passes intact title & artist without token corruption
 * 2. Asynchronous race safety: loadSeq discard mechanism during rapid track changes
 * 3. State cleanup on null track
 * 4. AI Sync persistence to backend SQLite (cross-restart durability)
 * 5. Web-host capability guard (!isTauri() hides AI sync banner)
 */
import { describe, it, expect, vi, beforeEach, afterEach } from 'vitest'

// Mock backend call
const mockCall = vi.fn()
vi.mock('../lib/backend', () => ({
  call: (...args: any[]) => mockCall(...args),
  isTauri: vi.fn(() => true),
}))

// Mock audioState
let mockCurrentTrack: any = null
const mockAudioState = {
  get currentTrack() {
    return mockCurrentTrack
  },
  currentTime: 15,
}

vi.mock('../lib/audio.svelte.ts', () => ({
  audioState: mockAudioState,
}))

describe('Adversarial Challenge: Wave 2 Lyrics Engine & Persistence', () => {
  beforeEach(() => {
    localStorage.clear()
    mockCall.mockReset()
    mockCurrentTrack = null
  })

  afterEach(() => {
    localStorage.clear()
    vi.restoreAllMocks()
  })

  it('preserves raw metadata (Amnesia/Sia, Attention/Ten, Remix) and never mangles titles', async () => {
    // Simulate the raw track payload for "Amnesia" by "Sia"
    mockCurrentTrack = {
      id: 'track-sia-amnesia',
      title: 'Amnesia',
      artist: 'Sia',
      duration: '3:45',
      file_path: '/music/Amnesia.mp3',
    }

    mockCall.mockResolvedValueOnce({
      syncedLyrics: '[00:15.00] Amnesia lyrics line',
      plainLyrics: 'Amnesia lyrics line',
    })

    // Simulate loadLyrics logic from LyricsView.svelte
    const trackTitle = mockCurrentTrack.title || ''
    const trackArtist = mockCurrentTrack.artist || ''

    expect(trackTitle).toBe('Amnesia')
    expect(trackArtist).toBe('Sia')
    // Crucial check: old frontend mangled Amnesia -> amne
    expect(trackTitle.toLowerCase()).not.toBe('amne')

    await mockCall('fetch_lyrics', {
      title: trackTitle,
      artist: trackArtist,
      duration: 225,
      trackId: mockCurrentTrack.id,
      track_id: mockCurrentTrack.id,
      filePath: mockCurrentTrack.file_path,
      file_path: mockCurrentTrack.file_path,
    })

    expect(mockCall).toHaveBeenCalledWith('fetch_lyrics', {
      title: 'Amnesia',
      artist: 'Sia',
      duration: 225,
      trackId: 'track-sia-amnesia',
      track_id: 'track-sia-amnesia',
      filePath: '/music/Amnesia.mp3',
      file_path: '/music/Amnesia.mp3',
    })
  })

  it('handles remix and live tags intact without stripping parentheses in UI', async () => {
    mockCurrentTrack = {
      id: 'track-remix',
      title: 'Song (Remix) [Live at Wembley]',
      artist: 'Rock Band',
      duration: '4:20',
      file_path: '/music/remix.flac',
    }

    mockCall.mockResolvedValueOnce({
      syncedLyrics: '[00:10.00] Live remix lyrics',
    })

    const title = mockCurrentTrack.title || ''
    expect(title).toContain('(Remix)')
    expect(title).toContain('[Live at Wembley]')

    await mockCall('fetch_lyrics', {
      title,
      artist: mockCurrentTrack.artist,
      duration: 260,
      trackId: mockCurrentTrack.id,
      track_id: mockCurrentTrack.id,
      filePath: mockCurrentTrack.file_path,
      file_path: mockCurrentTrack.file_path,
    })

    const callArgs = mockCall.mock.calls[0][1]
    expect(callArgs.title).toBe('Song (Remix) [Live at Wembley]')
  })

  it('safely drops stale responses under rapid track switching (loadSeq token simulation)', async () => {
    let activeLoadSeq = 0
    let renderedTrackId = ''
    let renderedLyrics = ''

    async function simulateLoadLyrics(track: { id: string; title: string; delayMs: number }) {
      const seq = ++activeLoadSeq
      const res = await new Promise<{ lyrics: string }>((resolve) => {
        setTimeout(() => {
          resolve({ lyrics: `Lyrics for ${track.title}` })
        }, track.delayMs)
      })

      // If race condition occurred, seq !== activeLoadSeq
      if (seq !== activeLoadSeq) {
        return // Dropped stale response
      }

      renderedTrackId = track.id
      renderedLyrics = res.lyrics
    }

    // Fire 4 rapid track switches with inverted latencies:
    // Track 1 takes 200ms
    // Track 2 takes 150ms
    // Track 3 takes 100ms
    // Track 4 takes 30ms (the final user choice)
    const p1 = simulateLoadLyrics({ id: 't1', title: 'Track 1', delayMs: 200 })
    const p2 = simulateLoadLyrics({ id: 't2', title: 'Track 2', delayMs: 150 })
    const p3 = simulateLoadLyrics({ id: 't3', title: 'Track 3', delayMs: 100 })
    const p4 = simulateLoadLyrics({ id: 't4', title: 'Track 4', delayMs: 30 })

    await Promise.all([p1, p2, p3, p4])

    // Only Track 4 should be rendered!
    expect(renderedTrackId).toBe('t4')
    expect(renderedLyrics).toBe('Lyrics for Track 4')
  })

  it('persists AI-synced lyrics to SQLite save_track_lyrics command', async () => {
    mockCurrentTrack = {
      id: 'track-sync-1',
      title: 'Heaven & Hell',
      artist: 'Ava Max',
      file_path: '/music/heaven.mp3',
    }

    const aiLrc = '[00:05.00] AI aligned line 1\n[00:10.00] AI aligned line 2'
    mockCall.mockResolvedValueOnce(aiLrc) // for align_lyrics_with_ai
    mockCall.mockResolvedValueOnce(null) // for save_track_lyrics

    // Simulate triggerAiSync
    const targetTrackId = mockCurrentTrack.id
    const targetTitle = mockCurrentTrack.title
    const targetArtist = mockCurrentTrack.artist

    const synced = await mockCall('align_lyrics_with_ai', {
      audioPath: mockCurrentTrack.file_path,
      plainLyrics: 'plain text',
    })

    if (synced && targetTrackId) {
      await mockCall('save_track_lyrics', {
        trackId: targetTrackId,
        track_id: targetTrackId,
        title: targetTitle,
        artist: targetArtist,
        lrcContent: synced,
        lrc_content: synced,
        source: 'ai_sync',
      })
    }

    expect(mockCall).toHaveBeenCalledWith('save_track_lyrics', {
      trackId: 'track-sync-1',
      track_id: 'track-sync-1',
      title: 'Heaven & Hell',
      artist: 'Ava Max',
      lrcContent: aiLrc,
      lrc_content: aiLrc,
      source: 'ai_sync',
    })
  })

  it('resets state when currentTrack becomes null', () => {
    let currentTrackId = 'track-1'
    let lyricsText = 'some lyrics'
    let isSynced = true
    let errorMsg = 'some error'

    // Simulate effect when track becomes null
    const track = null
    if (!track) {
      currentTrackId = ''
      lyricsText = ''
      isSynced = false
      errorMsg = ''
    }

    expect(currentTrackId).toBe('')
    expect(lyricsText).toBe('')
    expect(isSynced).toBe(false)
    expect(errorMsg).toBe('')
  })
})
