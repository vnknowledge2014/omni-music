/**
 * Cross-device playback, in the spirit of Spotify Connect.
 *
 * Exactly one client is the **active device**: the one making sound. It pushes
 * a snapshot of what it is playing; every other client mirrors that snapshot
 * and shows "playing on <device>" rather than starting its own audio.
 *
 * A passive client still has working transport controls — they send a remote
 * command that the active device executes.
 */
import { call, isTauri } from './backend'

export interface PlaybackSnapshot {
  device_id: string
  device_name: string
  track: unknown | null
  position_seconds: number
  duration_seconds: number
  is_playing: boolean
  volume: number
  shuffle: boolean
  repeat_mode: string
  updated_at: number
  /** Tracks queued after the current one. `undefined` means "unchanged". */
  queue?: unknown[]
}

export type RemoteCommand =
  | 'play'
  | 'pause'
  | 'next'
  | 'previous'
  | 'seek'
  | 'set_volume'
  | 'stop'
  | 'transfer'
  // Queue and mode changes. A passive device owns none of this state — the
  // owner republishes it a second later — so these have to travel rather than
  // be applied locally. Must stay in sync with ALLOWED in playback_sync.rs.
  | 'enqueue'
  | 'insert_next'
  | 'reorder_queue'
  | 'play_track'
  | 'set_shuffle'
  | 'set_repeat'

/** Matches STALE_AFTER_SECONDS in src-tauri/src/playback_sync.rs. */
export const STALE_AFTER_SECONDS = 30

const DEVICE_ID_KEY = 'omni_device_id'

/**
 * Stable per-browser-profile id.
 *
 * localStorage, not sessionStorage: reloading a tab should keep control of
 * playback rather than looking like a brand-new device.
 */
export function deviceId(): string {
  if (typeof localStorage === 'undefined') return 'unknown-device'
  let id = localStorage.getItem(DEVICE_ID_KEY)
  if (!id) {
    id = (globalThis.crypto?.randomUUID?.() ?? `dev-${Date.now()}-${Math.random()}`).toString()
    localStorage.setItem(DEVICE_ID_KEY, id)
  }
  return id
}

/** Human-readable name shown in the "playing on …" indicator. */
export function deviceName(): string {
  if (isTauri()) return 'Ứng dụng máy tính'
  if (typeof navigator === 'undefined') return 'Trình duyệt'
  const ua = navigator.userAgent
  if (/iPhone|iPad|iPod/.test(ua)) return 'iPhone/iPad'
  if (/Android/.test(ua)) return 'Android'
  if (/Macintosh/.test(ua)) return 'Trình duyệt (Mac)'
  if (/Windows/.test(ua)) return 'Trình duyệt (Windows)'
  return 'Trình duyệt'
}

export function isStale(snapshot: PlaybackSnapshot | null, nowSecs = Date.now() / 1000): boolean {
  if (!snapshot) return true
  return nowSecs - snapshot.updated_at > STALE_AFTER_SECONDS
}

/**
 * Whether this client should be mirroring rather than playing.
 *
 * A snapshot from another device only wins while it is fresh AND playing —
 * otherwise a paused or abandoned device would lock everyone else out.
 */
export function shouldMirror(
  snapshot: PlaybackSnapshot | null,
  selfId: string,
  nowSecs = Date.now() / 1000,
): boolean {
  if (!snapshot) return false
  if (snapshot.device_id === selfId) return false
  if (isStale(snapshot, nowSecs)) return false
  return snapshot.is_playing
}

/**
 * How long after taking playback over to ignore snapshots from other devices.
 *
 * The device we just took over from has already sent its next `is_playing:
 * true` snapshot by the time our `transfer` command reaches it. Without this
 * window that in-flight snapshot drags us straight back into mirroring, and
 * the player badge and play button flicker once per second.
 */
export const TAKEOVER_GRACE_MS = 3000

/** Cover URL wrappers that mean something only on the host that produced them. */
const HOST_COVER_PREFIXES = ['asset://localhost', 'omni://localhost']

/**
 * Reduce a cover URL to the underlying source, so it means the same thing on
 * every device.
 *
 * A snapshot crosses hosts. The desktop renders covers through `omni://`,
 * which no browser can load; a browser renders them through
 * `<origin>/api/file?path=…&token=…`, which additionally carries its own
 * bearer token. Neither form belongs on the wire — the file path does, and
 * each device re-resolves it locally.
 *
 * Remote `http(s):` and inline `data:` covers are already host-neutral and
 * pass through untouched.
 */
export function stripHostCoverPrefix(cover?: string | null): string | undefined {
  if (!cover) return undefined
  for (const prefix of HOST_COVER_PREFIXES) {
    if (cover.startsWith(prefix)) return decodeURIComponent(cover.slice(prefix.length))
  }
  const served = cover.match(/\/api\/file\?(?:.*&)?path=([^&]*)/)
  if (served) return decodeURIComponent(served[1])
  return cover
}

/** Minimal shape this module needs; the real `Track` has far more fields. */
interface CoverBearing {
  cover?: string
  rawCoverUrl?: string
  /** The database column, present on tracks that came straight from Rust. */
  cover_url?: string
}

/** The most trustworthy cover source on a track, in order of preference. */
function coverSource(track: CoverBearing): string | undefined {
  return (
    track.rawCoverUrl ||
    stripHostCoverPrefix(track.cover) ||
    stripHostCoverPrefix(track.cover_url)
  )
}

/** Rewrite a track for the wire: host-specific cover URLs become plain paths. */
export function toWireTrack<T extends CoverBearing>(
  track: T | null | undefined,
): (T & CoverBearing) | null {
  if (!track) return null
  const raw = coverSource(track)
  return { ...track, cover: raw, rawCoverUrl: raw }
}

/**
 * Rewrite a track that arrived from another device so its cover loads here.
 *
 * `resolve` is injected rather than imported to keep this module free of any
 * dependency on the audio bridge (which already imports this one).
 */
export function fromWireTrack<T extends CoverBearing>(
  track: T | null | undefined,
  resolve: (cover?: string | null) => string | undefined,
): (T & CoverBearing) | null {
  if (!track) return null
  const raw = coverSource(track)
  return { ...track, cover: resolve(raw), rawCoverUrl: raw }
}

export async function publishSnapshot(snapshot: Omit<PlaybackSnapshot, 'updated_at'>) {
  try {
    await call('publish_playback_state', { snapshot })
  } catch (e) {
    // Sync is best-effort: losing it must never break local playback.
    console.warn('publish playback state failed:', e)
  }
}

export async function fetchSnapshot(): Promise<PlaybackSnapshot | null> {
  try {
    return (await call<PlaybackSnapshot | null>('get_playback_state')) ?? null
  } catch (e) {
    console.warn('fetch playback state failed:', e)
    return null
  }
}

/**
 * Ask another device to do something.
 *
 * `targetDeviceId` names the device explicitly. A hand-off must: by the time
 * the server dispatches, the taking-over device may already have published
 * itself as the owner, and the command would come straight back to it.
 */
export async function sendRemote(
  command: RemoteCommand,
  value?: number,
  targetDeviceId?: string,
  payload?: unknown,
) {
  try {
    await call('send_remote_command', {
      command,
      value: value ?? null,
      fromDeviceId: deviceId(),
      targetDeviceId: targetDeviceId ?? null,
      // Anything a number cannot carry: the track to queue, the new order.
      payload: payload ?? null,
    })
  } catch (e) {
    console.warn('remote command failed:', e)
  }
}
