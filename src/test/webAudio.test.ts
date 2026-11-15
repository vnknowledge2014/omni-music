/**
 * Tests that the browser playback engine reproduces the Rust engine's signal
 * chain. If these drift, a track sounds different on web than on desktop and
 * "1:1 parity" stops being true.
 */
import { describe, it, expect, beforeEach, afterEach, vi } from 'vitest'
import {
  EQ_FREQUENCIES,
  filterTypeForFrequency,
  preGainFor,
  isAbortError,
  WebAudioPlayer,
} from '../lib/webAudio'

describe('EQ parity with src-tauri/src/eq.rs', () => {
  it('uses the same ten centre frequencies', () => {
    expect([...EQ_FREQUENCIES]).toEqual([32, 64, 125, 250, 500, 1000, 2000, 4000, 8000, 16000])
  })

  it('maps each band to the same filter type as eq.rs', () => {
    // eq.rs: freq <= 64 -> low shelf, freq >= 8000 -> high shelf, else peaking
    expect(filterTypeForFrequency(32)).toBe('lowshelf')
    expect(filterTypeForFrequency(64)).toBe('lowshelf')
    expect(filterTypeForFrequency(125)).toBe('peaking')
    expect(filterTypeForFrequency(4000)).toBe('peaking')
    expect(filterTypeForFrequency(8000)).toBe('highshelf')
    expect(filterTypeForFrequency(16000)).toBe('highshelf')
  })

  it('assigns a shelf to exactly the first two and last two bands', () => {
    const types = EQ_FREQUENCIES.map(filterTypeForFrequency)
    expect(types.filter((t) => t === 'lowshelf')).toHaveLength(2)
    expect(types.filter((t) => t === 'highshelf')).toHaveLength(2)
    expect(types.filter((t) => t === 'peaking')).toHaveLength(6)
  })
})

describe('preGainFor (mirrors recalc_pre_gain in audio_engine.rs)', () => {
  it('is unity when nothing is boosted', () => {
    expect(preGainFor(new Array(10).fill(0))).toBe(1)
  })

  it('is unity when every band is cut', () => {
    // recalc_pre_gain folds from 0.0, so negative-only gains leave it at 1.
    expect(preGainFor([-6, -3, -12, 0, 0, 0, 0, 0, 0, 0])).toBe(1)
  })

  it('attenuates by the largest boost', () => {
    // +6 dB boost -> pre-gain 10^(-6/20) ≈ 0.501
    expect(preGainFor([0, 0, 6, 0, 0, 0, 0, 0, 0, 0])).toBeCloseTo(0.5012, 3)
    // +12 dB -> ≈ 0.251
    expect(preGainFor([12, 0, 0, 0, 0, 0, 0, 0, 0, 0])).toBeCloseTo(0.2512, 3)
  })

  it('uses the maximum, not the sum, of the boosts', () => {
    expect(preGainFor([6, 6, 6, 0, 0, 0, 0, 0, 0, 0])).toBeCloseTo(preGainFor([6, 0, 0, 0, 0, 0, 0, 0, 0, 0]), 6)
  })

  it('never returns a value above unity', () => {
    for (const g of [[-20], [0], [3], [12]]) {
      expect(preGainFor([...g, ...new Array(9).fill(0)])).toBeLessThanOrEqual(1)
    }
  })
})

describe('isAbortError (track-switch interruption guard)', () => {
  it('recognizes DOMException-style AbortError by name or message', () => {
    const domAbort = Object.assign(new Error('The play() request was interrupted by a new load request.'), {
      name: 'AbortError',
    })
    expect(isAbortError(domAbort)).toBe(true)
    expect(
      isAbortError(new Error('AbortError: The play() request was interrupted by a new load request.')),
    ).toBe(true)
    expect(
      isAbortError('The play() request was interrupted by a call to pause().'),
    ).toBe(true)
  })

  it('does not treat real media failures as AbortError', () => {
    const notSupported = Object.assign(new Error('The element has no supported sources.'), {
      name: 'NotSupportedError',
    })
    expect(isAbortError(notSupported)).toBe(false)
    expect(isAbortError(new Error('Không phát được từ YouTube'))).toBe(false)
    expect(isAbortError(null)).toBe(false)
  })
})

