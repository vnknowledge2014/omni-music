/**
 * Tests for queue recording identity.
 *
 * The cases are the real search page that exposed the problem: one query for
 * "Miracle Cascada" returning four uploads, three of them the same master and
 * one a house remix that must survive.
 */
import { describe, it, expect } from 'vitest'
import {
  normalizeText,
  variantMarkers,
  meaningfulTokens,
  durationSeconds,
  videoIdOf,
  recordingKey,
  sameRecording,
  dedupeByRecording,
  takeNextDistinct,
  type IdentifiableTrack,
} from '../lib/recordingIdentity'

const NO_MATCHES = new Map<string, string>()

function stream(
  id: string,
  title: string,
  artist: string,
  duration: string,
): IdentifiableTrack {
  return { id, title, artist, duration, video_id: id, file_path: `yt:${id}`, source_type: 'stream' }
}

const LYRICS = stream('vid_lyrics', 'Miracle - Cascada (lyrics)', 'xxlyricsxforxyouxx', '3:39')
const OFFICIAL = stream(
  'vid_official',
  'Cascada - Miracle (Official Video / HD)',
  'MyMBS Networks',
  '3:42',
)
const ARTIST_UPLOAD = stream('vid_artist', 'Miracle', 'CASCADA', '3:39')
const HOUSE_REMIX = stream('vid_remix', 'CASCADA - MIRACLE [HOUSE REMIX]', 'diskotik 2000an', '4:02')
const LOCAL_FILE: IdentifiableTrack = {
  id: 'local_miracle',
  title: 'Miracle',
  artist: 'Cascada',
  duration: '3:48',
  file_path: '/music/miracle.mp3',
  source_type: 'file',
}

// ── normalizeText ─────────────────────────────────────────────────────

describe('normalizeText', () => {
  it('lowercases and strips punctuation', () => {
    expect(normalizeText('Cascada - Miracle (Official Video / HD)')).toBe(
      'cascada miracle official video hd',
    )
  })

  it('strips diacritics so Vietnamese titles compare', () => {
    expect(normalizeText('Nắng Ấm Xa Dần')).toBe('nang am xa dan')
  })

  it('survives an empty string', () => {
    expect(normalizeText('')).toBe('')
  })
})

// ── variantMarkers ────────────────────────────────────────────────────

describe('variantMarkers', () => {
  it('finds a marker inside brackets', () => {
    expect(variantMarkers('CASCADA - MIRACLE [HOUSE REMIX]')).toEqual(['remix'])
  })

  it('reports none for a plain upload', () => {
    expect(variantMarkers('Miracle - Cascada (lyrics)')).toEqual([])
  })

  it('does not fire on a word that merely contains a marker', () => {
    expect(variantMarkers('Livingston - Miracle')).toEqual([])
  })
})

// ── meaningfulTokens ──────────────────────────────────────────────────

describe('meaningfulTokens', () => {
  it('drops the words an upload uses to describe itself', () => {
    expect(meaningfulTokens('Cascada - Miracle (Official Video / HD)')).toEqual([
      'cascada',
      'miracle',
    ])
  })

  it('drops variant markers, which are compared separately', () => {
    expect(meaningfulTokens('CASCADA - MIRACLE [HOUSE REMIX]')).toEqual([
      'cascada',
      'miracle',
      'house',
    ])
  })

  it('is empty when nothing but noise remains', () => {
    expect(meaningfulTokens('Official Video HD')).toEqual([])
  })
})

// ── durationSeconds ───────────────────────────────────────────────────

describe('durationSeconds', () => {
  it('reads "m:ss"', () => {
    expect(durationSeconds({ id: 'x', duration: '3:39' })).toBe(219)
  })

  it('reads "h:mm:ss"', () => {
    expect(durationSeconds({ id: 'x', duration: '1:02:33' })).toBe(3753)
  })

  it('reads a raw seconds number', () => {
    expect(durationSeconds({ id: 'x', duration: 219 })).toBe(219)
  })

  it('reports 0 for missing or malformed values', () => {
    expect(durationSeconds({ id: 'x' })).toBe(0)
    expect(durationSeconds({ id: 'x', duration: 'abc' })).toBe(0)
    expect(durationSeconds({ id: 'x', duration: -5 })).toBe(0)
  })
})

// ── videoIdOf / recordingKey ──────────────────────────────────────────

describe('videoIdOf', () => {
  it('prefers the explicit field', () => {
    expect(videoIdOf(LYRICS)).toBe('vid_lyrics')
  })

  it('falls back to the yt: file path', () => {
    expect(videoIdOf({ id: 'x', file_path: 'yt:abc123' })).toBe('abc123')
  })

  it('reports nothing for a local file', () => {
    expect(videoIdOf(LOCAL_FILE)).toBeUndefined()
  })
})

describe('recordingKey', () => {
  it('is the track id while no fingerprint match is known', () => {
    expect(recordingKey(LYRICS, NO_MATCHES)).toBe('vid_lyrics')
  })

  it('becomes the local track id once the fingerprint confirms one', () => {
    const matches = new Map([['vid_lyrics', 'local_miracle']])
    expect(recordingKey(LYRICS, matches)).toBe('local_miracle')
    expect(recordingKey(LYRICS, matches)).toBe(recordingKey(LOCAL_FILE, matches))
  })
})

// ── sameRecording ─────────────────────────────────────────────────────

