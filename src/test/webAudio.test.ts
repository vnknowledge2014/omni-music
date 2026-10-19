/**
 * Tests that the browser playback engine reproduces the Rust engine's signal
 * chain. If these drift, a track sounds different on web than on desktop and
 * "1:1 parity" stops being true.
 */
import { describe, it, expect } from 'vitest'
import { EQ_FREQUENCIES, filterTypeForFrequency, preGainFor, isAbortError } from '../lib/webAudio'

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
