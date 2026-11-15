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
import { durationSeconds } from '../lib/recordingIdentity'

describe('parseDurationSeconds', () => {
  describe('numbers', () => {
    it('parses zero', () => {
      expect(parseDurationSeconds(0)).toBe(0)
    })

    it('parses standard positive integers', () => {
      expect(parseDurationSeconds(60)).toBe(60)
      expect(parseDurationSeconds(162)).toBe(162)
      expect(parseDurationSeconds(3600)).toBe(3600)
      expect(parseDurationSeconds(3723)).toBe(3723)
    })

    it('preserves floating point seconds', () => {
      expect(parseDurationSeconds(290.5)).toBe(290.5)
      expect(parseDurationSeconds(0.5)).toBe(0.5)
    })

    it('accepts upper boundary of 24 hours (86400s)', () => {
      expect(parseDurationSeconds(MAX_PLAUSIBLE_DURATION)).toBe(86400)
    })

    it('rejects values exceeding 24 hours (86400s)', () => {
      expect(parseDurationSeconds(86401)).toBeNull()
      expect(parseDurationSeconds(18446744073709551615 / 44100)).toBeNull()
    })

    it('rejects negative numbers and non-finite values', () => {
      expect(parseDurationSeconds(-1)).toBeNull()
      expect(parseDurationSeconds(-10)).toBeNull()
      expect(parseDurationSeconds(-0.001)).toBeNull()
      expect(parseDurationSeconds(NaN)).toBeNull()
      expect(parseDurationSeconds(Infinity)).toBeNull()
      expect(parseDurationSeconds(-Infinity)).toBeNull()
    })
  })

  describe('numeric strings', () => {
    it('parses numeric string "0"', () => {
      expect(parseDurationSeconds('0')).toBe(0)
    })

    it('parses numeric string "162"', () => {
      expect(parseDurationSeconds('162')).toBe(162)
    })

    it('handles numeric strings with whitespace', () => {
      expect(parseDurationSeconds(' 162 ')).toBe(162)
    })

    it('parses numeric float strings', () => {
      expect(parseDurationSeconds('162.5')).toBe(162.5)
      expect(parseDurationSeconds(' 162.5 ')).toBe(162.5)
    })

    it('rejects negative numeric strings', () => {
      expect(parseDurationSeconds('-5')).toBeNull()
      expect(parseDurationSeconds(' -162 ')).toBeNull()
    })

    it('rejects numeric strings exceeding 24h', () => {
      expect(parseDurationSeconds('86401')).toBeNull()
    })

    it('rejects non-decimal representations', () => {
      expect(parseDurationSeconds('1e3')).toBeNull()
      expect(parseDurationSeconds('0x10')).toBeNull()
    })

    it('rejects empty or whitespace strings', () => {
      expect(parseDurationSeconds('')).toBeNull()
      expect(parseDurationSeconds('   ')).toBeNull()
    })

    it('rejects non-numeric words', () => {
      expect(parseDurationSeconds('abc')).toBeNull()
      expect(parseDurationSeconds('song-1')).toBeNull()
    })
  })

  describe('"m:ss" format', () => {
    it('parses "0:00"', () => {
      expect(parseDurationSeconds('0:00')).toBe(0)
    })

    it('parses "0:05"', () => {
      expect(parseDurationSeconds('0:05')).toBe(5)
    })

    it('parses "1:00"', () => {
      expect(parseDurationSeconds('1:00')).toBe(60)
    })

    it('parses "2:42"', () => {
      expect(parseDurationSeconds('2:42')).toBe(162)
    })

    it('parses "02:42" with leading zeros', () => {
      expect(parseDurationSeconds('02:42')).toBe(162)
    })

    it('parses "3:15"', () => {
      expect(parseDurationSeconds('3:15')).toBe(195)
    })

    it('parses minutes >= 60 such as "60:00" and "62:03"', () => {
      expect(parseDurationSeconds('60:00')).toBe(3600)
      expect(parseDurationSeconds('62:03')).toBe(3723)
    })

    it('parses "1440:00" (exactly 24h)', () => {
      expect(parseDurationSeconds('1440:00')).toBe(86400)
    })

    it('rejects "1440:01" (>24h)', () => {
      expect(parseDurationSeconds('1440:01')).toBeNull()
    })

    it('handles whitespace around "m:ss"', () => {
      expect(parseDurationSeconds('  2:42  ')).toBe(162)
    })

    it('parses fractional seconds in "m:ss"', () => {
      expect(parseDurationSeconds('2:42.5')).toBe(162.5)
    })

    it('rejects seconds >= 60 in "m:ss"', () => {
      expect(parseDurationSeconds('3:60')).toBeNull()
      expect(parseDurationSeconds('3:99')).toBeNull()
    })

    it('rejects malformed colons', () => {
      expect(parseDurationSeconds(':30')).toBeNull()
      expect(parseDurationSeconds('30:')).toBeNull()
      expect(parseDurationSeconds('1::00')).toBeNull()
    })
  })

  describe('"h:mm:ss" format', () => {
    it('parses "0:00:00"', () => {
      expect(parseDurationSeconds('0:00:00')).toBe(0)
    })

    it('parses "1:00:00" (1 hour)', () => {
      expect(parseDurationSeconds('1:00:00')).toBe(3600)
    })

    it('parses "1:02:03"', () => {
      expect(parseDurationSeconds('1:02:03')).toBe(3723)
    })

    it('parses "01:02:03" with leading zero on hours', () => {
      expect(parseDurationSeconds('01:02:03')).toBe(3723)
    })

    it('parses "24:00:00" (exactly 24h)', () => {
      expect(parseDurationSeconds('24:00:00')).toBe(86400)
    })

    it('rejects "24:00:01" (>24h)', () => {
      expect(parseDurationSeconds('24:00:01')).toBeNull()
    })

    it('rejects minutes >= 60 in "h:mm:ss"', () => {
      expect(parseDurationSeconds('1:60:00')).toBeNull()
    })

    it('rejects seconds >= 60 in "h:mm:ss"', () => {
      expect(parseDurationSeconds('1:00:60')).toBeNull()
    })

    it('rejects more than 3 parts (e.g. 4 colons)', () => {
      expect(parseDurationSeconds('1:02:03:04')).toBeNull()
    })
  })

  describe('nullish, primitives, and objects', () => {
    it('returns null for null and undefined', () => {
      expect(parseDurationSeconds(null)).toBeNull()
      expect(parseDurationSeconds(undefined)).toBeNull()
    })

    it('returns null for booleans', () => {
      expect(parseDurationSeconds(true)).toBeNull()
      expect(parseDurationSeconds(false)).toBeNull()
    })

    it('returns null for objects and arrays', () => {
      expect(parseDurationSeconds({})).toBeNull()
      expect(parseDurationSeconds([])).toBeNull()
      expect(parseDurationSeconds([162])).toBeNull()
    })
  })
})