describe('sameRecording', () => {
  it('merges two uploads of the same master on metadata alone', () => {
    expect(sameRecording(LYRICS, OFFICIAL, NO_MATCHES)).toBe(true)
    expect(sameRecording(LYRICS, ARTIST_UPLOAD, NO_MATCHES)).toBe(true)
  })

  it('keeps the house remix separate despite the same words', () => {
    expect(sameRecording(LYRICS, HOUSE_REMIX, NO_MATCHES)).toBe(false)
  })

  it('keeps uploads apart when the durations disagree', () => {
    const longEdit = stream('vid_long', 'Miracle - Cascada', 'someone', '4:30')
    expect(sameRecording(LYRICS, longEdit, NO_MATCHES)).toBe(false)
  })

  it('will not guess when a duration is missing', () => {
    const noDuration = stream('vid_nodur', 'Miracle - Cascada (lyrics)', 'someone', '')
    expect(sameRecording(LYRICS, noDuration, NO_MATCHES)).toBe(false)
  })

  it('never merges a local track into a stream on metadata alone', () => {
    // Same song, and the durations are within tolerance — but a library queue
    // must not lose entries to a heuristic.
    const closeLocal = { ...LOCAL_FILE, duration: '3:40' }
    expect(sameRecording(LYRICS, closeLocal, NO_MATCHES)).toBe(false)
  })

  it('merges a local track and a stream once the fingerprint says so', () => {
    const matches = new Map([['vid_lyrics', 'local_miracle']])
    expect(sameRecording(LYRICS, LOCAL_FILE, matches)).toBe(true)
  })

  it('does not merge two different songs that share a channel', () => {
    const a = stream('a', 'Everytime We Touch', 'CASCADA', '3:19')
    const b = stream('b', 'Miracle', 'CASCADA', '3:19')
    expect(sameRecording(a, b, NO_MATCHES)).toBe(false)
  })
})

// ── dedupeByRecording ─────────────────────────────────────────────────

describe('dedupeByRecording', () => {
  const results = [LYRICS, OFFICIAL, ARTIST_UPLOAD, HOUSE_REMIX]

  it('reduces a one-song search page to the recordings it actually holds', () => {
    const queue = dedupeByRecording(results, NO_MATCHES)
    expect(queue.map((t) => t.id)).toEqual(['vid_lyrics', 'vid_remix'])
  })

  it('keeps the entry the user clicked, at the group position', () => {
    const queue = dedupeByRecording(results, NO_MATCHES, 'vid_artist')
    expect(queue.map((t) => t.id)).toEqual(['vid_artist', 'vid_remix'])
  })

  it('collapses uploads a fingerprint run has since matched', () => {
    // Two titles too different to merge on metadata, both confirmed as one file.
    const oddTitle = stream('vid_odd', 'MIRACLE ~ dance classic 2004', 'random', '3:44')
    const matches = new Map([
      ['vid_lyrics', 'local_miracle'],
      ['vid_odd', 'local_miracle'],
    ])
    expect(sameRecording(LYRICS, oddTitle, NO_MATCHES)).toBe(false)
    expect(dedupeByRecording([LYRICS, oddTitle], matches).map((t) => t.id)).toEqual(['vid_lyrics'])
  })

  it('leaves a library queue untouched', () => {
    const album = [
      { id: 't1', title: 'Intro', artist: 'Band', duration: '1:00', source_type: 'file' as const },
      { id: 't2', title: 'Intro', artist: 'Band', duration: '1:00', source_type: 'file' as const },
    ]
    expect(dedupeByRecording(album, NO_MATCHES)).toHaveLength(2)
  })

  it('keeps a track a playlist holds twice on purpose', () => {
    const twice = [
      { id: 't1', title: 'Intro', artist: 'Band', duration: '1:00', source_type: 'file' as const },
      { id: 't1', title: 'Intro', artist: 'Band', duration: '1:00', source_type: 'file' as const },
    ]
    expect(dedupeByRecording(twice, NO_MATCHES)).toHaveLength(2)
  })

  it('lets the local copy take the place of the stream it matches', () => {
    const matches = new Map([['vid_lyrics', 'local_miracle']])
    const queue = dedupeByRecording([LYRICS, LOCAL_FILE], matches)
    expect(queue.map((t) => t.id)).toEqual(['local_miracle'])
  })

  it('returns an empty queue unchanged', () => {
    expect(dedupeByRecording([], NO_MATCHES)).toEqual([])
  })
})

// ── takeNextDistinct ──────────────────────────────────────────────────

describe('takeNextDistinct', () => {
  it('takes the head when nothing has been heard yet', () => {
    const { next, skipped, rest } = takeNextDistinct(
      [OFFICIAL, HOUSE_REMIX],
      new Set<string>(),
      NO_MATCHES,
    )
    expect(next?.id).toBe('vid_official')
    expect(skipped).toEqual([])
    expect(rest.map((t) => t.id)).toEqual(['vid_remix'])
  })

  it('drops entries a late fingerprint match tied to a played recording', () => {
    const matches = new Map([
      ['vid_official', 'local_miracle'],
      ['vid_artist', 'local_miracle'],
    ])
    const { next, skipped, rest } = takeNextDistinct(
      [OFFICIAL, ARTIST_UPLOAD, HOUSE_REMIX],
      new Set(['local_miracle']),
      matches,
    )
    expect(next?.id).toBe('vid_remix')
    expect(skipped.map((t) => t.id)).toEqual(['vid_official', 'vid_artist'])
    expect(rest).toEqual([])
  })

  it('plays the last entry even when it repeats, rather than ending the queue', () => {
    const matches = new Map([['vid_official', 'local_miracle']])
    const { next, skipped } = takeNextDistinct(
      [OFFICIAL],
      new Set(['local_miracle']),
      matches,
    )
    expect(next?.id).toBe('vid_official')
    expect(skipped).toEqual([])
  })

  it('reports nothing to play for an empty queue', () => {
    expect(takeNextDistinct([], new Set<string>(), NO_MATCHES)).toEqual({
      next: null,
      skipped: [],
      rest: [],
    })
  })
})
