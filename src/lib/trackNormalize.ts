/**
 * Track & Duration Normalization (Leaf Module).
 *
 * Provides pure utilities to parse duration, format duration, and normalize
 * track objects so numeric durations and undefined string fields NEVER leak
 * into UI components, local storage, or remote sync snapshots.
 *
 * Leaf module: MUST NEVER import audio.svelte.ts or deviceSync.ts!
 */

export const MAX_PLAUSIBLE_DURATION = 24 * 60 * 60 // 86400 seconds (24 hours)

/**
 * Track payload shared across the Omni Music frontend.
 * Duration is guaranteed to be formatted as "m:ss" for display.
 */
export interface Track {
  id: string
  title: string
  artist: string
  album: string
  duration: string
  cover?: string
  file_path?: string
  source_type?: 'file' | 'stream'
  video_id?: string
  is_favorite?: boolean
  play_count?: number
  genre?: string
  rawCoverUrl?: string
}

/**
 * Keep a reported length only if it could belong to a real track.
 * Discards negative numbers, non-finite values (NaN, Infinity), and sentinels > 24 hours.
 */
export function plausibleDuration(seconds: unknown): number {
  return typeof seconds === 'number' &&
    Number.isFinite(seconds) &&
    seconds > 0 &&
    seconds <= MAX_PLAUSIBLE_DURATION
    ? seconds
    : 0
}

/**
 * Formats seconds as "m:ss" (total minutes : seconds).
 * Strictly preserves compatibility with existing tests: formatDuration(3600) -> "60:00".
 * Truncates fractional seconds via Math.floor.
 * Returns "0:00" for negative, NaN, or non-finite numbers.
 */
export function formatDuration(seconds: number): string {
  if (!Number.isFinite(seconds) || seconds < 0) return '0:00'
  const totalSec = Math.floor(seconds)
  const m = Math.floor(totalSec / 60)
  const s = totalSec % 60
  return `${m}:${s.toString().padStart(2, '0')}`
}

/**
 * Unified duration parser handling:
 * - number: integer or float within [0, 86400]
 * - numeric string: "162", " 162.5 ", "0"
 * - "m:ss" / "mm:ss": "2:42", "62:03", "0:00" (minutes can exceed 60)
 * - "h:mm:ss": "1:02:03", "01:02:03" (hours, minutes < 60, seconds < 60)
 *
 * Returns number of seconds, or null if invalid / out-of-bounds / nullish.
 */
export function parseDurationSeconds(raw: unknown): number | null {
  if (raw === null || raw === undefined) return null

  // 1. Direct number
  if (typeof raw === 'number') {
    if (!Number.isFinite(raw) || raw < 0 || raw > MAX_PLAUSIBLE_DURATION) {
      return null
    }
    return raw
  }

  // 2. Only strings can be parsed further
  if (typeof raw !== 'string') return null
  const trimmed = raw.trim()
  if (trimmed === '') return null

  // 3. String has colons: "m:ss" or "h:mm:ss"
  if (trimmed.includes(':')) {
    const parts = trimmed.split(':')
    if (parts.length === 2) {
      // "m:ss"
      if (!/^\d+$/.test(parts[0]) || !/^\d+(\.\d+)?$/.test(parts[1])) {
        return null
      }
      const m = parseInt(parts[0], 10)
      const s = parseFloat(parts[1])
      if (s >= 60 || s < 0) return null
      const total = m * 60 + s
      if (total < 0 || total > MAX_PLAUSIBLE_DURATION) return null
      return total
    } else if (parts.length === 3) {
      // "h:mm:ss"
      if (!/^\d+$/.test(parts[0]) || !/^\d+$/.test(parts[1]) || !/^\d+(\.\d+)?$/.test(parts[2])) {
        return null
      }
      const h = parseInt(parts[0], 10)
      const m = parseInt(parts[1], 10)
      const s = parseFloat(parts[2])
      if (m >= 60 || m < 0 || s >= 60 || s < 0) return null
      const total = h * 3600 + m * 60 + s
      if (total < 0 || total > MAX_PLAUSIBLE_DURATION) return null
      return total
    }
    return null
  }

  // 4. Pure numeric string: "162", " 162.5 "
  if (/^\d+(\.\d+)?$/.test(trimmed)) {
    const val = parseFloat(trimmed)
    if (Number.isFinite(val) && val >= 0 && val <= MAX_PLAUSIBLE_DURATION) {
      return val
    }
  }

  return null
}

/**
 * Normalizes any track payload so that:
 * - duration is GUARANTEED to be a formatted "m:ss" string (never number or undefined)
 * - title, artist, album are guaranteed strings (never null or undefined)
 * - id is guaranteed to be a string
 * - camelCase aliases are unified (coverUrl, filePath, isFavorite, playCount, videoId)
 * - additional metadata fields are safely preserved
 *
 * If duration is missing or 0 and a fallbackDurationSec is supplied, uses that fallback.
 */