describe('formatDuration', () => {
  it('formats zero seconds', () => {
    expect(formatDuration(0)).toBe('0:00')
  })

  it('formats 1 minute', () => {
    expect(formatDuration(60)).toBe('1:00')
  })

  it('formats seconds with leading zero', () => {
    expect(formatDuration(65)).toBe('1:05')
  })

  it('formats multi-minute duration', () => {
    expect(formatDuration(195)).toBe('3:15')
  })

  it('formats 1 hour as "60:00" (preserving total minutes contract)', () => {
    expect(formatDuration(3600)).toBe('60:00')
  })

  it('formats >1 hour tracks as total minutes', () => {
    expect(formatDuration(3723)).toBe('62:03')
  })

  it('truncates fractional seconds', () => {
    expect(formatDuration(65.7)).toBe('1:05')
  })

  it('returns "0:00" for negative numbers, NaN, and Infinity', () => {
    expect(formatDuration(-10)).toBe('0:00')
    expect(formatDuration(NaN)).toBe('0:00')
    expect(formatDuration(Infinity)).toBe('0:00')
  })

  it('roundtrips with parseDurationSeconds', () => {
    for (const secs of [0, 30, 65, 195, 3600, 3723, 86400]) {
      expect(parseDurationSeconds(formatDuration(secs))).toBe(secs)
    }
  })
})

describe('plausibleDuration', () => {
  it('accepts valid durations', () => {
    expect(plausibleDuration(162)).toBe(162)
    expect(plausibleDuration(290.5)).toBe(290.5)
    expect(plausibleDuration(86400)).toBe(86400)
  })

  it('returns 0 for zero, negative, out of bounds, and non-numbers', () => {
    expect(plausibleDuration(0)).toBe(0)
    expect(plausibleDuration(-1)).toBe(0)
    expect(plausibleDuration(86401)).toBe(0)
    expect(plausibleDuration(NaN)).toBe(0)
    expect(plausibleDuration(Infinity)).toBe(0)
    expect(plausibleDuration('162')).toBe(0)
    expect(plausibleDuration(null)).toBe(0)
    expect(plausibleDuration(undefined)).toBe(0)
  })
})

