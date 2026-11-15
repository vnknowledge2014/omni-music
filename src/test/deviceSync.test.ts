/**
 * Tests for the "who is playing" arbitration behind cross-device playback.
 * Getting this wrong means either two devices play at once, or a closed tab
 * locks everyone else out.
 */
import { describe, it, expect, beforeEach } from 'vitest'
import {
  deviceId,
  deviceName,
  isStale,
  shouldMirror,
  STALE_AFTER_SECONDS,
  type PlaybackSnapshot,
  stripHostCoverPrefix,
  toWireTrack,
  fromWireTrack,
} from '../lib/deviceSync'

function snap(over: Partial<PlaybackSnapshot> = {}): PlaybackSnapshot {
  return {
    device_id: 'other-device',
    device_name: 'Trình duyệt',
    track: { id: 't1' },
    position_seconds: 10,
    duration_seconds: 200,
    is_playing: true,
    volume: 80,
    shuffle: false,
    repeat_mode: 'none',
    updated_at: 1000,
    ...over,
  }
}

describe('deviceId', () => {
  beforeEach(() => localStorage.clear())

  it('is stable across calls', () => {
    expect(deviceId()).toBe(deviceId())
  })

  it('survives a reload so a tab keeps control of playback', () => {
    const first = deviceId()
    // Simulate a reload: the module re-reads from localStorage.
    expect(deviceId()).toBe(first)
    expect(localStorage.getItem('omni_device_id')).toBe(first)
  })

  it('produces a non-empty name', () => {
    expect(deviceName().length).toBeGreaterThan(0)
  })
})

describe('isStale', () => {
  it('accepts a snapshot inside the window', () => {
    expect(isStale(snap({ updated_at: 1000 }), 1000)).toBe(false)
    expect(isStale(snap({ updated_at: 1000 }), 1000 + STALE_AFTER_SECONDS)).toBe(false)
  })

  it('rejects one past the window', () => {
    expect(isStale(snap({ updated_at: 1000 }), 1000 + STALE_AFTER_SECONDS + 1)).toBe(true)
  })

  it('treats null as stale', () => {
    expect(isStale(null)).toBe(true)
  })
})

describe('shouldMirror', () => {
  const NOW = 1000

  it('mirrors a fresh snapshot from another playing device', () => {
    expect(shouldMirror(snap(), 'me', NOW)).toBe(true)
  })

  it('never mirrors our own snapshot', () => {
    // Otherwise the active device would mute itself on its own broadcast.
    expect(shouldMirror(snap({ device_id: 'me' }), 'me', NOW)).toBe(false)
  })

  it('does not mirror a paused device', () => {
    // A paused device must not block this one from starting playback.
    expect(shouldMirror(snap({ is_playing: false }), 'me', NOW)).toBe(false)
  })

  it('does not mirror an abandoned device', () => {
    // Closed tab / slept laptop: its snapshot ages out and control is released.
    const old = snap({ updated_at: NOW - STALE_AFTER_SECONDS - 5 })
    expect(shouldMirror(old, 'me', NOW)).toBe(false)
  })

  it('does not mirror when there is no snapshot', () => {
    expect(shouldMirror(null, 'me', NOW)).toBe(false)
  })

  it('two devices cannot both consider themselves active', () => {
    const s = snap({ device_id: 'A' })
    // A published it, so A plays and B mirrors — exactly one source of sound.
    expect(shouldMirror(s, 'A', NOW)).toBe(false)
    expect(shouldMirror(s, 'B', NOW)).toBe(true)
  })
})

