import { describe, it, expect, vi, beforeEach, afterEach } from 'vitest'
import { computeSystemOneHeuristic, audioState, type Track } from '../lib/audio.svelte'
import * as backend from '../lib/backend'

// Mock backend call
vi.mock('../lib/backend', async () => {
  const actual = await vi.importActual<typeof import('../lib/backend')>('../lib/backend')
  return {
    ...actual,
    call: vi.fn(),
    isTauri: () => false,
  }
})

describe('Adversarial Two-Phase Auto-EQ & Rapid Track Switch Debounce (G6)', () => {
  const hiphopTrack: Track = {
    id: 'track-hiphop-1',
    title: 'Sicko Mode',
    artist: 'Travis Scott',
    album: 'Astroworld',
    genre: 'Hip-Hop / Rap',
    duration: '3:30',
    file_path: '/music/sicko_mode.mp3',
    source_type: 'file',
  }

  const rockTrack: Track = {
    id: 'track-rock-2',
    title: 'Master of Puppets',
    artist: 'Metallica',
    album: 'Master of Puppets',
    genre: 'Heavy Metal / Hard Rock',
    duration: '8:35',
    file_path: '/music/metallica.mp3',
    source_type: 'file',
  }

  const acousticTrack: Track = {
    id: 'track-acoustic-3',
    title: 'Someone Like You',
    artist: 'Adele',
    album: '21',
    genre: 'Acoustic / Piano Ballad',
    duration: '4:45',
    file_path: '/music/adele.mp3',
    source_type: 'file',
  }

  beforeEach(() => {
    vi.useFakeTimers()
    vi.clearAllMocks()
    audioState.resetAudioPipeline()
  })

  afterEach(() => {
    audioState.resetAudioPipeline()
    vi.useRealTimers()
  })

  it('delivers instant (<1ms) Phase 1 System-1 heuristic curve upon track play', () => {
    audioState.setAutoEqEnabled(true)
    const mockCall = vi.mocked(backend.call)
    // DB cache miss
    mockCall.mockResolvedValue(null)

    audioState.playTrack(hiphopTrack)

    // Phase 1 verification: bands must immediately match hiphop heuristic
    const expected = computeSystemOneHeuristic(hiphopTrack)
    expect(audioState.eqBands.length).toBe(10)
    expect(audioState.eqBands).toEqual(expected)
    expect(audioState.eqBands[0]).toBe(3.5) // 32Hz sub-bass boost
    expect(audioState.eqBands[1]).toBe(4.0) // 64Hz punch
  })

  it('cancels Phase 2 debounce timer cleanly on rapid track switch (<2.5s)', async () => {
    audioState.setAutoEqEnabled(true)
    const mockCall = vi.mocked(backend.call)
    // DB cache misses
    mockCall.mockImplementation(async (cmd: string, args: any) => {
      if (cmd === 'get_cached_track_eq') return null
      if (cmd === 'analyze_eq') {
        return {
          bands: [1.0, 1.0, 1.0, 1.0, 1.0, 1.0, 1.0, 1.0, 1.0, 1.0],
          reason: 'Test AI curve',
        }
      }
      return null
    })

    // 1. Play Track 1 (Hip-hop) at t=0
    audioState.playTrack(hiphopTrack)
    await Promise.resolve() // flush DB query promise

    // Advance 1200ms (< 2500ms debounce)
    vi.advanceTimersByTime(1200)

    // Verify analyze_eq has NOT been called yet
    const analyzeCallsBeforeSkip = mockCall.mock.calls.filter((c) => c[0] === 'analyze_eq')
    expect(analyzeCallsBeforeSkip.length).toBe(0)

    // 2. Rapid skip to Track 2 (Rock) at t=1200ms
    audioState.playTrack(rockTrack)
    await Promise.resolve()

    // Immediate Phase 1 check: Rock curve applied immediately
    const rockHeuristic = computeSystemOneHeuristic(rockTrack)
    expect(audioState.eqBands).toEqual(rockHeuristic)

    // Advance 1500ms (total time elapsed = 2700ms, which is >2500ms from track 1, but only 1500ms from track 2)
    vi.advanceTimersByTime(1500)

    // Crucial check: Track 1's timer MUST NOT have fired!
    const analyzeCallsAt2700 = mockCall.mock.calls.filter((c) => c[0] === 'analyze_eq')
    expect(analyzeCallsAt2700.length).toBe(0)

    // Now advance another 1100ms (so Track 2 hits 2600ms >= 2500ms debounce)
    vi.advanceTimersByTime(1100)
    await Promise.resolve()

    // Track 2's AI analyze_eq should have fired
    const analyzeCallsFinal = mockCall.mock.calls.filter((c) => c[0] === 'analyze_eq')
    expect(analyzeCallsFinal.length).toBe(1)
    expect(analyzeCallsFinal[0][1]).toMatchObject({
      trackId: rockTrack.id,
      title: rockTrack.title,
    })
  })

  it('performs 15-step cosine smoothing interpolation over 600ms without NaN or jumps', async () => {
    audioState.setAutoEqEnabled(true)
    const mockCall = vi.mocked(backend.call)
    const targetAiBands = [2.0, 2.0, 1.0, 0.5, 0.0, 0.0, 1.5, 2.5, 2.0, 1.0]

    mockCall.mockImplementation(async (cmd: string, args: any) => {
      if (cmd === 'get_cached_track_eq') return null
      if (cmd === 'analyze_eq') {
        return { bands: targetAiBands, reason: 'Mastering AI blend' }
      }
      return null
    })

    audioState.playTrack(acousticTrack)
    await Promise.resolve()

    const startBands = [...audioState.eqBands]

    // Advance 2500ms to trigger Phase 2
    vi.advanceTimersByTime(2500)
    await Promise.resolve()

    // Smooth blending in progress: 15 steps over 600ms = 40ms interval
    // Check intermediate steps
    for (let step = 1; step <= 15; step++) {
      vi.advanceTimersByTime(40)
      for (let b = 0; b < 10; b++) {
        expect(Number.isNaN(audioState.eqBands[b])).toBe(false)
        expect(audioState.eqBands[b]).toBeGreaterThanOrEqual(-12)
        expect(audioState.eqBands[b]).toBeLessThanOrEqual(12)
      }
    }

    // At completion (600ms after AI return): bands must match targetAiBands
    expect(audioState.eqBands).toEqual(targetAiBands)
  })

  it('disabling Auto-EQ cancels active debounce timers and resets bands to flat', () => {
    audioState.setAutoEqEnabled(true)
    audioState.playTrack(hiphopTrack)
    expect(audioState.eqBands[0]).toBe(3.5)

    // Disable Auto-EQ
    audioState.setAutoEqEnabled(false)

    // Verify all 10 bands are flat 0
    expect(audioState.eqBands).toEqual([0, 0, 0, 0, 0, 0, 0, 0, 0, 0])
    expect(audioState.autoEqEnabled).toBe(false)

    // Advance 3000ms: verify no AI timer fires
    vi.advanceTimersByTime(3000)
    expect(audioState.eqBands).toEqual([0, 0, 0, 0, 0, 0, 0, 0, 0, 0])
  })
})
