/**
 * Tests for pure utility functions exported from audio.svelte.ts.
 *
 * These functions have no Tauri or Svelte runtime dependencies and can be
 * tested in a plain Node environment.
 */
import { describe, it, expect } from 'vitest'
import { formatDuration, parseDurationString, plausibleDuration, resolveCoverUrl, mapRustTrack } from '../lib/audio.svelte'

// ── formatDuration ────────────────────────────────────────────────────

describe('formatDuration', () => {
  it('formats 0 seconds', () => {
    expect(formatDuration(0)).toBe('0:00')
  })

  it('formats exactly 1 minute', () => {
    expect(formatDuration(60)).toBe('1:00')
  })

  it('formats seconds with leading zero', () => {
    expect(formatDuration(65)).toBe('1:05')
  })

  it('formats multi-minute duration', () => {
    expect(formatDuration(195)).toBe('3:15')
  })

  it('formats hour-length tracks', () => {
    expect(formatDuration(3600)).toBe('60:00')
  })

  it('truncates fractional seconds', () => {
    expect(formatDuration(65.7)).toBe('1:05')
  })

  it('returns 0:00 for negative', () => {
    expect(formatDuration(-10)).toBe('0:00')
  })

  it('returns 0:00 for NaN', () => {
    expect(formatDuration(NaN)).toBe('0:00')
  })

  it('returns 0:00 for Infinity', () => {
    expect(formatDuration(Infinity)).toBe('0:00')
  })
})

// ── parseDurationString ───────────────────────────────────────────────

describe('parseDurationString', () => {
  it('parses "0:00"', () => {
    expect(parseDurationString('0:00')).toBe(0)
  })

  it('parses "1:05"', () => {
    expect(parseDurationString('1:05')).toBe(65)
  })

  it('parses "3:15"', () => {
    expect(parseDurationString('3:15')).toBe(195)
  })

  it('parses "60:00" (1 hour)', () => {
    expect(parseDurationString('60:00')).toBe(3600)
  })

  it('returns 0 for empty string', () => {
    expect(parseDurationString('')).toBe(0)
  })

  it('returns 0 for garbage input', () => {
    expect(parseDurationString('abc')).toBe(0)
  })

  it('returns 0 for single number', () => {
    expect(parseDurationString('42')).toBe(0)
  })

  it('returns 0 for too many colons', () => {
    expect(parseDurationString('1:2:3')).toBe(0)
  })

  it('roundtrips with formatDuration', () => {
    for (const secs of [0, 30, 65, 195, 3600]) {
      expect(parseDurationString(formatDuration(secs))).toBe(secs)
    }
  })

  it('accepts numeric seconds or nullish wire values without throwing', () => {
    expect(parseDurationString(298)).toBe(298)
    expect(parseDurationString(null)).toBe(0)
    expect(parseDurationString(undefined)).toBe(0)
  })
})

// ── plausibleDuration ─────────────────────────────────────────────────

describe('plausibleDuration', () => {
  it('keeps a real track length', () => {
    expect(plausibleDuration(290.5)).toBe(290.5)
  })

  it('keeps a length right at the one-day ceiling', () => {
    expect(plausibleDuration(24 * 60 * 60)).toBe(24 * 60 * 60)
  })

  it('rejects the unknown-length sentinel a stream decodes to', () => {
    // u64::MAX frames at 44.1 kHz — what rendered as "6971558606844:07".
    expect(plausibleDuration(18446744073709551615 / 44100)).toBe(0)
  })

  it('rejects zero, negatives and non-finite values', () => {
    expect(plausibleDuration(0)).toBe(0)
    expect(plausibleDuration(-5)).toBe(0)
    expect(plausibleDuration(NaN)).toBe(0)
    expect(plausibleDuration(Infinity)).toBe(0)
  })

  it('rejects non-numbers, including a missing field', () => {
    expect(plausibleDuration(undefined)).toBe(0)
    expect(plausibleDuration(null)).toBe(0)
    expect(plausibleDuration('290')).toBe(0)
  })
})