describe('WebAudioPlayer anti-crackle seek, limiter, CORS & 3-zone PLL regression', () => {
  const g = globalThis as any
  const origAudio = g.Audio
  const origAudioContext = g.AudioContext
  const origDocument = g.document
  const origWindow = g.window
  const origLocation = g.location
  const hadTauri = '__TAURI_INTERNALS__' in g
  const origTauri = g.__TAURI_INTERNALS__

  function installMockDom(opts: { withCompressor?: boolean; origin?: string } = {}) {
    let lastEl: any = null
    const currentTimeWrites: number[] = []

    class InstrumentedAudio extends EventTarget {
      src = ''
      crossOrigin: string | null = null
      preload = 'metadata'
      readyState = 1
      paused = true
      ended = false
      seeking = false
      duration = 240
      volume = 0.8
      playbackRate = 1.0
      preservesPitch = true
      webkitPreservesPitch = true
      error: { code: number } | null = null
      style: Record<string, string> = {}
      private _ct = 0
      get currentTime() {
        return this._ct
      }
      set currentTime(v: number) {
        currentTimeWrites.push(v)
        this._ct = v
      }
      setAttribute = vi.fn()
      removeAttribute = vi.fn((attr: string) => {
        if (attr === 'src') this.src = ''
        if (attr === 'crossorigin') this.crossOrigin = null
      })
      load = vi.fn()
      remove = vi.fn()
      play = vi.fn(async () => {
        this.paused = false
      })
      pause = vi.fn(() => {
        this.paused = true
      })
      constructor() {
        super()
        lastEl = this
      }
    }

    const createdBands: any[] = []
    let createdPreGain: any = null
    let createdCompressor: any = null
    let lastCtx: any = null

    class InstrumentedAudioContext extends EventTarget {
      state: 'running' | 'suspended' | 'interrupted' | 'closed' = 'running'
      currentTime = 0
      destination = { kind: 'destination' }
      resume = vi.fn(async () => {
        this.state = 'running'
      })
      close = vi.fn(async () => {
        this.state = 'closed'
      })
      createMediaElementSource = vi.fn(() => ({ connect: vi.fn(), disconnect: vi.fn() }))
      createGain = vi.fn(() => {
        createdPreGain = {
          gain: { value: 1, setTargetAtTime: vi.fn() },
          connect: vi.fn(),
          disconnect: vi.fn(),
        }
        return createdPreGain
      })
      createBiquadFilter = vi.fn(() => {
        const band = {
          type: 'peaking',
          frequency: { value: 0 },
          Q: { value: 1 },
          gain: { value: 0, setTargetAtTime: vi.fn() },
          connect: vi.fn(),
          disconnect: vi.fn(),
        }
        createdBands.push(band)
        return band
      })
      createDynamicsCompressor = opts.withCompressor
        ? vi.fn(() => {
            createdCompressor = {
              threshold: { value: 0 },
              knee: { value: 0 },
              ratio: { value: 1 },
              attack: { value: 0 },
              release: { value: 0 },
              connect: vi.fn(),
              disconnect: vi.fn(),
            }
            return createdCompressor
          })
        : undefined
      constructor() {
        super()
        if (!opts.withCompressor) {
          delete (this as any).createDynamicsCompressor
        }
        lastCtx = this
      }
    }

    g.Audio = InstrumentedAudio
    g.AudioContext = InstrumentedAudioContext
    g.document = { body: { appendChild: vi.fn() } }
    if (opts.origin) {
      g.location = {
        origin: opts.origin,
        protocol: 'http:',
        href: `${opts.origin}/`,
      }
    }

    return {
      getEl: () => lastEl,
      getCtx: () => lastCtx,
      currentTimeWrites,
      createdBands,
      getPreGain: () => createdPreGain,
      getCompressor: () => createdCompressor,
    }
  }

  beforeEach(() => {
    delete g.__TAURI_INTERNALS__
  })

  afterEach(() => {
    g.Audio = origAudio
    g.AudioContext = origAudioContext
    g.document = origDocument
    g.window = origWindow
    if (origLocation !== undefined) g.location = origLocation
    if (hadTauri) g.__TAURI_INTERNALS__ = origTauri
    else delete g.__TAURI_INTERNALS__
  })

  it('applies pendingSeekSeconds once and never re-seeks backwards across durationchange/loadeddata/canplay/playing', async () => {
    const env = installMockDom()
    const player = new WebAudioPlayer()

    await player.play('yt:Eo-KmOd3i7s', 42.5)
    const el = env.getEl()

    // First loadedmetadata seeks once from 0 -> 42.5
    el.readyState = 1
    el.dispatchEvent(new Event('loadedmetadata'))
    expect(env.currentTimeWrites).toEqual([42.5])

    // Playback progresses forward while readyState is still 1 (network buffering)
    el.currentTime = 45.0 // write #2 from simulated clock advancing
    el.dispatchEvent(new Event('durationchange'))
    el.dispatchEvent(new Event('loadeddata'))
    el.dispatchEvent(new Event('canplay'))
    el.dispatchEvent(new Event('playing'))

    // Must NOT yank currentTime backwards to 42.5 on any of those events!
    expect(env.currentTimeWrites).toEqual([42.5, 45.0])
    expect(el.currentTime).toBe(45.0)

    player.destroy()
  })

  it('live seek() when readyState >= 2 assigns currentTime once without arming pendingSeekSeconds', async () => {
    const env = installMockDom()
    const player = new WebAudioPlayer()

    await player.play('/music/local.mp3', 0)
    const el = env.getEl()
    el.readyState = 4 // HAVE_ENOUGH_DATA
    env.currentTimeWrites.length = 0

    player.seek(90)
    // Simulate Chromium dropping readyState down to 1 immediately when initiating a Range seek
    el.readyState = 1
    el.currentTime = 90.2
    env.currentTimeWrites.length = 0

    el.dispatchEvent(new Event('loadedmetadata'))
    el.dispatchEvent(new Event('loadeddata'))
    el.dispatchEvent(new Event('canplay'))
    el.dispatchEvent(new Event('playing'))

    expect(env.currentTimeWrites).toEqual([])
    player.destroy()
  })

  it('deduplicates #t= media fragment positioning on loadedmetadata without rewriting currentTime', async () => {
    const env = installMockDom()
    const player = new WebAudioPlayer()

    await player.play('/music/fragment.mp3', 30)
    const el = env.getEl()
    // Browser parsed #t=30.000 directly on load
    el.currentTime = 30.05
    env.currentTimeWrites.length = 0

    el.readyState = 4
    el.dispatchEvent(new Event('loadedmetadata'))
    el.dispatchEvent(new Event('canplay'))
    expect(env.currentTimeWrites).toEqual([])

    player.destroy()
  })

  it('routes EQ through a ceiling DynamicsCompressorNode and clamps/ignores invalid gains', async () => {
    const env = installMockDom({ withCompressor: true })
    const player = new WebAudioPlayer()

    await player.play('/music/bass.mp3', 0)
    const lim = env.getCompressor()
    expect(lim).toBeTruthy()
    expect(lim.threshold.value).toBe(-0.6)
    expect(lim.ratio.value).toBe(20.0)

    // Last biquad band must connect into limiter -> destination
    const lastBand = env.createdBands[EQ_FREQUENCIES.length - 1]
    expect(lastBand.connect).toHaveBeenCalledWith(lim)
    expect(lim.connect).toHaveBeenCalledWith(env.getCtx().destination)

    player.setEqBand(0, 24) // over +12 dB must clamp to +12
    player.setEqBand(1, Number.NaN) // NaN must be ignored
    expect(env.createdBands[0].gain.setTargetAtTime).toHaveBeenCalledWith(12, 0, 0.015)
    expect(env.createdBands[1].gain.setTargetAtTime).not.toHaveBeenCalled()
    expect(env.getPreGain().gain.setTargetAtTime).toHaveBeenCalled()

    player.destroy()
  })

  it('sets crossOrigin="anonymous" only when media URL origin differs from page origin', async () => {
    const env = installMockDom({ origin: 'http://localhost:5173' })
    localStorage.setItem('omni_server_url', 'http://192.168.1.188:37711')
    const player = new WebAudioPlayer()

    await player.play('yt:rYEDA3JcQqw', 0)
    expect(env.getEl().crossOrigin).toBe('anonymous')

    localStorage.removeItem('omni_server_url')
    await player.play('/music/local-same-origin.mp3', 0)
    expect(env.getEl().crossOrigin).toBeNull()

    player.destroy()
  })

  it('RoomAudioEngine uses smooth pitch-preserving playbackRate PLL for 0.2s..3.0s drift and cooldown/seeking guard for large jumps', async () => {
    const env = installMockDom()
    const { RoomAudioEngine } = await import('../lib/roomSync.svelte')
    const engine = new RoomAudioEngine()

    const track = {
      id: 'room-yt-1',
      title: 'Bye Bye Bye',
      artist: '*NSYNC',
      duration: 200,
      cover_url: '',
      file_path: 'yt:Eo-KmOd3i7s',
      video_id: 'Eo-KmOd3i7s',
    }
    const resolve = async () => 'yt:Eo-KmOd3i7s'

    await engine.syncPlayback(track, 10.0, true, 80, resolve)
    const el = env.getEl()
    el.readyState = 4
    el.currentTime = 10.0
    env.currentTimeWrites.length = 0

    // Moderate 1.5s drift -> must use smooth playbackRate > 1.0 with ZERO hard seek!
    await engine.syncPlayback(track, 11.5, true, 80, resolve)
    expect(el.playbackRate).toBeGreaterThan(1.0)
    expect(el.playbackRate).toBeLessThanOrEqual(1.05)
    expect(el.preservesPitch).toBe(true)
    expect(env.currentTimeWrites).toEqual([])

    // Back within 0.2s deadband -> playbackRate resets cleanly to 1.0x
    el.currentTime = 11.45
    env.currentTimeWrites.length = 0
    await engine.syncPlayback(track, 11.5, true, 80, resolve)
    expect(el.playbackRate).toBe(1.0)
    expect(env.currentTimeWrites).toEqual([])

    // While element is actively seeking, syncPlayback must skip hard seeks
    el.seeking = true
    el.currentTime = 12.0
    env.currentTimeWrites.length = 0
    await engine.syncPlayback(track, 45.0, true, 80, resolve)
    expect(env.currentTimeWrites).toEqual([])

    // Once seeking finishes and jump is huge (> 6.0s), hard seek executes once
    el.seeking = false
    await engine.syncPlayback(track, 45.0, true, 80, resolve)
    expect(env.currentTimeWrites).toEqual([45.0])

    // Immediate next tick with 4.0s drift inside 5s cooldown uses PLL rate instead of second hard seek
    env.currentTimeWrites.length = 0
    await engine.syncPlayback(track, 49.0, true, 80, resolve)
    expect(env.currentTimeWrites).toEqual([])
    expect(el.playbackRate).toBeGreaterThan(1.0)

    engine.destroy()
  })
})