describe('normalizeTrack', () => {
  it('normalizes numeric duration 162 to string "2:42"', () => {
    const track = normalizeTrack({
      id: 'track-1',
      title: 'Kings & Queens',
      artist: 'Ava Max',
      album: 'Heaven & Hell',
      duration: 162,
    })
    expect(track.duration).toBe('2:42')
    expect(typeof track.duration).toBe('string')
  })

  it('normalizes numeric string duration "162" to string "2:42"', () => {
    const track = normalizeTrack({
      id: 'track-2',
      title: 'Kings & Queens',
      artist: 'Ava Max',
      album: 'Heaven & Hell',
      duration: '162',
    })
    expect(track.duration).toBe('2:42')
  })

  it('normalizes "h:mm:ss" duration "1:02:03" to string "62:03"', () => {
    const track = normalizeTrack({
      id: 'track-3',
      title: 'Long Mix',
      duration: '1:02:03',
    })
    expect(track.duration).toBe('62:03')
  })

  it('uses fallback duration when track duration is missing or 0', () => {
    const track = normalizeTrack(
      { id: 'track-4', title: 'Fallback Test', duration: '0:00' },
      162,
    )
    expect(track.duration).toBe('2:42')
  })

  it('uses duration_seconds when duration is missing', () => {
    const track = normalizeTrack({
      id: 'track-5',
      title: 'Snapshot Test',
      duration_seconds: 195,
    })
    expect(track.duration).toBe('3:15')
  })

  it('guarantees title, artist, album are strings (never undefined or null)', () => {
    const track = normalizeTrack({
      id: 'track-6',
      title: null,
      artist: undefined,
      album: null,
    })
    expect(track.title).toBe('')
    expect(track.artist).toBe('')
    expect(track.album).toBe('')

    // Safe for string operations
    expect(() => track.title.toLowerCase()).not.toThrow()
    expect(() => track.artist.toLowerCase()).not.toThrow()
    expect(() => track.album.toLowerCase()).not.toThrow()
    expect(() => track.title.localeCompare('other')).not.toThrow()
  })

  it('normalizes camelCase aliases (filePath, coverUrl, isFavorite, playCount, videoId)', () => {
    const track = normalizeTrack({
      id: 123,
      filePath: '/music/song.mp3',
      coverUrl: 'http://example.com/cover.jpg',
      isFavorite: true,
      playCount: 15,
      videoId: 'vid123',
    })
    expect(track.id).toBe('123')
    expect(track.file_path).toBe('/music/song.mp3')
    expect(track.rawCoverUrl).toBe('http://example.com/cover.jpg')
    expect(track.is_favorite).toBe(true)
    expect(track.play_count).toBe(15)
    expect(track.video_id).toBe('vid123')
    expect(track.source_type).toBe('stream')
  })

  it('handles non-object and nullish raw inputs gracefully', () => {
    const empty1 = normalizeTrack(null)
    expect(empty1.id).toBe('')
    expect(empty1.duration).toBe('0:00')

    const empty2 = normalizeTrack(undefined)
    expect(empty2.duration).toBe('0:00')

    const empty3 = normalizeTrack('invalid')
    expect(empty3.duration).toBe('0:00')
  })
})

describe('End-to-end Wave 1 Integration', () => {
  it('fromWireTrack heals numeric duration from wire snapshot', () => {
    const wireTrack = {
      id: 'wire-1',
      title: 'Kings & Queens',
      artist: 'Ava Max',
      duration: 162,
      cover: 'asset://localhost/covers/ava.jpg',
    }
    const resolved = fromWireTrack(wireTrack, (c) => c ? `http://local/${c}` : undefined)
    expect(resolved).not.toBeNull()
    expect(resolved?.duration).toBe('2:42')
    expect(typeof resolved?.duration).toBe('string')
    expect(resolved?.title).toBe('Kings & Queens')
  })

  it('mapRustTrack maps raw Rust track with numeric duration to "m:ss"', () => {
    const rustTrack = {
      id: 'rust-1',
      title: 'Song',
      artist: 'Artist',
      album: 'Album',
      duration: 162,
      file_path: '/path/song.mp3',
    }
    const mapped = mapRustTrack(rustTrack)
    expect(mapped.duration).toBe('2:42')
    expect(mapped.source_type).toBe('file')
  })

  it('durationSeconds from recordingIdentity handles numeric string durations', () => {
    expect(durationSeconds({ id: 'x', duration: '162' })).toBe(162)
    expect(durationSeconds({ id: 'x', duration: '1:02:03' })).toBe(3723)
    expect(durationSeconds({ id: 'x', duration: 162 })).toBe(162)
    expect(durationSeconds({ id: 'x', duration: 'abc' })).toBe(0)
    expect(durationSeconds({ id: 'x', duration: null as any })).toBe(0)
  })

  it('audio.svelte.ts parseDurationString delegates and preserves backward compatibility', () => {
    expect(parseDurationString('2:42')).toBe(162)
    expect(parseDurationString('60:00')).toBe(3600)
    expect(parseDurationString(162)).toBe(162)
    expect(parseDurationString('42')).toBe(0)
    expect(parseDurationString('1:2:3')).toBe(0)
    expect(parseDurationString(null)).toBe(0)
  })
})
