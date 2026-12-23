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
import { call, isTauri, subscribe } from './backend'
import { safeLocalGet, safeLocalSet, safeSessionGet, safeSessionSet } from './storage'
import { safeRandomUuid } from './uuid'
import { normalizeTrack, stripHostCoverPrefix } from './trackNormalize'

export { stripHostCoverPrefix }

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
  /** Server-stamped monotonic wall clock (milliseconds) when published. */
  updated_at_ms?: number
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
  | 'mute'
  | 'unmute'
  | 'set_crossfade'
  | 'transfer'
  // Queue and mode changes. A passive device owns none of this state — the
  // owner republishes it a second later — so these have to travel rather than
  // be applied locally. Must stay in sync with ALLOWED in playback_sync.rs.
  | 'enqueue'
  | 'insert_next'
  | 'reorder_queue'
  | 'clear_queue'
  | 'remove_queue_index'
  | 'play_track'
  | 'set_shuffle'
  | 'set_repeat'
  | 'apply_eq_preset'
  | 'set_eq_band'
  | 'reset_eq'
  | 'set_auto_eq'

/** Matches STALE_AFTER_SECONDS in src-tauri/src/playback_sync.rs. */
export const STALE_AFTER_SECONDS = 30

const DEVICE_ID_KEY = 'omni_device_id'
const TAB_INSTANCE_ID_KEY = 'omni_tab_instance_id'
let memoryDeviceId: string | null = null
let memoryTabInstanceId: string | null = null

/**
 * Stable per-browser-profile id.
 *
 * localStorage, not sessionStorage: reloading a tab should keep control of
 * playback rather than looking like a brand-new device. Private/restricted
 * storage safely falls back to a stable in-memory UUID.
 */
export function deviceId(): string {
  const existing = safeLocalGet(DEVICE_ID_KEY)
  if (existing) {
    memoryDeviceId = existing
    return existing
  }
  const id = safeRandomUuid()
  safeLocalSet(DEVICE_ID_KEY, id)
  if (safeLocalGet(DEVICE_ID_KEY) === id) {
    memoryDeviceId = id
    return id
  }
  if (!memoryDeviceId) {
    memoryDeviceId = id
  }
  return memoryDeviceId
}

