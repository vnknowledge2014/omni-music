import { describe, it, expect } from 'vitest'
import {
  parseDurationSeconds,
  formatDuration,
  plausibleDuration,
  normalizeTrack,
  MAX_PLAUSIBLE_DURATION,
  type Track,
} from '../lib/trackNormalize'
import { fromWireTrack } from '../lib/deviceSync'
import { parseDurationString, mapRustTrack } from '../lib/audio.svelte'
import { durationSeconds, normalizeText } from '../lib/recordingIdentity'

describe('Challenger M1-1: Adversarial Stress Test Suite', () => {
  describe('1. parseDurationSeconds — Extreme Numbers & Sentinels', () => {
    it('handles exact boundaries: 0 and 86400 (MAX_PLAUSIBLE_DURATION)', () => {
      expect(parseDurationSeconds(0)).toBe(0)
      expect(parseDurationSeconds(86400)).toBe(86400)
    })

    it('rejects numbers strictly greater than 86400', () => {
      expect(parseDurationSeconds(86400.0001)).toBeNull()
      expect(parseDurationSeconds(86401)).toBeNull()
      expect(parseDurationSeconds(100000)).toBeNull()
      expect(parseDurationSeconds(18446744073709551615 / 44100)).toBeNull()
      expect(parseDurationSeconds(Number.MAX_SAFE_INTEGER)).toBeNull()
      expect(parseDurationSeconds(Number.MAX_VALUE)).toBeNull()
    })

    it('rejects negative numbers and non-finites', () => {
      expect(parseDurationSeconds(-0.00001)).toBeNull()
      expect(parseDurationSeconds(-1)).toBeNull()
      expect(parseDurationSeconds(-100)).toBeNull()
      expect(parseDurationSeconds(-86400)).toBeNull()
      expect(parseDurationSeconds(NaN)).toBeNull()
      expect(parseDurationSeconds(Infinity)).toBeNull()
      expect(parseDurationSeconds(-Infinity)).toBeNull()
    })

    it('handles negative zero (-0)', () => {
      const res = parseDurationSeconds(-0)
      expect(res === 0).toBe(true)
      expect(Math.abs(res!)).toBe(0)
    })

    it('preserves valid tiny and floating point seconds', () => {
      expect(parseDurationSeconds(0.001)).toBe(0.001)
      expect(parseDurationSeconds(0.5)).toBe(0.5)
      expect(parseDurationSeconds(162.75)).toBe(162.75)
    })
  })

  describe('2. parseDurationSeconds — Exotic, Malformed & Hostile Strings', () => {
    it('rejects malformed colon combinations', () => {
      expect(parseDurationSeconds(':::')).toBeNull()
      expect(parseDurationSeconds('::')).toBeNull()
      expect(parseDurationSeconds(':')).toBeNull()
      expect(parseDurationSeconds(':30')).toBeNull()
      expect(parseDurationSeconds('30:')).toBeNull()
      expect(parseDurationSeconds('1::00')).toBeNull()
      expect(parseDurationSeconds('1:2:3:4')).toBeNull()
      expect(parseDurationSeconds(':1:2:')).toBeNull()
    })

    it('rejects minute or second overflows in "m:ss" and "h:mm:ss"', () => {
      expect(parseDurationSeconds('1:60')).toBeNull()
      expect(parseDurationSeconds('0:60')).toBeNull()
      expect(parseDurationSeconds('1:99')).toBeNull()
      expect(parseDurationSeconds('1:00:60')).toBeNull()
      expect(parseDurationSeconds('1:60:00')).toBeNull()
      expect(parseDurationSeconds('9999:99:99')).toBeNull()
    })

    it('verifies exact boundary strings', () => {
      // 24 hours: 1440 minutes or 24:00:00
      expect(parseDurationSeconds('1440:00')).toBe(86400)
      expect(parseDurationSeconds('1440:01')).toBeNull()
      expect(parseDurationSeconds('24:00:00')).toBe(86400)
      expect(parseDurationSeconds('24:00:01')).toBeNull()
      expect(parseDurationSeconds('86400')).toBe(86400)
      expect(parseDurationSeconds('86401')).toBeNull()
    })

    it('parses zero variants safely', () => {
      expect(parseDurationSeconds('0')).toBe(0)
      expect(parseDurationSeconds('00')).toBe(0)
      expect(parseDurationSeconds('0:00')).toBe(0)
      expect(parseDurationSeconds('00:00')).toBe(0)
      expect(parseDurationSeconds('0:00.000')).toBe(0)
      expect(parseDurationSeconds('00:00:00')).toBe(0)
      expect(parseDurationSeconds('00:00:00.000')).toBe(0)
    })

    it('handles outer whitespace, tabs, and newlines', () => {
      expect(parseDurationSeconds(' 2:42 \t\n')).toBe(162)
      expect(parseDurationSeconds('\t\r\n 162 \n')).toBe(162)
      expect(parseDurationSeconds('  0:05  ')).toBe(5)
      expect(parseDurationSeconds('   ')).toBeNull()
      expect(parseDurationSeconds('\t\n\r')).toBeNull()
    })

    it('rejects internal whitespace within numbers and colons', () => {
      expect(parseDurationSeconds('1 : 20')).toBeNull()
      expect(parseDurationSeconds('1: 20')).toBeNull()
      expect(parseDurationSeconds('1 :20')).toBeNull()
      expect(parseDurationSeconds('1:02: 03')).toBeNull()
      expect(parseDurationSeconds('1 6 2')).toBeNull()
    })

    it('parses fractional seconds in "m:ss" and "h:mm:ss"', () => {
      expect(parseDurationSeconds('2:42.5')).toBe(162.5)
      expect(parseDurationSeconds('1:02:03.75')).toBe(3723.75)
    })

    it('rejects negative numeric strings and negative parts', () => {
      expect(parseDurationSeconds('-100')).toBeNull()
      expect(parseDurationSeconds('-1:00')).toBeNull()
      expect(parseDurationSeconds('1:-30')).toBeNull()
      expect(parseDurationSeconds('-0:30')).toBeNull()
      expect(parseDurationSeconds('-1:00:00')).toBeNull()
    })

    it('rejects explicit plus sign and non-decimal numbers', () => {
      expect(parseDurationSeconds('+100')).toBeNull()
      expect(parseDurationSeconds('+1:00')).toBeNull()
      expect(parseDurationSeconds('1e5')).toBeNull()
      expect(parseDurationSeconds('1e-2')).toBeNull()
      expect(parseDurationSeconds('0x10')).toBeNull()
      expect(parseDurationSeconds('0b10')).toBeNull()
      expect(parseDurationSeconds('0o10')).toBeNull()
    })

    it('rejects text literals, unicode digits, and prototype words', () => {
      expect(parseDurationSeconds('Infinity')).toBeNull()
      expect(parseDurationSeconds('-Infinity')).toBeNull()
      expect(parseDurationSeconds('NaN')).toBeNull()
      expect(parseDurationSeconds('undefined')).toBeNull()
      expect(parseDurationSeconds('null')).toBeNull()
      expect(parseDurationSeconds('true')).toBeNull()
      expect(parseDurationSeconds('false')).toBeNull()
      expect(parseDurationSeconds('__proto__')).toBeNull()
      expect(parseDurationSeconds('constructor')).toBeNull()
      expect(parseDurationSeconds('toString')).toBeNull()
      expect(parseDurationSeconds('１:２０')).toBeNull()
      expect(parseDurationSeconds('١:٢٠')).toBeNull()
      expect(parseDurationSeconds('\0')).toBeNull()
      expect(parseDurationSeconds('2:42\0')).toBeNull()
      expect(parseDurationSeconds('<script>alert(1)</script>')).toBeNull()
    })
  })

  describe('3. parseDurationSeconds — Untyped Payloads & Injection Vectors', () => {
    it('returns null for booleans', () => {
      expect(parseDurationSeconds(true)).toBeNull()
      expect(parseDurationSeconds(false)).toBeNull()
    })

    it('returns null for symbols', () => {
      expect(parseDurationSeconds(Symbol('162'))).toBeNull()
      expect(parseDurationSeconds(Symbol())).toBeNull()
    })

    it('returns null for functions', () => {
      expect(parseDurationSeconds(() => 162)).toBeNull()
      expect(parseDurationSeconds(function () { return 162 })).toBeNull()
    })

    it('returns null for BigInt', () => {
      expect(parseDurationSeconds(BigInt(162))).toBeNull()
      expect(parseDurationSeconds(162n)).toBeNull()
    })

    it('returns null for arrays', () => {
      expect(parseDurationSeconds([])).toBeNull()
      expect(parseDurationSeconds([162])).toBeNull()
      expect(parseDurationSeconds(['2:42'])).toBeNull()
      expect(parseDurationSeconds([[162]])).toBeNull()
    })

    it('returns null for plain and exotic objects', () => {
      expect(parseDurationSeconds({})).toBeNull()
      expect(parseDurationSeconds({ duration: 162 })).toBeNull()
      expect(parseDurationSeconds({ toString: () => '2:42' })).toBeNull()
      expect(parseDurationSeconds({ valueOf: () => 162 })).toBeNull()
      expect(parseDurationSeconds(Object.create(null))).toBeNull()
      expect(parseDurationSeconds({ a: { b: { c: 162 } } })).toBeNull()
    })

    it('handles prototype pollution vectors without leaking', () => {
      const payload = JSON.parse('{"__proto__": {"polluted": true}}')
      expect(parseDurationSeconds(payload)).toBeNull()
      expect((Object.prototype as any).polluted).toBeUndefined()
    })
  })

  describe('4. formatDuration — Edge Cases & Coercion Resistance', () => {
    it('formats standard milestones', () => {
      expect(formatDuration(0)).toBe('0:00')
      expect(formatDuration(59)).toBe('0:59')
      expect(formatDuration(60)).toBe('1:00')
      expect(formatDuration(3599)).toBe('59:59')
      expect(formatDuration(3600)).toBe('60:00')
      expect(formatDuration(3723)).toBe('62:03')
      expect(formatDuration(86400)).toBe('1440:00')
    })

    it('floors fractional seconds', () => {
      expect(formatDuration(65.1)).toBe('1:05')
      expect(formatDuration(65.9)).toBe('1:05')
      expect(formatDuration(0.9)).toBe('0:00')
    })

    it('returns "0:00" for negative numbers, NaN, and non-finites', () => {
      expect(formatDuration(-0.0001)).toBe('0:00')
      expect(formatDuration(-1)).toBe('0:00')
      expect(formatDuration(-100)).toBe('0:00')
      expect(formatDuration(NaN)).toBe('0:00')
      expect(formatDuration(Infinity)).toBe('0:00')
      expect(formatDuration(-Infinity)).toBe('0:00')
    })

    it('returns "0:00" for invalid typed inputs without throwing', () => {
      expect(formatDuration(null as any)).toBe('0:00')
      expect(formatDuration(undefined as any)).toBe('0:00')
      expect(formatDuration('162' as any)).toBe('0:00')
      expect(formatDuration({} as any)).toBe('0:00')
      expect(formatDuration([] as any)).toBe('0:00')
    })
  })

  describe('5. normalizeTrack — Stress & Boundary Testing', () => {
    it('handles non-object inputs safely by returning safe default track', () => {
      const primitives = [null, undefined, '', 0, false, true, NaN, Symbol(), () => {}]
      for (const p of primitives) {
        const res = normalizeTrack(p)
        expect(res).toBeDefined()
        expect(res.id).toBe('')
        expect(res.title).toBe('')
        expect(res.artist).toBe('')
        expect(res.album).toBe('')
        expect(res.duration).toBe('0:00')
        expect(res.source_type).toBe('file')
        expect(res.is_favorite).toBe(false)
        expect(res.play_count).toBe(0)
      }
    })

    it('handles an object where all properties are undefined or null', () => {
      const emptyTrack = normalizeTrack({
        id: null,
        title: undefined,
        artist: null,
        album: undefined,
        duration: null,
        cover: null,
        file_path: undefined,
        video_id: null,
        is_favorite: null,
        play_count: undefined,
      })

      expect(emptyTrack.id).toBe('')
      expect(emptyTrack.title).toBe('')
      expect(emptyTrack.artist).toBe('')
      expect(emptyTrack.album).toBe('')
      expect(emptyTrack.duration).toBe('0:00')
      expect(emptyTrack.is_favorite).toBe(false)
      expect(emptyTrack.play_count).toBe(0)
      expect(emptyTrack.source_type).toBe('file')

      // String methods must NEVER throw on normalized track fields
      expect(() => emptyTrack.title.toLowerCase()).not.toThrow()
      expect(() => emptyTrack.artist.toLowerCase()).not.toThrow()
      expect(() => emptyTrack.album.toLowerCase()).not.toThrow()
      expect(() => emptyTrack.duration.split(':')).not.toThrow()
      expect(() => emptyTrack.title.localeCompare('test')).not.toThrow()
    })

    it('normalizes numeric durations from wire and storage', () => {
      expect(normalizeTrack({ duration: 162 }).duration).toBe('2:42')
      expect(normalizeTrack({ duration: 0 }).duration).toBe('0:00')
      expect(normalizeTrack({ duration: 3723 }).duration).toBe('62:03')
      expect(normalizeTrack({ duration: 86400 }).duration).toBe('1440:00')
    })

    it('normalizes numeric string durations', () => {
      expect(normalizeTrack({ duration: '162' }).duration).toBe('2:42')
      expect(normalizeTrack({ duration: ' 162.5 ' }).duration).toBe('2:42')
    })

    it('normalizes formatted string durations', () => {
      expect(normalizeTrack({ duration: '2:42' }).duration).toBe('2:42')
      expect(normalizeTrack({ duration: '1:02:03' }).duration).toBe('62:03')
      expect(normalizeTrack({ duration: '60:00' }).duration).toBe('60:00')
    })

    it('handles out of bounds or negative durations by falling back to "0:00"', () => {
      expect(normalizeTrack({ duration: -10 }).duration).toBe('0:00')
      expect(normalizeTrack({ duration: 18446744073709551615 / 44100 }).duration).toBe('0:00')
      expect(normalizeTrack({ duration: NaN }).duration).toBe('0:00')
      expect(normalizeTrack({ duration: Infinity }).duration).toBe('0:00')
    })

    it('handles fallback duration when duration is 0 or missing', () => {
      const t1 = normalizeTrack({ duration: '0:00' }, 162)
      expect(t1.duration).toBe('2:42')

      const t2 = normalizeTrack({ duration: null }, '1:02:03' as any)
      expect(t2.duration).toBe('62:03')
    })

    it('uses duration_seconds when duration is 0 or missing', () => {
      const t = normalizeTrack({ duration_seconds: 195 })
      expect(t.duration).toBe('3:15')
    })

    it('converts non-string titles, artists, albums into strings', () => {
      const t = normalizeTrack({
        title: 12345,
        artist: true,
        album: 99.9,
      })
      expect(t.title).toBe('12345')
      expect(t.artist).toBe('true')
      expect(t.album).toBe('99.9')
      expect(() => t.title.toLowerCase()).not.toThrow()
    })

    it('handles objects with non-enumerable properties', () => {
      const obj = {}
      Object.defineProperty(obj, 'title', { value: 'Secret Title', enumerable: false })
      Object.defineProperty(obj, 'duration', { value: 162, enumerable: false })

      const res = normalizeTrack(obj)
      expect(res.title).toBe('Secret Title')
      expect(res.duration).toBe('2:42')
    })

    it('handles objects with circular references without stack overflow', () => {
      const circular: any = { title: 'Loop', duration: 162 }
      circular.self = circular

      const res = normalizeTrack(circular)
      expect(res.title).toBe('Loop')
      expect(res.duration).toBe('2:42')
      expect((res as any).self).toBe(circular)
    })

    it('safely determines source_type for stream vs file', () => {
      expect(normalizeTrack({ video_id: 'vid-1' }).source_type).toBe('stream')
      expect(normalizeTrack({ videoId: 'vid-2' }).source_type).toBe('stream')
      expect(normalizeTrack({ file_path: 'yt:abc12345678' }).source_type).toBe('stream')
      expect(normalizeTrack({ filePath: 'yt:abc12345678' }).source_type).toBe('stream')
      expect(normalizeTrack({ file_path: '/music/song.mp3' }).source_type).toBe('file')
      expect(normalizeTrack({ source_type: 'stream' }).source_type).toBe('stream')
    })
  })

  describe('6. LyricsView Simulation: Immunity to TypeError: e.split is not a function', () => {
    // Exact simulation of LyricsView.svelte duration handling and fetch payload creation
    function simulateLyricsViewDurationResolution(track: any): number | null {
      // In LyricsView.svelte line 127:
      // const parsedSecs = parseDurationSeconds(audioState.currentTrack?.duration);
      return parseDurationSeconds(track?.duration)
    }

    it('resolves numeric duration 162 to 162 without calling .split()', () => {
      const track = { id: 'k-q', title: 'Kings & Queens', duration: 162 }
      expect(() => {
        const secs = simulateLyricsViewDurationResolution(track)
        expect(secs).toBe(162)
      }).not.toThrow()
    })

    it('resolves string duration "2:42" to 162', () => {
      const track = { id: 'k-q', title: 'Kings & Queens', duration: '2:42' }
      expect(simulateLyricsViewDurationResolution(track)).toBe(162)
    })

    it('resolves numeric string "162" to 162', () => {
      const track = { id: 'k-q', title: 'Kings & Queens', duration: '162' }
      expect(simulateLyricsViewDurationResolution(track)).toBe(162)
    })

    it('resolves missing or null duration to null without throwing', () => {
      expect(simulateLyricsViewDurationResolution(null)).toBeNull()
      expect(simulateLyricsViewDurationResolution(undefined)).toBeNull()
      expect(simulateLyricsViewDurationResolution({})).toBeNull()
      expect(simulateLyricsViewDurationResolution({ duration: null })).toBeNull()
      expect(simulateLyricsViewDurationResolution({ duration: undefined })).toBeNull()
    })

    it('resolves exotic durations (e.g. :::, NaN, -10) to null without throwing', () => {
      expect(simulateLyricsViewDurationResolution({ duration: ':::' })).toBeNull()
      expect(simulateLyricsViewDurationResolution({ duration: NaN })).toBeNull()
      expect(simulateLyricsViewDurationResolution({ duration: -10 })).toBeNull()
      expect(simulateLyricsViewDurationResolution({ duration: 86401 })).toBeNull()
    })
  })

  describe('7. recordingIdentity — durationSeconds & normalizeText', () => {
    it('durationSeconds returns numeric seconds or 0 for invalid inputs', () => {
      expect(durationSeconds({ id: '1', duration: 162 })).toBe(162)
      expect(durationSeconds({ id: '2', duration: '162' })).toBe(162)
      expect(durationSeconds({ id: '3', duration: '2:42' })).toBe(162)
      expect(durationSeconds({ id: '4', duration: '1:02:03' })).toBe(3723)
      expect(durationSeconds({ id: '5', duration: null as any })).toBe(0)
      expect(durationSeconds({ id: '6', duration: undefined })).toBe(0)
      expect(durationSeconds({ id: '7', duration: 'invalid' })).toBe(0)
      expect(durationSeconds({ id: '8', duration: -10 })).toBe(0)
      expect(durationSeconds({ id: '9', duration: NaN })).toBe(0)
      expect(durationSeconds({ id: '10', duration: Infinity })).toBe(0)
      expect(durationSeconds(null as any)).toBe(0)
      expect(durationSeconds(undefined as any)).toBe(0)
    })

    it('normalizeText strips diacritics and handles non-strings gracefully', () => {
      expect(normalizeText('Tiếng Việt')).toBe('tieng viet')
      expect(normalizeText('Nắng Ấm Xa Dần')).toBe('nang am xa dan')
      expect(normalizeText('Kings & Queens')).toBe('kings queens')
      expect(normalizeText(null)).toBe('')
      expect(normalizeText(undefined)).toBe('')
      expect(normalizeText(123 as any)).toBe('')
      expect(normalizeText({} as any)).toBe('')
    })
  })

  describe('8. Random Fuzzing / Property-Based Invariant Verification (1,000 cases)', () => {
    it('never throws on 1,000 randomized arbitrary inputs', () => {
      const randomPayloads: any[] = [
        null,
        undefined,
        0,
        -0,
        1,
        -1,
        NaN,
        Infinity,
        -Infinity,
        '',
        ' ',
        ':',
        '::',
        ':::',
        '1:2:3:4:5',
        '0:00',
        '99:99',
        '99999:99',
        true,
        false,
        {},
        [],
        [1, 2, 3],
        { toString: () => '162' },
        { valueOf: () => 162 },
      ]

      // Generate 1,000 fuzz test inputs
      for (let i = 0; i < 1000; i++) {
        let fuzzInput: any

        const mode = i % 5
        if (mode === 0) {
          // Random numbers (including negatives, huge, floats)
          fuzzInput = (Math.random() - 0.5) * 200000
        } else if (mode === 1) {
          // Random strings
          const chars = '0123456789:.-+abc \t\n'
          let s = ''
          const len = Math.floor(Math.random() * 15)
          for (let j = 0; j < len; j++) {
            s += chars[Math.floor(Math.random() * chars.length)]
          }
          fuzzInput = s
        } else if (mode === 2) {
          // Random objects
          fuzzInput = {
            id: i,
            title: Math.random() > 0.5 ? 'Song ' + i : null,
            artist: Math.random() > 0.5 ? 'Artist ' + i : undefined,
            duration: Math.random() > 0.5 ? Math.floor(Math.random() * 500) : `${i}:${i % 60}`,
          }
        } else if (mode === 3) {
          // One of pre-crafted exotic payloads
          fuzzInput = randomPayloads[i % randomPayloads.length]
        } else {
          // Arrays or functions
          fuzzInput = i % 2 === 0 ? [i, 'str'] : () => i
        }

        // INVARIANT 1: parseDurationSeconds never throws
        let parsed: number | null = null
        expect(() => {
          parsed = parseDurationSeconds(fuzzInput)
        }).not.toThrow()

        if (parsed !== null) {
          expect(typeof parsed).toBe('number')
          expect(Number.isFinite(parsed)).toBe(true)
          expect(parsed).toBeGreaterThanOrEqual(0)
          expect(parsed).toBeLessThanOrEqual(MAX_PLAUSIBLE_DURATION)
        }

        // INVARIANT 2: formatDuration never throws
        expect(() => {
          const formatted = formatDuration(fuzzInput)
          expect(typeof formatted).toBe('string')
          expect(formatted).toMatch(/^\d+:\d{2}$/)
        }).not.toThrow()

        // INVARIANT 3: plausibleDuration never throws
        expect(() => {
          const plausible = plausibleDuration(fuzzInput)
          expect(typeof plausible).toBe('number')
          expect(plausible >= 0 && plausible <= MAX_PLAUSIBLE_DURATION).toBe(true)
        }).not.toThrow()

        // INVARIANT 4: normalizeTrack never throws and always produces valid Track
        expect(() => {
          const normalized = normalizeTrack(fuzzInput)
          expect(typeof normalized.title).toBe('string')
          expect(typeof normalized.artist).toBe('string')
          expect(typeof normalized.album).toBe('string')
          expect(typeof normalized.duration).toBe('string')
          expect(typeof normalized.is_favorite).toBe('boolean')
          expect(typeof normalized.play_count).toBe('number')
          // String ops must be safe
          normalized.title.toLowerCase()
          normalized.artist.toLowerCase()
          normalized.album.toLowerCase()
        }).not.toThrow()
      }
    })
  })
})