describe('cover URLs crossing devices', () => {
  // What the desktop and the browser each turn a local path into.
  const PATH = '/Users/mike/Music/A B/.covers/cover.jpg'
  const DESKTOP = 'omni://localhost' + encodeURIComponent(PATH)
  const BROWSER = `http://127.0.0.1:37711/api/file?path=${encodeURIComponent(PATH)}&token=secret`

  it('reduces a desktop cover URL to the underlying path', () => {
    expect(stripHostCoverPrefix(DESKTOP)).toBe(PATH)
    expect(stripHostCoverPrefix(`omni://localhost/${encodeURIComponent(PATH)}`)).toBe(PATH)
    expect(stripHostCoverPrefix(`omni://localhost/${encodeURIComponent(`omni://localhost/${encodeURIComponent(PATH)}`)}`)).toBe(PATH)
    expect(stripHostCoverPrefix(`http://omni.localhost/${encodeURIComponent(PATH)}`)).toBe(PATH)
  })

  it('reduces a legacy asset:// cover URL to the underlying path', () => {
    expect(stripHostCoverPrefix('asset://localhost' + PATH)).toBe(PATH)
  })

  it('reduces a browser cover URL to the path, dropping its bearer token', () => {
    const stripped = stripHostCoverPrefix(BROWSER)
    expect(stripped).toBe(PATH)
    expect(stripped).not.toContain('secret')
  })

  it('leaves already host-neutral covers alone', () => {
    expect(stripHostCoverPrefix('https://cdn.example/a.jpg')).toBe('https://cdn.example/a.jpg')
    expect(stripHostCoverPrefix('data:image/png;base64,AAA')).toBe('data:image/png;base64,AAA')
    expect(stripHostCoverPrefix(undefined)).toBeUndefined()
    expect(stripHostCoverPrefix('')).toBeUndefined()
  })

  it('never publishes a host-specific cover URL', () => {
    const wire = toWireTrack({ title: 'STAY', cover: DESKTOP })
    expect(wire?.cover).toBe(PATH)
    expect(wire?.cover).not.toContain('omni://')
  })

  it('never publishes this device\'s bearer token', () => {
    const wire = toWireTrack({ title: 'STAY', cover: BROWSER })
    expect(JSON.stringify(wire)).not.toContain('secret')
  })

  it('prefers the raw path already recorded on the track', () => {
    const wire = toWireTrack({ title: 'STAY', cover: DESKTOP, rawCoverUrl: PATH })
    expect(wire?.cover).toBe(PATH)
  })

  /**
   * The bug: the desktop published `omni://…`, the browser assigned it
   * verbatim, and every cover for the *playing* track rendered as a broken
   * image while every other cover was fine.
   */
  it('re-resolves a cover for the receiving host', () => {
    const asBrowserWouldLoad = (c?: string | null) =>
      c ? `http://127.0.0.1:37711/api/file?path=${encodeURIComponent(c)}&token=mine` : undefined
    const received = fromWireTrack(toWireTrack({ title: 'STAY', cover: DESKTOP }), asBrowserWouldLoad)
    expect(received?.cover).toContain('/api/file?path=')
    expect(received?.cover).not.toContain('omni://')
    expect(received?.rawCoverUrl).toBe(PATH)
  })

  it('keeps a remote cover usable end to end', () => {
    const received = fromWireTrack(
      toWireTrack({ title: 'X', cover: 'https://cdn.example/a.jpg' }),
      (c) => c ?? undefined,
    )
    expect(received?.cover).toBe('https://cdn.example/a.jpg')
  })

  /// A track published straight from the database carries `cover_url` and
  /// nothing else; without this it mirrored as a track with no artwork.
  it('falls back to the database cover column', () => {
    const wire = toWireTrack({ cover_url: 'asset://localhost' + PATH })
    expect(wire?.cover).toBe(PATH)
    const received = fromWireTrack({ cover_url: 'asset://localhost' + PATH }, (c) => c ?? undefined)
    expect(received?.cover).toBe(PATH)
  })

  it('tolerates a track with no cover at all', () => {
    expect(toWireTrack({ title: 'X', cover: undefined })?.cover).toBeUndefined()
    expect(toWireTrack(null)).toBeNull()
    expect(fromWireTrack(null, () => undefined)).toBeNull()
  })
})
