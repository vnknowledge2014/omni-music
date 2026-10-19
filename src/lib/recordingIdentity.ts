/**
 * Recording identity for playback queues.
 *
 * A search for one song returns one row per *upload*, not one per recording:
 * "Miracle - Cascada (lyrics)", "Cascada - Miracle (Official Video)" and a
 * plain "Miracle" from the artist's own channel are three queue entries that
 * put the very same master through the speakers. Worse, once the fingerprint
 * worker matches each of them to the same local file, the player literally
 * re-opens one file three times — which is what made a finished track look
 * like it was repeating instead of advancing.
 *
 * Browsing still shows every upload; it is the *queue* that holds one entry
 * per recording. Two signals decide identity, in this order:
 *
 *   1. **Fingerprint** — the ~25s acoustic match the worker confirms, read
 *      back as `video_id -> local track id`. Exact, and the only signal
 *      allowed to merge entries that are not both streams.
 *   2. **Metadata** — the title's own words, with the channel allowed in only
 *      as the place an omitted artist name hides, plus a duration window. For
 *      uploads no fingerprint run has reached yet. Heuristic, so it is
 *      confined to stream entries: a local library queue can never lose a
 *      track to a guess.
 */

/** A queue entry, narrowed to the fields identity depends on. */
export interface IdentifiableTrack {
  id: string
  title?: string
  artist?: string
  duration?: string | number
  video_id?: string
  file_path?: string
  source_type?: 'file' | 'stream'
}

/** `video_id -> local track id`, as confirmed by the fingerprint worker. */
export type StreamMatches = ReadonlyMap<string, string>

/**
 * Words that mark a *different* performance of the same song. Titles that
 * disagree on any of these are never merged, however close the rest reads —
 * a house remix is not the single, and a listener who queued both wants both.
 */
const VARIANT_MARKERS = [
  'remix',
  'live',
  'cover',
  'karaoke',
  'instrumental',
  'acoustic',
  'unplugged',
  'nightcore',
  'mashup',
  'bootleg',
  'extended',
  'sped',
  'slowed',
  'reverb',
  'demo',
  'orchestral',
  'remaster',
  'remastered',
  'reprise',
]

/**
 * Words an upload adds to describe *itself* rather than the recording. They
 * are what makes three copies of one master read as three different titles.
 */
const UPLOAD_NOISE = new Set([
  'official',
  'video',
  'audio',
  'music',
  'lyric',
  'lyrics',
  'letra',
  'mv',
  'hd',
  'hq',
  'full',
  'the',
  'a',
  'an',
  'ft',
  'feat',
  'featuring',
  'with',
  'and',
  'topic',
  'vevo',
  'records',
  'channel',
  'youtube',
  'song',
  'track',
  'new',
])

/** Uploads of one master rarely line up to the second; a mix never lands here. */
const DURATION_TOLERANCE_SECONDS = 8

/** Lowercase, strip accents and punctuation, collapse whitespace. */
export function normalizeText(text: string): string {
  return text
    .normalize('NFKD')
    .replace(/\p{Diacritic}/gu, '')
    .toLowerCase()
    .replace(/[^a-z0-9\s]+/g, ' ')
    .replace(/\s+/g, ' ')
    .trim()
}

/** Variant words present in the text, as a stable sorted list. */
export function variantMarkers(text: string): string[] {
  const words = new Set(normalizeText(text).split(' '))
  return VARIANT_MARKERS.filter((marker) => words.has(marker)).sort()
}

/**
 * The words of a text that name a recording.
 *
 * Everything an upload says about *itself* is dropped, which is what makes
 * "Miracle - Cascada (lyrics)" and "Cascada - Miracle (Official Video / HD)"
 * reduce to the same two words.
 */
export function meaningfulTokens(text: string): string[] {
  return normalizeText(text)
    .split(' ')
    .filter((w) => w.length > 1 && !UPLOAD_NOISE.has(w) && !VARIANT_MARKERS.includes(w))
}

function tokenSet(text: string | undefined): Set<string> {
  return new Set(meaningfulTokens(text ?? ''))
}

function isSubset(inner: Set<string>, outer: Set<string>): boolean {
  for (const token of inner) {
    if (!outer.has(token)) return false
  }
  return true
}

/** Seconds, from either the numeric or the "m:ss" form a Track may carry. */
export function durationSeconds(track: IdentifiableTrack): number {
  const d = track.duration
  if (typeof d === 'number') return Number.isFinite(d) && d > 0 ? d : 0
  if (typeof d !== 'string') return 0
  const parts = d.split(':').map((p) => parseInt(p, 10))
  if (parts.some((n) => Number.isNaN(n))) return 0
  if (parts.length === 2) return parts[0] * 60 + parts[1]
  if (parts.length === 3) return parts[0] * 3600 + parts[1] * 60 + parts[2]
  return 0
}