// ── resolveCoverUrl ───────────────────────────────────────────────────

describe('resolveCoverUrl', () => {
  it('returns undefined for empty/null/undefined', () => {
    expect(resolveCoverUrl(undefined)).toBeUndefined()
    expect(resolveCoverUrl(null)).toBeUndefined()
    expect(resolveCoverUrl('')).toBeUndefined()
  })

  it('returns https URLs as-is', () => {
    const url = 'https://example.com/cover.jpg'
    expect(resolveCoverUrl(url)).toBe(url)
  })

  it('returns http URLs as-is', () => {
    const url = 'http://example.com/cover.jpg'
    expect(resolveCoverUrl(url)).toBe(url)
  })

  it('returns data URIs as-is', () => {
    const dataUri = 'data:image/png;base64,iVBORw0KGgo='
    expect(resolveCoverUrl(dataUri)).toBe(dataUri)
  })

  it('converts local file paths to a host-appropriate URL', () => {
    // Outside the Tauri WebView (this test env) the transport must produce an
    // HTTP URL served by the desktop app, not an omni:// custom-protocol URL
    // the browser cannot resolve.
    const result = resolveCoverUrl('/Users/mike/Music/cover.jpg')
    expect(result).toBeDefined()
    expect(result).toContain('/api/file')
    expect(result).toContain(encodeURIComponent('/Users/mike/Music/cover.jpg'))
  })

  it('returns blob URIs and trims empty strings safely', () => {
    const blobUri = 'blob:http://localhost:5173/1234-5678'
    expect(resolveCoverUrl(blobUri)).toBe(blobUri)
    expect(resolveCoverUrl('   ')).toBeUndefined()
  })

  it('uses the omni:// protocol when running inside Tauri', () => {
    const w = globalThis as any
    const had = '__TAURI_INTERNALS__' in w
    w.__TAURI_INTERNALS__ = w.__TAURI_INTERNALS__ ?? {}
    try {
      const result = resolveCoverUrl('/Users/mike/Music/cover.jpg')
      expect(result).toContain('omni')
    } finally {
      if (!had) delete w.__TAURI_INTERNALS__
    }
  })

  it('is strictly idempotent for omni:// URLs inside Tauri (no double-wrapping)', () => {
    const w = globalThis as any
    const had = '__TAURI_INTERNALS__' in w
    w.__TAURI_INTERNALS__ = w.__TAURI_INTERNALS__ ?? {}
    try {
      const once = resolveCoverUrl('/Users/mike/Music/cover.jpg')
      expect(once).toBeDefined()
      const twice = resolveCoverUrl(once)
      expect(twice).toBe(once)
      expect(twice).not.toContain('omni://localhost/omni://')

      // Real WKWebView macOS Tauri v2 format (`omni://localhost/%2FUsers...`)
      const macTauri = `omni://localhost/${encodeURIComponent('/Users/mike/Music/A B/cover.jpg')}`
      const reResolved = resolveCoverUrl(macTauri)
      expect(reResolved).toBe('omni://localhost//Users/mike/Music/A B/cover.jpg')

      // Self-heals an already double-encoded URL
      const doubleEncoded = `omni://localhost/${encodeURIComponent(macTauri)}`
      expect(resolveCoverUrl(doubleEncoded)).toBe('omni://localhost//Users/mike/Music/A B/cover.jpg')
    } finally {
      if (!had) delete w.__TAURI_INTERNALS__
    }
  })

  it('converts cross-host /api/file and http(s)://omni.localhost URLs for the active host', () => {
    const browserOtherHost = `http://192.168.1.50:37711/api/file?path=${encodeURIComponent('/Users/mike/cover.jpg')}&token=old`
    const resolved = resolveCoverUrl(browserOtherHost)
    expect(resolved).toContain('/api/file')
    expect(resolved).toContain(encodeURIComponent('/Users/mike/cover.jpg'))
    expect(resolved).not.toContain('token=old')
    expect(resolved).not.toContain('192.168.1.50')

    const windowsTauri = `http://omni.localhost/${encodeURIComponent('/Users/mike/cover.jpg')}`
    expect(resolveCoverUrl(windowsTauri)).toContain('/api/file')
  })

  it('strips asset://localhost prefix before converting and tolerates literal percent signs', () => {
    const result = resolveCoverUrl('asset://localhost/Users/mike/cover.jpg')
    expect(result).toBeDefined()
    // Should not double-encode the path
    expect(result).not.toContain('asset://localhost')

    const withPercent = resolveCoverUrl('asset://localhost/Users/mike/100% Pure/cover.jpg')
    expect(withPercent).toContain('/api/file')
    expect(withPercent).toContain(encodeURIComponent('/Users/mike/100% Pure/cover.jpg'))
  })
})