/** Per-tab session id stored in sessionStorage with an in-memory fallback. */
export function tabInstanceId(): string {
  const existing = safeSessionGet(TAB_INSTANCE_ID_KEY)
  if (existing) {
    memoryTabInstanceId = existing
    return existing
  }
  const id = memoryTabInstanceId ?? safeRandomUuid()
  memoryTabInstanceId = id
  safeSessionSet(TAB_INSTANCE_ID_KEY, id)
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

let guestMode = false

export function setGuestMode(guest: boolean): void {
  guestMode = guest
}

export function isGuestMode(): boolean {
  return guestMode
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
  if (guestMode) return false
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
  const resolved = { ...track, cover: resolve(raw), rawCoverUrl: raw }
  return normalizeTrack(resolved) as (T & CoverBearing)
}

let roomSyncActive = false
let roomMembershipActive = false

export type RoomMediaAction = 'play' | 'pause' | 'toggle' | 'next' | 'previous'

export interface RoomPlaybackCoordinator {
  onPersonalPlay: () => Promise<void> | void
  onMediaAction?: (action: RoomMediaAction) => boolean
  onVolumeChange?: (value: number) => boolean
  onMuteChange?: (muted: boolean) => boolean
  onRepeatModeChange?: (mode: 'off' | 'all' | 'one') => boolean
  isRoomMember?: () => boolean
}

let roomCoordinator: RoomPlaybackCoordinator | null = null
let roomMediaActionHandler: ((action: RoomMediaAction) => boolean) | null = null

export function setRoomPlaybackCoordinator(coordinator: RoomPlaybackCoordinator | null) {
  roomCoordinator = coordinator
}

export function getRoomPlaybackCoordinator(): RoomPlaybackCoordinator | null {
  return roomCoordinator
}

export function setRoomMediaActionHandler(handler: ((action: RoomMediaAction) => boolean) | null) {
  roomMediaActionHandler = handler
}

export function dispatchRoomMediaAction(action: RoomMediaAction): boolean {
  try {
    if (roomMediaActionHandler) {
      return roomMediaActionHandler(action)
    }
    if (roomCoordinator?.onMediaAction) {
      return roomCoordinator.onMediaAction(action)
    }
  } catch (e) {
    console.warn('[deviceSync] roomMediaActionHandler error:', e)
  }
  return false
}

export function dispatchRoomVolumeAction(value: number): boolean {
  try {
    if (roomCoordinator?.onVolumeChange) {
      return roomCoordinator.onVolumeChange(value)
    }
  } catch (e) {
    console.warn('[deviceSync] roomVolumeChange error:', e)
  }
  return false
}

export function dispatchRoomMuteAction(muted: boolean): boolean {
  try {
    if (roomCoordinator?.onMuteChange) {
      return roomCoordinator.onMuteChange(muted)
    }
  } catch (e) {
    console.warn('[deviceSync] roomMuteChange error:', e)
  }
  return false
}

export function dispatchRoomRepeatAction(mode: 'off' | 'all' | 'one'): boolean {
  try {
    if (roomCoordinator?.onRepeatModeChange) {
      return roomCoordinator.onRepeatModeChange(mode)
    }
  } catch (e) {
    console.warn('[deviceSync] roomRepeatModeChange error:', e)
  }
  return false
}

export function notifyPersonalPlaybackStarted() {
  if (roomCoordinator) {
    try {
      roomCoordinator.onPersonalPlay()
    } catch (e) {
      console.warn('[deviceSync] onPersonalPlay coordinator error:', e)
    }
  }
}

export function setRoomSyncActive(active: boolean) {
  roomSyncActive = active
}

export function isRoomSyncActive(): boolean {
  return roomSyncActive
}

export function setRoomMembershipActive(active: boolean) {
  roomMembershipActive = active
}

export function isRoomMembershipActive(): boolean {
  if (roomMembershipActive) return true
  try {
    return Boolean(roomCoordinator?.isRoomMember?.())
  } catch {
    return false
  }
}

export async function publishSnapshot(snapshot: Omit<PlaybackSnapshot, 'updated_at'>) {
  if (guestMode) return
  if (roomSyncActive) return
  if (isRoomMembershipActive()) return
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
 * Subscribe to SSE reconnect/lagged signals (`sse-resync`), browser `online`,
 * and `visibilitychange` (`visible`) with debounce so cross-device playback
 * and room sync recover automatically from sleep, tab backgrounding, or Wi-Fi drops.
 */
export function registerAutoResync(onResync: () => void, debounceMs = 250): () => void {
  let timer: ReturnType<typeof setTimeout> | null = null
  const schedule = () => {
    if (timer) clearTimeout(timer)
    timer = setTimeout(() => {
      timer = null
      onResync()
    }, debounceMs)
  }

  let unlistenSse: (() => void | Promise<void>) | null = null
  if (typeof subscribe === 'function') {
    try {
      const sub = subscribe('sse-resync', () => schedule())
      if (sub && typeof sub.then === 'function') {
        sub.then((u) => {
          unlistenSse = u
        }).catch(() => {})
      }
    } catch {}
  }

  const onOnline = () => schedule()
  const onVisibilityChange = () => {
    if (typeof document !== 'undefined' && document.visibilityState === 'visible') {
      schedule()
    }
  }

  if (typeof window !== 'undefined' && typeof window.addEventListener === 'function') {
    window.addEventListener('online', onOnline)
  }
  if (typeof document !== 'undefined' && typeof document.addEventListener === 'function') {
    document.addEventListener('visibilitychange', onVisibilityChange)
  }

  return () => {
    if (timer) {
      clearTimeout(timer)
      timer = null
    }
    try {
      unlistenSse?.()
    } catch {}
    if (typeof window !== 'undefined' && typeof window.removeEventListener === 'function') {
      window.removeEventListener('online', onOnline)
    }
    if (typeof document !== 'undefined' && typeof document.removeEventListener === 'function') {
      document.removeEventListener('visibilitychange', onVisibilityChange)
    }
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
      fromDeviceId: isTauri() ? 'desktop' : deviceId(),
      targetDeviceId: targetDeviceId ?? null,
      // Anything a number cannot carry: the track to queue, the new order.
      payload: payload ?? null,
    })
  } catch (e) {
    console.warn('remote command failed:', e)
  }
}