/** The YouTube id behind a queue entry, from either field that can carry it. */
export function videoIdOf(track: IdentifiableTrack): string | undefined {
  if (track.video_id) return track.video_id
  if (track.file_path?.startsWith('yt:')) return track.file_path.slice(3)
  return undefined
}

/**
 * Identity of the audio this entry would play.
 *
 * A stream the fingerprint worker has matched reports the *local* track's id,
 * which is exactly what makes it collide with both the library row and every
 * other upload of the same master. Everything else answers for itself.
 */
export function recordingKey(track: IdentifiableTrack, matches: StreamMatches): string {
  const videoId = videoIdOf(track)
  const matched = videoId ? matches.get(videoId) : undefined
  return matched ?? track.id
}

function isStream(track: IdentifiableTrack): boolean {
  return track.source_type === 'stream' || videoIdOf(track) !== undefined
}

/**
 * Would playing both entries play the same audio twice?
 *
 * The metadata half only ever answers for two streams, and only when the
 * durations agree and neither side carries a variant marker the other lacks.
 */
export function sameRecording(
  a: IdentifiableTrack,
  b: IdentifiableTrack,
  matches: StreamMatches,
): boolean {
  if (a === b) return true
  if (recordingKey(a, matches) === recordingKey(b, matches)) return true
  if (!isStream(a) || !isStream(b)) return false

  if (
    variantMarkers(`${a.title ?? ''} ${a.artist ?? ''}`).join('|') !==
    variantMarkers(`${b.title ?? ''} ${b.artist ?? ''}`).join('|')
  ) {
    return false
  }

  // The channel name is the *uploader's* identity, never the recording's:
  // three copies of one master come from three unrelated channels. It counts
  // only as a place the artist name may hide when the title omits it, which
  // is how an artist's own upload gets away with the bare title "Miracle".
  const titleA = tokenSet(a.title)
  const titleB = tokenSet(b.title)
  if (titleA.size === 0 || titleB.size === 0) return false

  const channelA = tokenSet(a.artist)
  const channelB = tokenSet(b.artist)
  const identityA = new Set([...titleA, ...channelA])
  const identityB = new Set([...titleB, ...channelB])
  if (!isSubset(titleA, identityB) || !isSubset(titleB, identityA)) return false

  // Two bare one-word titles name no artist between them, so their channels
  // have to agree — otherwise every song ever called "Miracle" is one
  // recording, whoever made it.
  if (titleA.size <= 1 && titleB.size <= 1 && ![...channelA].some((t) => channelB.has(t))) {
    return false
  }

  const da = durationSeconds(a)
  const db = durationSeconds(b)
  // An unknown length is not evidence of sameness; titles alone are not enough
  // to drop a track the user can still see in the results list.
  if (da <= 0 || db <= 0) return false
  return Math.abs(da - db) <= DURATION_TOLERANCE_SECONDS
}

/**
 * One entry per recording, in the original order.
 *
 * `keepId` is the entry the user actually clicked: it represents its group,
 * taking the position of whichever duplicate came first, so pressing Play on
 * the fourth result never starts the first one instead.
 *
 * Only stream entries are ever dropped. A local file is the better copy of
 * the two and a library queue that silently loses rows is worse than one that
 * repeats — a playlist may hold the same track twice on purpose.
 */
export function dedupeByRecording<T extends IdentifiableTrack>(
  tracks: readonly T[],
  matches: StreamMatches,
  keepId?: string,
): T[] {
  const kept: T[] = []
  for (const track of tracks) {
    const clash = kept.findIndex((k) => sameRecording(k, track, matches))
    if (clash === -1) {
      kept.push(track)
    } else if (track.id === keepId && kept[clash].id !== keepId) {
      kept[clash] = track
    } else if (!isStream(track)) {
      // The local copy takes the stream's place rather than queueing behind it.
      if (isStream(kept[clash])) kept[clash] = track
      else kept.push(track)
    }
  }
  return kept
}

/**
 * Take the next entry to play, dropping the ones already heard this pass.
 *
 * A fingerprint match that lands after the queue was built can reveal that
 * several entries ahead are the same recording as one already played. They
 * are dropped here rather than started and then cut short.
 *
 * The last entry standing is always returned, duplicate or not: ending the
 * queue early is a worse answer than repeating a song.
 */
export function takeNextDistinct<T extends IdentifiableTrack>(
  upcoming: readonly T[],
  played: ReadonlySet<string>,
  matches: StreamMatches,
): { next: T | null; skipped: T[]; rest: T[] } {
  const rest = [...upcoming]
  const skipped: T[] = []
  let next = rest.shift() ?? null
  while (next && rest.length > 0 && played.has(recordingKey(next, matches))) {
    skipped.push(next)
    next = rest.shift() ?? null
  }
  return { next, skipped, rest }
}