// ── mapRustTrack ──────────────────────────────────────────────────────

describe('mapRustTrack', () => {
  const rustTrack = {
    id: 'abc123',
    title: 'Test Song',
    artist: 'Test Artist',
    album: 'Test Album',
    duration: 195,
    cover_url: '/covers/test.jpg',
    file_path: '/music/test.mp3',
    is_favorite: true,
    play_count: 5,
    genre: 'Pop',
  }

  it('maps id, title, artist, album', () => {
    const track = mapRustTrack(rustTrack)
    expect(track.id).toBe('abc123')
    expect(track.title).toBe('Test Song')
    expect(track.artist).toBe('Test Artist')
    expect(track.album).toBe('Test Album')
  })

  it('converts numeric duration to m:ss string', () => {
    const track = mapRustTrack(rustTrack)
    expect(track.duration).toBe('3:15')
  })

  it('preserves string duration as-is', () => {
    const track = mapRustTrack({ ...rustTrack, duration: '4:30' })
    expect(track.duration).toBe('4:30')
  })

  it('defaults missing duration to 0:00', () => {
    const { duration, ...noDuration } = rustTrack
    const track = mapRustTrack(noDuration)
    expect(track.duration).toBe('0:00')
  })

  it('maps cover_url to cover via resolveCoverUrl', () => {
    const track = mapRustTrack(rustTrack)
    expect(track.cover).toBeDefined()
  })

  it('maps file_path', () => {
    const track = mapRustTrack(rustTrack)
    expect(track.file_path).toBe('/music/test.mp3')
  })

  it('maps is_favorite', () => {
    const track = mapRustTrack(rustTrack)
    expect(track.is_favorite).toBe(true)
  })

  it('maps play_count', () => {
    const track = mapRustTrack(rustTrack)
    expect(track.play_count).toBe(5)
  })

  it('maps genre', () => {
    const track = mapRustTrack(rustTrack)
    expect(track.genre).toBe('Pop')
  })

  it('preserves rawCoverUrl', () => {
    const track = mapRustTrack(rustTrack)
    expect(track.rawCoverUrl).toBe('/covers/test.jpg')
  })

  it('defaults is_favorite to false when missing', () => {
    const { is_favorite, ...noFav } = rustTrack
    const track = mapRustTrack(noFav)
    expect(track.is_favorite).toBe(false)
  })

  it('defaults play_count to 0 when missing', () => {
    const { play_count, ...noCount } = rustTrack
    const track = mapRustTrack(noCount)
    expect(track.play_count).toBe(0)
  })

  it('handles camelCase field names', () => {
    const camelTrack = {
      id: 'x',
      title: 'T',
      artist: 'A',
      album: 'Al',
      duration: 10,
      coverUrl: '/covers/camel.jpg',
      filePath: '/music/camel.mp3',
      isFavorite: true,
      playCount: 99,
    }
    const track = mapRustTrack(camelTrack)
    expect(track.cover).toBeDefined()
    expect(track.file_path).toBe('/music/camel.mp3')
    expect(track.is_favorite).toBe(true)
    expect(track.play_count).toBe(99)
  })
})