export function normalizeTrack<T = Track>(raw: any, fallbackDurationSec?: number | null): T {
  if (!raw || typeof raw !== 'object') {
    return {
      id: '',
      title: '',
      artist: '',
      album: '',
      duration: '0:00',
      source_type: 'file',
      is_favorite: false,
      play_count: 0,
    } as unknown as T
  }

  const r = raw as Record<string, any>

  // Determine duration string
  let durSec = parseDurationSeconds(r.duration)
  if ((durSec == null || durSec === 0) && r.duration_seconds != null) {
    durSec = parseDurationSeconds(r.duration_seconds)
  }
  if ((durSec == null || durSec === 0) && fallbackDurationSec != null) {
    durSec = parseDurationSeconds(fallbackDurationSec)
  }

  const finalDuration = durSec != null && durSec > 0
    ? formatDuration(durSec)
    : (typeof r.duration === 'string' && r.duration.includes(':') ? r.duration : '0:00')

  const title = typeof r.title === 'string' ? r.title : (r.title != null ? String(r.title) : '')
  const artist = typeof r.artist === 'string' ? r.artist : (r.artist != null ? String(r.artist) : '')
  const album = typeof r.album === 'string' ? r.album : (r.album != null ? String(r.album) : '')

  const id = typeof r.id === 'string'
    ? r.id
    : (r.id != null
        ? String(r.id)
        : (typeof r.video_id === 'string'
            ? r.video_id
            : (typeof r.videoId === 'string' ? r.videoId : '')))

  const is_favorite = Boolean(r.is_favorite ?? r.isFavorite ?? false)
  const play_count = typeof (r.play_count ?? r.playCount) === 'number'
    ? (r.play_count ?? r.playCount)
    : 0

  const file_path = (r.file_path ?? r.filePath) as string | undefined
  const video_id = (r.video_id ?? r.videoId) as string | undefined
  const source_type = (r.source_type ?? r.sourceType ?? (video_id || (typeof file_path === 'string' && file_path.startsWith('yt:')) ? 'stream' : 'file')) as 'file' | 'stream'
  const rawCoverUrl = (r.rawCoverUrl ?? r.cover_url ?? r.coverUrl ?? r.cover) as string | undefined
  const cover = r.cover as string | undefined
  const genre = r.genre != null ? String(r.genre) : undefined

  return {
    ...r,
    id,
    title,
    artist,
    album,
    duration: finalDuration,
    cover,
    file_path,
    source_type,
    video_id,
    is_favorite,
    play_count,
    genre,
    rawCoverUrl,
  } as unknown as T
}

const ENCODED_COVER_PREFIXES = [
  'omni://localhost',
  'http://omni.localhost',
  'https://omni.localhost',
  'file://localhost',
  'file://',
] as const

const ASSET_COVER_PREFIXES = [
  'asset://localhost',
  'http://asset.localhost',
  'https://asset.localhost',
] as const

const NESTED_WRAPPED_SCHEME_RE =
  /^\/+(?=(?:asset|omni|file):\/\/|https?:\/\/(?:asset|omni)\.localhost|(?:https?:\/\/[^/?#]+)?\/api\/file\?)/i

function safeDecodeURIComponent(value: string): string {
  try {
    return decodeURIComponent(value)
  } catch {
    return value
  }
}

function normalizeUnwrappedLocalPath(rawPath: string): string {
  if (/^\/+[A-Za-z]:[\\/]/.test(rawPath)) {
    return rawPath.replace(/^\/+/, '')
  }
  if (NESTED_WRAPPED_SCHEME_RE.test(rawPath)) {
    return rawPath.replace(/^\/+/, '')
  }
  return rawPath.replace(/^\/{2,}/, '/')
}

/**
 * Reduce a cover URL to the underlying source, so it means the same thing on
 * every device and unwraps accidental double-encoding (e.g. `omni://localhost/...`).
 */
export function stripHostCoverPrefix(cover?: string | null): string | undefined {
  if (!cover) return undefined
  let current = cover.trim()
  if (!current) return undefined

  for (let pass = 0; pass < 4; pass++) {
    let next = current
    const lower = current.toLowerCase()

    const encodedPrefix = ENCODED_COVER_PREFIXES.find((p) => lower.startsWith(p))
    if (encodedPrefix) {
      const rest = current.slice(encodedPrefix.length)
      next = normalizeUnwrappedLocalPath(safeDecodeURIComponent(rest))
    } else {
      const assetPrefix = ASSET_COVER_PREFIXES.find((p) => lower.startsWith(p))
      if (assetPrefix) {
        const rest = current.slice(assetPrefix.length)
        const maybeDecoded =
          rest.startsWith('%') || rest.startsWith('/%')
            ? safeDecodeURIComponent(rest)
            : rest
        next = normalizeUnwrappedLocalPath(maybeDecoded)
      } else {
        const served = current.match(
          /^(?:https?:\/\/[^/?#]+)?\/api\/file\?(?:[^#]*&)?path=([^&#]*)/i,
        )
        if (served) {
          next = normalizeUnwrappedLocalPath(safeDecodeURIComponent(served[1]))
        }
      }
    }

    if (next === current) break
    current = next
    if (!current) return undefined
  }

  return current
}
