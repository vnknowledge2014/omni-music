import { call, decideAndResumeGapApproval, subscribe, fileUrl, isTauri } from './backend'
import * as backendMod from './backend'
import { safeLocalGet, safeLocalSet } from './storage'
import { WebAudioPlayer, isAbortError } from './webAudio'
import * as webAudioMod from './webAudio'
import { askHuman } from './dialogs.svelte.ts'
import {
  deviceId,
  deviceName,
  fetchSnapshot,
  publishSnapshot,
  sendRemote,
  shouldMirror,
  isStale,
  type PlaybackSnapshot,
  TAKEOVER_GRACE_MS,
  toWireTrack,
  fromWireTrack,
  isRoomSyncActive,
  notifyPersonalPlaybackStarted,
  isGuestMode,
  setGuestMode,
} from './deviceSync'
import * as deviceSyncMod from './deviceSync'

type RoomMediaKeyAction = 'play' | 'pause' | 'toggle' | 'next' | 'previous'

function optionalExport<T>(mod: unknown, key: string): T | undefined {
  try {
    return (mod as Record<string, unknown>)?.[key] as T | undefined
  } catch {
    return undefined
  }
}

function isInRoomMembership(): boolean {
  const fn = optionalExport<() => boolean>(deviceSyncMod, 'isRoomMembershipActive')
  if (typeof fn === 'function') return fn()
  const getCoord = optionalExport<() => { isRoomMember?: () => boolean } | null>(
    deviceSyncMod,
    'getRoomPlaybackCoordinator',
  )
  try {
    return Boolean(getCoord?.()?.isRoomMember?.())
  } catch {
    return false
  }
}

function hasPendingRoomInvite(): boolean {
  const fn = optionalExport<() => string | null>(backendMod, 'peekPendingRoomId')
  if (typeof fn !== 'function') return false
  try {
    return Boolean(fn())
  } catch {
    return false
  }
}

function dispatchRoomMedia(action: RoomMediaKeyAction): boolean {
  const fn = optionalExport<(a: RoomMediaKeyAction) => boolean>(
    deviceSyncMod,
    'dispatchRoomMediaAction',
  )
  if (typeof fn === 'function') return fn(action)
  const getCoord = optionalExport<
    () => { onMediaAction?: (a: RoomMediaKeyAction) => boolean } | null
  >(deviceSyncMod, 'getRoomPlaybackCoordinator')
  try {
    return Boolean(getCoord?.()?.onMediaAction?.(action))
  } catch {
    return false
  }
}

function dispatchRoomVolume(value: number): boolean {
  const fn = optionalExport<(v: number) => boolean>(
    deviceSyncMod,
    'dispatchRoomVolumeAction',
  )
  if (typeof fn === 'function') return fn(value)
  const getCoord = optionalExport<
    () => { onVolumeChange?: (v: number) => boolean } | null
  >(deviceSyncMod, 'getRoomPlaybackCoordinator')
  try {
    return Boolean(getCoord?.()?.onVolumeChange?.(value))
  } catch {
    return false
  }
}

function dispatchRoomMute(muted: boolean): boolean {
  const fn = optionalExport<(m: boolean) => boolean>(
    deviceSyncMod,
    'dispatchRoomMuteAction',
  )
  if (typeof fn === 'function') return fn(muted)
  const getCoord = optionalExport<
    () => { onMuteChange?: (m: boolean) => boolean } | null
  >(deviceSyncMod, 'getRoomPlaybackCoordinator')
  try {
    return Boolean(getCoord?.()?.onMuteChange?.(muted))
  } catch {
    return false
  }
}

function dispatchRoomRepeat(mode: 'off' | 'all' | 'one'): boolean {
  const fn = optionalExport<(m: 'off' | 'all' | 'one') => boolean>(
    deviceSyncMod,
    'dispatchRoomRepeatAction',
  )
  if (typeof fn === 'function') return fn(mode)
  const getCoord = optionalExport<
    () => { onRepeatModeChange?: (m: 'off' | 'all' | 'one') => boolean } | null
  >(deviceSyncMod, 'getRoomPlaybackCoordinator')
  try {
    return Boolean(getCoord?.()?.onRepeatModeChange?.(mode))
  } catch {
    return false
  }
}
import { getDownloadQuality, getAutoFixMetadata } from './settingsState.svelte.ts'
import { authState } from './authState.svelte'
import {
  dedupeByRecording,
  recordingKey,
  sameRecording,
  takeNextDistinct,
  videoIdOf,
} from './recordingIdentity'

/**
 * How much of the upcoming queue travels with a snapshot.
 *
 * Enough for a hand-off to continue the same session, small enough that the
 * payload stays sane.
 */
const QUEUE_SYNC_LIMIT = 50
import { i18n } from './i18n/index.svelte.ts'
import { toasts } from './toastState.svelte.ts'

import {
  formatDuration,
  parseDurationSeconds,
  normalizeTrack,
  plausibleDuration,
  stripHostCoverPrefix,
  type Track,
} from './trackNormalize'

export type YoutubePlaybackMode = 'single' | 'playlist' | 'mix'

export {
  formatDuration,
  parseDurationSeconds,
  normalizeTrack,
  plausibleDuration,
  type Track,
}

/**
 * Pure, testable decision for whether an agent action addressed to `target`
 * belongs to this device. Exported so the routing rule is covered by unit
 * tests and cannot drift when `selfDeviceId` changes between Tauri (`desktop`)
 * and browser (`deviceId()`) hosts.
 */
export function isAgentActionForSelf(
  selfDeviceId: string,
  target?: string | null,
  isMirroring = false,
): boolean {
  if (target) return target === selfDeviceId
  return !isMirroring
}

export function resolveCoverUrl(coverUrl?: string | null): string | undefined {
  const normalized = stripHostCoverPrefix(coverUrl);
  if (!normalized) return undefined;
  if (
    normalized.startsWith('http://') ||
    normalized.startsWith('https://') ||
    normalized.startsWith('data:') ||
    normalized.startsWith('blob:')
  ) {
    return normalized;
  }
  try {
    return fileUrl(normalized);
  } catch (e) {
    return normalized;
  }
}

export function mapRustTrack(t: any): Track {
  const rawCover = stripHostCoverPrefix(t.cover || t.cover_url || t.coverUrl);
  return normalizeTrack({
    ...t,
    cover: resolveCoverUrl(rawCover),
    rawCoverUrl: rawCover,
    file_path: t.file_path || t.filePath,
    source_type: t.source_type || t.sourceType || 'file',
    video_id: t.video_id || t.videoId,
    is_favorite: t.is_favorite || t.isFavorite || false,
    play_count: t.play_count || t.playCount || 0,
    genre: t.genre,
  }) as Track;
}


/**
 * Error handling policy for backend audio commands.
 *
 * `reportAudioError` is for failures the user WILL notice (playback did not
 * pause, the EQ slider did nothing) — those get a toast, deduplicated by
 * message so a 10-band EQ batch produces one notification, not ten.
 *
 * `silentAudioError` is for genuinely best-effort calls where a failure has no
 * effect the user can act on (OS media-control metadata, background
 * fingerprinting, play-count statistics). Those stay console-only on purpose.
 */
function reportAudioError(action: string) {
  return (e: unknown) => {
    console.warn(`Audio command failed (${action}):`, e)
    toasts.error(i18n.t('player.action_failed', { action }))
  }
}

function silentAudioError(what: string) {
  return (e: unknown) => {
    console.warn(`[best-effort] ${what} failed:`, e)
  }
}


/**
 * Audio command router.
 *
 * Tauri host  -> the Rust engine plays on the desktop's speakers.
 * Browser host -> a local Web Audio graph plays on THIS device.
 *
 * Both expose the same command names, so the state machine above does not
 * need to know which host it is running in.
 */
function isAutoplayBlockedSafe(err: unknown): boolean {
  const fn = optionalExport<(e: unknown) => boolean>(webAudioMod, 'isAutoplayBlockedError')
  if (typeof fn === 'function') return fn(err)
  if (!err) return false
  if (typeof err === 'object' && (err as { name?: string }).name === 'NotAllowedError') return true
  const msg = String((err as { message?: string })?.message || err).toLowerCase()
  return msg.includes('notallowederror') || msg.includes('user gesture')
}

function createAudioBridge(cb: {
  onPosition: (s: number, playing: boolean) => void
  onDuration: (s: number) => void
  onEnded: () => void
  onError: (m: string) => void
  onAutoplayBlocked?: (m: string) => void
}) {
  const web = isTauri() ? null : new WebAudioPlayer(cb)

  return {
    /** True when playback happens in this browser rather than on the desktop. */
    isLocalWeb: web !== null,
    unlockSync() {
      ;(web as { unlockSync?: () => void } | null)?.unlockSync?.()
    },
    /** `startAt` starts the track there instead of at 0:00. */
    async play(filePath: string, crossfadeDuration: number, startAt = 0, playGen?: number) {
      if (web) {
        await web.play(filePath, startAt)
        return null
      }
      return call<{ file_path: string; local_track_id: string } | null>('audio_play', {
        filePath,
        crossfadeDuration,
        startOffset: startAt,
        ...(playGen !== undefined ? { playGen } : {}),
      })
    },
    pause() {
      if (web) return web.pause()
      return call('audio_pause')
    },
    stop() {
      if (web) return web.stop()
      return call('audio_stop')
    },
    resume() {
      if (web) {
        if (!web.hasLoadedSource()) return Promise.reject(new Error('No audio source loaded'))
        return web.resume()
      }
      return call('audio_resume')
    },
    seek(seconds: number) {
      if (web) return web.seek(seconds)
      return call('audio_seek', { seconds })
    },
    setVolume(value: number) {
      if (web) return web.setVolume(value)
      return call('audio_set_volume', { value })
    },
    setEqBand(index: number, gain: number) {
      if (web) return web.setEqBand(index, gain)
      return call('audio_set_eq_band', { index, gain })
    },
  }
}

function createAudioState() {
  /** Currently loaded track, or null when nothing is selected. */
  let currentTrack: Track | null = $state(null)
  /** Whether playback is actively requested. */
  let isPlaying = $state(false)
  let pendingAudioPlay: Promise<void> | null = null
  /** Monotonic token bumped on every new play/pause/transfer so stale play() promises cannot overwrite state. */
  let playGeneration = 0
  /** Minimum native engine playGen still accepted for `audio-position` updates. */
  let minAcceptedPlayGen = 0
  /** Volume level from 0–100. */
  let volume = $state(80)
  /** Saved volume to restore after unmuting. */
  let previousVolume = $state<number>(80)
  let upgradeToastMessage = $state<string | null>(null)
  /** Crossfade duration in seconds. */
  let crossfadeDuration = $state(parseInt(safeLocalGet('crossfadeDuration') || '0', 10))
  /** Flag to prevent multiple auto-advances per track. */
  let hasAutoAdvanced = $state(false)
  /** Whether the current playback has already been counted in play history. */
  let hasCountedPlay = $state(false)
  /** Current playback position in seconds. */
  let currentTime = $state(0)
  /** Duration of the loaded track in seconds. */
  let duration = $state(0)
  /** Original sequence of tracks. */
  let baseQueue: Track[] = $state([])
  /** In-memory reference to loaded library tracks so roomSync avoids redundant get_tracks RPCs. */
  let libraryTracks: Track[] = $state([])
  /** Tracks that have been played recently (for Previous navigation). */
  let playbackHistory: Track[] = $state([])
  /** Tracks that are coming up next. */
  let unplayed: Track[] = $state([])

  /**
   * `video_id -> local track id` for every stream the fingerprint worker has
   * matched. This is what lets the queue tell three uploads of one master
   * apart from three different songs.
   */
  const streamMatches = new Map<string, string>()
  /**
   * Recordings already heard in this pass of the queue.
   *
   * Cleared whenever a new queue is set or the queue wraps, so repeat still
   * repeats — it only ever suppresses a *second* copy within one pass.
   */
  const playedRecordings = new Set<string>()
  /**
   * Identity of what is playing right now.
   *
   * Held apart from the set because a fingerprint can rename the playing
   * track's recording mid-play, and the track must never be mistaken for a
   * repeat of itself.
   */
  let currentRecording: string | null = null
  /** Whether the current track was reached by auto-advance, not by a click. */
  let startedByAutoAdvance = false

  /** Shuffle mode enabled. */
  let isShuffle = $state(false)
  /** Repeat mode: none, all, one. */
  let repeatMode: 'none' | 'all' | 'one' = $state('none')
  /** Active YouTube playback mode: single video, static playlist, or dynamic radio mix. */
  let activePlaybackMode: YoutubePlaybackMode = $state('single')
  let activeCollectionTitle: string | null = $state(null)
  let activeMixSeedId: string | null = $state(null)
  let isRefillingMix = false
  /** True once enough metadata has loaded to know the duration. */
  let isReady = $state(false)
  /** True if the track has actually been loaded into the backend engine. */
  let isEngineLoaded = $state(false)
  /** Last playback error message, or null when healthy. */
  let error: string | null = $state(null)
  /** True when Web Audio / browser autoplay blocked Personal playback until next user gesture. */
  let autoplayBlocked = $state(false)
  let removePersonalUnlockListeners: (() => void) | null = null
  /** One-shot resume position (seconds) set only during session restore. */
  let pendingResumePos: number | null = $state(null)
  /** Remembers whether Personal playback was actively playing right before switching to Room. */
  let wasPlayingBeforeRoom = $state(false)

  // EQ state (kept in frontend for UI reactivity; actual processing is in Rust)
  const eqFrequencies = [32, 64, 125, 250, 500, 1000, 2000, 4000, 8000, 16000]
  let eqBands: number[] = $state([0, 0, 0, 0, 0, 0, 0, 0, 0, 0])
  let activePreset: string | null = $state(null)
  let autoEqEnabled = $state(false)
  
  let isBuffering = $state(false)
  /**
   * How far the YouTube download has got, 0–100, or null when unknown.
   *
   * Nothing plays until the whole file has arrived and been transcoded — 19
   * seconds for a five-minute track on a fast line — and until now the player
   * showed only three dots for the entire wait.
   */
  let bufferProgress = $state<number | null>(null)

  // ── Cross-device playback (Spotify-Connect style) ───────────────────
  /** Snapshot of whichever device is currently making sound. */
  let remoteSnapshot: PlaybackSnapshot | null = $state(null)
  /** Monotonic counter invalidating in-flight fetchSnapshot() calls superseded by newer SSE/state transitions. */
  let remoteSnapshotEpoch = 0
  /** True when ANOTHER device is playing, so this one only mirrors. */
  let isMirroring = $state(false)
  /** When this device last claimed playback, for the in-flight-snapshot grace window. */
  let takeoverAt = 0
  /**
   * Device we last took playback from, until it admits it stopped.
   *
   * The three-second grace window was not enough on its own: a device that
   * never honoured the hand-off — an old build, a dropped event, a client that
   * was already mirroring when the `transfer` arrived — keeps publishing
   * "I am playing" once a second, and the first of those to land after the
   * window dragged the taker back into mirror mode, which pauses it. Playback
   * then stopped on every device at once.
   */
  let relinquishedDevice: string | null = null
  /** Queue signature at the last publish, so position ticks stay small. */
  let publishedQueueSig = ''

  /**
   * Identity of the upcoming queue, sensitive to order.
   *
   * Length plus first and last id missed every reorder of the middle, so a
   * drag-and-drop never travelled: the snapshot said "queue unchanged" and
   * other devices kept the old order. FNV-1a over every id is still one cheap
   * pass per publish.
   */
  function queueSignature(): string {
    let h = 0x811c9dc5
    for (const t of unplayed) {
      const id = String(t?.id ?? '')
      for (let i = 0; i < id.length; i++) {
        h = Math.imul(h ^ id.charCodeAt(i), 0x01000193)
      }
      // Separator, so ['ab','c'] and ['a','bc'] cannot collide.
      h = Math.imul(h ^ 0x1f, 0x01000193)
    }
    return `${unplayed.length}:${(h >>> 0).toString(16)}`
  }
  const selfDeviceId = isTauri() ? 'desktop' : deviceId()
  const selfDeviceName = deviceName()
  let lastPublishAt = 0

  function disarmPersonalGestureUnlock() {
    if (removePersonalUnlockListeners) {
      try {
        removePersonalUnlockListeners()
      } catch {}
      removePersonalUnlockListeners = null
    }
  }

  function armPersonalGestureUnlock() {
    if (isTauri() || typeof window === 'undefined' || removePersonalUnlockListeners) return
    const onGesture = (event: Event) => {
      const target = event.target as { closest?: (sel: string) => unknown } | null
      if (target && typeof target.closest === 'function' && target.closest('[data-no-room-unlock]')) {
        return
      }
      if (!autoplayBlocked) {
        disarmPersonalGestureUnlock()
        return
      }
      void unlockPersonalAudio()
    }
    const events: Array<keyof WindowEventMap> = ['pointerdown', 'keydown', 'touchstart']
    for (const ev of events) {
      window.addEventListener(ev, onGesture, { capture: true })
    }
    removePersonalUnlockListeners = () => {
      for (const ev of events) {
        window.removeEventListener(ev, onGesture, { capture: true })
      }
    }
  }

  async function unlockPersonalAudio(): Promise<boolean> {
    disarmPersonalGestureUnlock()
    audio.unlockSync()
    autoplayBlocked = false
    error = null
    if (isRoomSyncActive() || isMirroring || !currentTrack?.file_path) {
      return false
    }
    if (currentTime > 0 && pendingResumePos == null) {
      pendingResumePos = currentTime
    }
    isPlaying = true
    startedByAutoAdvance = false
    applyTrackAndPlayState()
    publishState(true)
    return true
  }

  /**
   * In browser mode the position/duration/ended signals come from the local
   * Web Audio element rather than from Rust events, so they are wired here.
   */
  const audio = createAudioBridge({
    onPosition: (pos, playing) => {
      if (isRoomSyncActive()) return
      if (pendingAudioPlay && !playing) return
      currentTime = pos
      if (currentTrack) isPlaying = playing
      if (playing) {
        if (error) error = null
        if (autoplayBlocked) {
          autoplayBlocked = false
          disarmPersonalGestureUnlock()
        }
      }
      // Only the WebAudioPlayer reaches this callback, and publishState is
      // throttled to 1/s. Without it a browser that owns playback never
      // refreshes its snapshot, which goes stale after 30s and drops every
      // other device out of mirroring while it is still audible.
      publishState()
    },
    onDuration: (d) => {
      if (isRoomSyncActive()) return
      const plausible = plausibleDuration(d)
      if (plausible > 0) {
        duration = plausible
        if (error) error = null
      }
      isBuffering = false
      isReady = true
      // The snapshot published at track change carried duration 0; correct it.
      publishState(true)
    },
    onEnded: () => {
      // A mirroring device or active Room source must not advance Personal's queue.
      if (isRoomSyncActive() || isMirroring) return
      if (!currentTrack) return
      markCurrentPlayed()
      playNext(true)
    },
    onError: (m) => {
      error = m
      isBuffering = false
      isPlaying = false
    },
    onAutoplayBlocked: () => {
      if (isRoomSyncActive() || isMirroring) return
      isBuffering = false
      isPlaying = false
      autoplayBlocked = true
      error = null
      armPersonalGestureUnlock()
    },
  })

  /**
   * Push our state so other devices can mirror it. Throttled: position ticks
   * ~4x/second and every push is a broadcast to every connected client.
   */
  function publishState(force = false) {
    if (isGuestMode() || !authState.canPlayback) return
    if (isMirroring || isRoomSyncActive()) return
    if (isInRoomMembership()) return
    const now = Date.now()
    if (!force && now - lastPublishAt < 1000) return
    lastPublishAt = now
    const sig = queueSignature()
    const sendQueue = force || sig !== publishedQueueSig
    publishSnapshot({
      device_id: selfDeviceId,
      device_name: selfDeviceName,
      // Host-specific cover URLs (and the browser's bearer token inside them)
      // must not travel to other devices.
      track: toWireTrack(currentTrack),
      position_seconds: currentTime,
      duration_seconds: duration,
      is_playing: isPlaying,
      volume,
      shuffle: isShuffle,
      repeat_mode: repeatMode,
      // Send the queue only when it changed. Omitting it means "unchanged" —
      // Rust carries the previous one forward — so the once-a-second position
      // updates do not ship the whole queue every time.
      queue: sendQueue ? unplayed.slice(0, QUEUE_SYNC_LIMIT).map(toWireTrack) : undefined,
    })
    if (sendQueue) publishedQueueSig = sig
  }

  /**
   * Tell whoever is currently playing to stop, and ignore their in-flight
   * snapshots while the command travels.
   */
  function relinquishRemote(targetDeviceId?: string) {
    sendRemote('transfer', undefined, targetDeviceId)
    takeoverAt = Date.now()
    relinquishedDevice = targetDeviceId ?? null
  }

  /**
   * Stop mirroring and keep the owner's last known position as our own.
   *
   * Without this the player kept the mirrored `isPlaying: true` and its frozen
   * position after the other device paused or vanished: a play button that
   * claimed to be playing, and a Play that restarted the track from 0:00.
   */
  function releaseMirror(last: PlaybackSnapshot | null) {
    remoteSnapshotEpoch++
    isMirroring = false
    isPlaying = false
    isEngineLoaded = false
    const isUnplayableStub =
      Boolean(currentTrack) && !currentTrack?.file_path && !currentTrack?.video_id
    if ((last && last.track === null) || isUnplayableStub) {
      currentTrack = null
      currentTime = 0
      duration = 0
      isReady = false
      pendingResumePos = null
      persistState()
      return
    }
    if (last) {
      currentTime = last.position_seconds
      const lastDuration = plausibleDuration(last.duration_seconds)
      if (lastDuration > 0) {
        duration = lastDuration
        isReady = true
      }
      pendingResumePos = last.position_seconds > 0 ? last.position_seconds : null
    }
  }

  /**
   * Drop out of mirror mode when the active device stops reporting.
   *
   * Mirroring was only ever re-evaluated on an *incoming* snapshot, so a device
   * that closed its tab or went to sleep left every other client showing
   * "playing on <device>" forever — with dead transport buttons, because the
   * remote commands they send are dropped for want of a fresh owner.
   */
  const mirrorWatchdog = setInterval(() => {
    if (!isMirroring) return
    if (!isStale(remoteSnapshot)) return
    releaseMirror(remoteSnapshot)
  }, 5000)
  // A browser ignores this; under Node (the test runner imports this module and
  // builds the singleton) an un-unref'd interval keeps the process alive forever.
  ;(mirrorWatchdog as unknown as { unref?: () => void })?.unref?.()
  if (typeof window !== 'undefined') {
    window.addEventListener('beforeunload', () => {
      clearInterval(mirrorWatchdog)
    }, { once: true })
  }

  /**
   * Tell the OS this device is no longer the player.
   *
   * macOS routes the media keys and its own "something else started playing"
   * pauses to whoever last claimed Now Playing. A mirroring device that keeps
   * the claim receives those events and, having no local audio to stop,
   * forwards them to the device that *is* playing.
   */
  function releaseOsPlayback() {
    if (isTauri()) {
      call('update_os_playback_state', { playing: false }).catch(silentAudioError('OS playback state'))
    } else if (typeof navigator !== 'undefined' && 'mediaSession' in navigator) {
      try {
        navigator.mediaSession.playbackState = 'none'
      } catch { /* not every engine allows the assignment */ }
    }
  }

  function isStaleOutOfOrderSnapshot(
    incoming: PlaybackSnapshot,
    current: PlaybackSnapshot | null,
  ): boolean {
    if (!current) return false
    const inMs = typeof incoming.updated_at_ms === 'number' ? incoming.updated_at_ms : 0
    const curMs = typeof current.updated_at_ms === 'number' ? current.updated_at_ms : 0
    if (inMs > 0 && curMs > 0) {
      return inMs < curMs
    }
    if (
      typeof incoming.updated_at === 'number' &&
      typeof current.updated_at === 'number' &&
      incoming.updated_at > 0 &&
      current.updated_at > 0
    ) {
      return incoming.updated_at < current.updated_at
    }
    return false
  }

  /** Adopt another device's state for display without starting local audio. */
  function applyRemoteSnapshot(snap: PlaybackSnapshot) {
    if (isGuestMode()) return
    if (isRoomSyncActive()) return
    if (isInRoomMembership()) return
    if (hasPendingRoomInvite()) return
    if (isStaleOutOfOrderSnapshot(snap, remoteSnapshot)) {
      return
    }
    // A snapshot the other device sent before it heard our `transfer` would
    // otherwise pull us straight back into mirroring. Only *that* device is
    // muted, though: the window used to drop every snapshot, so a third device
    // that legitimately took over during those three seconds was ignored and
    // this one kept playing alongside it.
    const inTakeoverGrace = Date.now() - takeoverAt < TAKEOVER_GRACE_MS
    if (inTakeoverGrace && (!relinquishedDevice || snap.device_id === relinquishedDevice)) {
      console.info('[omni-sync] snapshot ignored (takeover grace) from', snap.device_name,
        'is_playing =', snap.is_playing)
      return
    }
    // The device we took over from must PROVE it stopped, not merely keep
    // repeating that it is playing, before it can pull us back into mirroring.
    if (snap.device_id === relinquishedDevice) {
      if (!snap.is_playing) {
        relinquishedDevice = null
      } else if (isPlaying) {
        console.info('[omni-sync] ignoring "still playing" from the device we took over from',
          snap.device_name)
        return
      }
    }
    const previousOwner = isMirroring ? remoteSnapshot?.device_id : undefined
    remoteSnapshotEpoch++
    remoteSnapshot = snap
    const mirroring = shouldMirror(snap, selfDeviceId)
    // Only transitions: a snapshot lands once a second and logging every one
    // buries the interesting lines.
    if (mirroring !== isMirroring) {
      console.info('[omni-sync] snapshot from', snap.device_name, {
        is_playing: snap.is_playing,
        pos: snap.position_seconds,
        dur: snap.duration_seconds,
        willMirror: mirroring,
        wasMirroring: isMirroring,
      })
    }
    if (!mirroring) {
      // The device we were mirroring just stopped. Returning here without
      // adopting its final state left this player claiming to play, frozen at
      // whatever position it had mirrored — and a later Play resumed our own
      // engine, which still held a different track.
      if (isMirroring && snap.device_id === previousOwner) releaseMirror(snap)
      isMirroring = false
      return
    }
    // Entering mirror mode: silence anything this device was playing so two
    // devices never produce sound at once.
    if (!isMirroring) {
      isMirroring = true
      minAcceptedPlayGen = ++playGeneration
      // Our own engine no longer holds what this player is showing, so the next
      // Play must reload the track rather than resume() whatever is still
      // loaded — that used to start a different song than the one on screen.
      isEngineLoaded = false
      audio.stop()
      // Hand Now Playing back to the OS. A device that still claims it keeps
      // receiving the media keys and macOS's own arbitration pauses — which is
      // how a passive device ended up telling the active one to stop.
      releaseOsPlayback()
    }
    // The sending device's cover URL is meaningless here; rebuild it locally.
    if (snap.track) {
      currentTrack = normalizeTrack(
        fromWireTrack(snap.track as Track, resolveCoverUrl),
        snap.duration_seconds,
      ) as Track
    }
    // Adopt the owner's queue so the up-next list is truthful, and so this
    // device continues the same session however it later becomes active.
    // Only on a real array: `undefined` means "unchanged", not "empty".
    if (Array.isArray(snap.queue)) {
      unplayed = snap.queue
        .map((t) => normalizeTrack(fromWireTrack(t as Track, resolveCoverUrl)))
        .filter(Boolean) as Track[]
      baseQueue = currentTrack ? [currentTrack, ...unplayed] : unplayed
      publishedQueueSig = ''
    }
    currentTime = snap.position_seconds
    // The owner publishes duration 0 for the instant between starting a track
    // and the engine reporting its length. Adopting that zero blanked the
    // progress bar on every mirroring device once per song.
    const snapDuration = plausibleDuration(snap.duration_seconds)
    if (snapDuration > 0) {
      duration = snapDuration
      isReady = true
    }
    isPlaying = snap.is_playing
    isShuffle = snap.shuffle
    repeatMode = (snap.repeat_mode as typeof repeatMode) || 'none'
  }

  subscribe<PlaybackSnapshot>('playback-state', (e) => {
    if (isGuestMode() || !e.payload || e.payload.device_id === selfDeviceId) return
    applyRemoteSnapshot(e.payload)
  })

  // Remote transport commands are executed ONLY by the active device.
  subscribe<{
    command: string
    value: number | null
    payload: {
      track?: unknown
      ids?: string[]
      mode?: string
      preset?: string
      name?: string
      band?: number
      index?: number
      gain?: number
      enabled?: boolean
      seconds?: number
      value?: number
    } | null
    target_device_id: string
    from_device_id: string
  }>(
    'playback-remote-command',
    (e) => {
      const { command, value, payload, target_device_id, from_device_id } = e.payload ?? ({} as never)
      // Never obey our own command. The server routes by whoever owns the
      // snapshot, and `takeOverPlayback` publishes at the same moment it sends
      // `transfer` — losing that race made this device the target of its own
      // hand-off, so it paused itself mid-`play()` and the browser reported
      // "The play() request was interrupted by a new load request".
      console.info('[omni-sync] remote command', command, {
        forMe: target_device_id === selfDeviceId,
        fromSelf: from_device_id === selfDeviceId,
        isMirroring,
        isPlaying,
      })
      if (from_device_id && from_device_id === selfDeviceId) return
      // Rust now always addresses a concrete device, so an unmatched target is
      // never "for everyone".
      if (target_device_id !== selfDeviceId) return
      // `transfer` is handled BEFORE the mirroring guard. The taker's snapshot
      // and its `transfer` are two independent requests, and when the snapshot
      // won the race this device had already become a mirror — so the hand-off
      // was dropped here, leaving it convinced it was still playing.
      if (command === 'transfer') {
        minAcceptedPlayGen = ++playGeneration
        isPlaying = false
        // Whatever our engine holds is no longer what this player shows.
        isEngineLoaded = false
        // Remember where we were. Clearing `isEngineLoaded` sends the next
        // Play down the full load path, which starts at 0 unless something
        // supplies a resume point — so pressing Play here after handing off
        // restarted the song. `releaseMirror` does the same for the other way
        // out of passive mode.
        pendingResumePos = currentTime > 0 ? currentTime : null
        audio.stop()
        if (isTauri()) {
          call('update_os_playback_state', { playing: false }).catch(silentAudioError('OS playback state'))
        }
        if (!isMirroring) publishState(true)
        return
      }
      if (isMirroring) return
      switch (command) {
        case 'play':
          if (!isPlaying) togglePlay()
          break
        case 'pause':
          if (isPlaying) togglePlay()
          break
        case 'next':
          playNext()
          break
        case 'prev':
        case 'previous':
          playPrevious()
          break
        case 'seek':
          if (value != null) seek(value)
          break
        case 'set_volume':
          if (value != null) setVolume(value)
          break
        case 'stop':
          if (isPlaying) togglePlay()
          seek(0)
          break
        case 'mute':
          if (volume > 0) toggleMute()
          break
        case 'unmute':
          if (volume === 0) toggleMute()
          break
        case 'set_crossfade': {
          const cf =
            value ??
            (typeof payload?.seconds === 'number'
              ? payload.seconds
              : typeof payload?.value === 'number'
                ? payload.value
                : null)
          if (cf != null) setCrossfadeDuration(cf)
          break
        }
        // ── queue and mode changes from a passive device ──────────────
        case 'enqueue': {
          const t = wireTrack(payload?.track)
          if (t) enqueueLocal(t)
          break
        }
        case 'insert_next': {
          const t = wireTrack(payload?.track)
          if (t) insertNextLocal(t)
          break
        }
        case 'reorder_queue':
          if (payload?.ids) applyQueueOrder(payload.ids)
          break
        case 'clear_queue':
          unplayed = []
          baseQueue = currentTrack ? [currentTrack] : []
          persistState()
          break
        case 'remove_queue_index': {
          const rawIdx = value ?? (typeof payload?.index === 'number' ? payload.index : null)
          if (rawIdx != null) {
            const idx = Math.trunc(rawIdx)
            if (idx >= 0 && idx < unplayed.length) {
              const dropped = unplayed[idx]
              unplayed = unplayed.filter((_, i) => i !== idx)
              if (dropped) baseQueue = baseQueue.filter((t) => t !== dropped)
              persistState()
            }
          }
          break
        }
        case 'play_track': {
          const t = wireTrack(payload?.track)
          if (t) jumpToLocal(t)
          break
        }
        case 'set_shuffle':
          if (value != null) applyShuffle(value !== 0)
          break
        case 'shuffle_toggle':
          toggleShuffle()
          break
        case 'set_repeat':
          if (payload?.mode === 'none' || payload?.mode === 'all' || payload?.mode === 'one') {
            repeatMode = payload.mode
          }
          break
        case 'repeat_cycle':
          toggleRepeat()
          break
        case 'apply_eq_preset': {
          const presetName =
            typeof payload?.preset === 'string'
              ? payload.preset
              : typeof payload?.name === 'string'
                ? payload.name
                : typeof payload === 'string'
                  ? payload
                  : null
          if (presetName) {
            const matchedKey = Object.keys(eqPresets).find(
              (k) => k.toLowerCase() === presetName.toLowerCase(),
            )
            if (matchedKey) {
              applyEqPreset(matchedKey)
            } else {
              call('get_eq_presets')
                .then((dbPresets: any) => {
                  if (Array.isArray(dbPresets)) {
                    const found = dbPresets.find(
                      (p: any) => String(p.name || '').toLowerCase() === presetName.toLowerCase(),
                    )
                    if (found && Array.isArray(found.gains)) {
                      found.gains.forEach((val: number, i: number) => {
                        if (i < eqBands.length) setEqBand(i, Math.max(-12, Math.min(12, val)))
                      })
                      activePreset = found.name
                    }
                  }
                })
                .catch(reportAudioError('tải preset tuỳ chỉnh'))
            }
          }
          break
        }
        case 'set_eq_band': {
          const bandIdx =
            typeof payload?.band === 'number'
              ? payload.band
              : typeof payload?.index === 'number'
                ? payload.index
                : null
          const bandGain = typeof payload?.gain === 'number' ? payload.gain : value
          if (bandIdx != null && bandGain != null && bandIdx >= 0 && bandIdx < eqBands.length) {
            setEqBand(bandIdx, Math.max(-12, Math.min(12, bandGain)))
            activePreset = null
          }
          break
        }
        case 'reset_eq':
          state.resetAudioPipeline()
          applyEqPreset('Flat')
          break
        case 'set_auto_eq': {
          const enabled =
            typeof payload?.enabled === 'boolean'
              ? payload.enabled
              : value != null
                ? value !== 0
                : !autoEqEnabled
          state.setAutoEqEnabled(enabled)
          break
        }
      }
      publishState(true)
    },
  )

  // On startup, query auth info FIRST on Web to detect guest mode before fetching snapshot,
  // preventing a guest browser from momentarily mirroring the café host's speaker.
  const runInitialSnapshotFetch = () => {
    if (isGuestMode() || !authState.canPlayback || hasPendingRoomInvite()) {
      remoteSnapshotEpoch++
      remoteSnapshot = null
      return
    }
    const fetchEpoch = remoteSnapshotEpoch
      try {
        const snapPromise = fetchSnapshot()
        if (snapPromise && typeof snapPromise.then === 'function') {
          snapPromise
            .then((snap) => {
              if (remoteSnapshotEpoch !== fetchEpoch) {
                return
              }
              if (
                isGuestMode() ||
                !authState.canPlayback ||
                isRoomSyncActive() ||
                isInRoomMembership() ||
                hasPendingRoomInvite()
              ) {
                return
              }
              if (snap && snap.device_id !== selfDeviceId) {
                applyRemoteSnapshot(snap)
              } else if (!snap && isMirroring) {
                releaseMirror(remoteSnapshot)
              }
            })
            .catch((e) => console.warn('[omni-sync] fetchSnapshot error:', e))
        }
      } catch (e) {
        console.warn('[omni-sync] fetchSnapshot exception:', e)
      }
    }

  let cleanupAutoResync: () => void = () => {}
  try {
    if (typeof deviceSyncMod.registerAutoResync === 'function') {
      cleanupAutoResync = deviceSyncMod.registerAutoResync(() => runInitialSnapshotFetch())
    }
  } catch {}
  if (typeof window !== 'undefined' && typeof window.addEventListener === 'function') {
    window.addEventListener('omni-refresh-playback-snapshot', runInitialSnapshotFetch)
  }

  let cleanupAuthTokenListener: () => void = () => {}
  if (!isTauri()) {
    const authTokenFn = optionalExport<() => string>(backendMod, 'authToken')
    const authTokenChangedEvent = optionalExport<string>(backendMod, 'AUTH_TOKEN_CHANGED_EVENT')
    const hasConfiguredBrowserToken = () =>
      typeof authTokenFn !== 'function' || Boolean(authTokenFn().trim())

    const runBrowserSyncInit = async () => {
      if (!hasConfiguredBrowserToken()) return
      try {
        const authPromise = call<{ permission: string; is_guest: boolean }>('get_auth_info')
        if (authPromise && typeof authPromise.then === 'function') {
          const info = await authPromise
          if (info && typeof info === 'object') {
            authState.setAuthInfo(info)
          }
          if (info?.is_guest) {
            setGuestMode(true)
            remoteSnapshotEpoch++
            remoteSnapshot = null
            if (isMirroring) {
              isMirroring = false
              isPlaying = false
              isEngineLoaded = false
              currentTrack = null
              unplayed = []
              baseQueue = []
              currentTime = 0
              duration = 0
              isReady = false
              audio.stop()
            }
            return
          }
        }
      } catch (e) {
        console.warn('[omni-sync] get_auth_info failed:', e)
        if ((e as { status?: number })?.status === 401) {
          return
        }
      }
      runInitialSnapshotFetch()
    }

    void runBrowserSyncInit()
    if (
      typeof window !== 'undefined' &&
      typeof window.addEventListener === 'function' &&
      authTokenChangedEvent
    ) {
      const handleAuthTokenChanged = () => {
        if (hasConfiguredBrowserToken()) {
          void runBrowserSyncInit()
        }
      }
      window.addEventListener(authTokenChangedEvent, handleAuthTokenChanged)
      cleanupAuthTokenListener = () => {
        window.removeEventListener(authTokenChangedEvent, handleAuthTokenChanged)
      }
    }
  } else {
    runInitialSnapshotFetch()
  }

  // ── Session persistence (survives WebView reload) ───────────────────

  function persistState() {
    try {
      // Saved state outlives the URL it was resolved against: cover URLs carry
      // this host's origin and bearer token, and a stale one 401s on the next
      // run — which is why every track you had *played* came back as a broken
      // image while untouched ones were fine. Store the path; resolve on read.
      const data = {
        currentTrack: toWireTrack(currentTrack),
        baseQueue: baseQueue.slice(0, 200).map(toWireTrack), // cap to avoid quota
        unplayed: unplayed.slice(0, 200).map(toWireTrack),
        playbackHistory: playbackHistory.slice(-20).map(toWireTrack),
        isShuffle,
        repeatMode,
        volume,
        duration,
        isPlaying,
        currentTime,
        eqBands,
        activePreset
      }
      safeLocalSet('omni_player_state', JSON.stringify(data))
    } catch { /* quota exceeded — non-critical */ }
  }

  function restoreState(): boolean {
    try {
      const raw = safeLocalGet('omni_player_state')
      if (!raw) return false
      const data = JSON.parse(raw)
      if (data.currentTrack) {
        // Rebuild every cover URL for *this* run, not just the playing track.
        const savedDurationSec = plausibleDuration(data.duration)
        const rehydrate = (t: Track) =>
          normalizeTrack(fromWireTrack(t, resolveCoverUrl), savedDurationSec) as Track
        currentTrack = rehydrate(data.currentTrack)
        baseQueue = (data.baseQueue ?? []).map((t: Track) =>
          normalizeTrack(fromWireTrack(t, resolveCoverUrl)) as Track,
        )
        unplayed = (data.unplayed ?? []).map((t: Track) =>
          normalizeTrack(fromWireTrack(t, resolveCoverUrl)) as Track,
        )
        playbackHistory = (data.playbackHistory ?? []).map((t: Track) =>
          normalizeTrack(fromWireTrack(t, resolveCoverUrl)) as Track,
        )
        isShuffle = data.isShuffle ?? false
        repeatMode = data.repeatMode ?? 'none'
        volume = data.volume ?? 80
        duration = savedDurationSec
        isPlaying = false // Engine not running at startup — user must press Play
        currentTime = data.currentTime ?? 0
        pendingResumePos = currentTime > 0 ? currentTime : null
        eqBands = data.eqBands ?? [0, 0, 0, 0, 0, 0, 0, 0, 0, 0]
        activePreset = data.activePreset ?? null
        isReady = duration > 0
        // Sync restored EQ to Rust audio engine
        eqBands.forEach((gain, i) => {
          Promise.resolve(audio.setEqBand(i, gain)).catch(reportAudioError('áp dụng EQ'))
        })
        // Self-healing: persist clean state immediately
        persistState()
        return true
      }
    } catch { /* corrupted — ignore */ }
    return false
  }

  // Genre → preset name mapping for Auto-EQ.
  // Maps genre keywords (from analyzeAndApplyEQ) to display-cased keys in
  // the unified `eqPresets` dictionary. By referencing the single source of
  // truth, we avoid the previous bug where two nearly-identical preset
  // objects could silently drift apart when values were edited.
  const autoEqGenreMap: Record<string, string> = {
    'hip_hop':    'Hip-Hop',
    'electronic': 'Electronic',
    'pop':        'Pop',
    'rock':       'Rock',
    'classical':  'Classical',
    'jazz':       'Jazz',
    'rnb':        'R&B / Soul',
    'acoustic':   'Acoustic',
    'balanced':   'Balanced',
    'flat':       'Flat',
  }

  // Synchronously attempt to restore session state on init
  restoreState()

  // ── Queue Management ──────────────────────────────────────────────────

  function isLiveStreamTrack(t: Track | null | undefined): boolean {
    return Boolean(
      t &&
        t.source_type === 'stream' &&
        (Boolean(t.video_id) || t.file_path?.startsWith('yt:')),
    )
  }

  /**
   * Cleans up the queue by removing any tracks that no longer exist in the provided
   * validTracks list (e.g., deleted from disk/database).
   *
   * Live YouTube stream tracks (`source_type === 'stream'` with `video_id` or `yt:` path)
   * are intentionally omitted by `db::get_all_tracks` while unengaged (`play_count = 0`,
   * `is_favorite = 0`, not in any playlist/room queue), so they must NOT be stopped or
   * purged when the library reloads (e.g. after toggling Heart on then off mid-playback).
   */
  function purgeMissingTracks(validTracks: Track[]) {
    libraryTracks = validTracks
    const validIds = new Set(validTracks.map(t => t.id))
    let changed = false

    // If current track is missing (e.g. deleted from DB or synthetic test row), stop & clear immediately
    if (currentTrack && !validIds.has(currentTrack.id) && !isLiveStreamTrack(currentTrack)) {
      minAcceptedPlayGen = ++playGeneration
      pendingAudioPlay = null
      wasPlayingBeforeRoom = false
      isPlaying = false
      isBuffering = false
      isEngineLoaded = false
      pendingResumePos = null
      currentTrack = null
      duration = 0
      currentTime = 0
      isReady = false
      Promise.resolve(audio.stop()).catch(() => {})
      releaseOsPlayback()
      changed = true
    }

    // Filter missing tracks from queues & history while keeping live YouTube streams
    const beforeCount = baseQueue.length + unplayed.length + playbackHistory.length
    baseQueue = baseQueue.filter(t => validIds.has(t.id) || isLiveStreamTrack(t))
    unplayed = unplayed.filter(t => validIds.has(t.id) || isLiveStreamTrack(t))
    playbackHistory = playbackHistory.filter(t => validIds.has(t.id) || isLiveStreamTrack(t))

    if (baseQueue.length + unplayed.length + playbackHistory.length < beforeCount) {
      changed = true
    }

    if (changed) {
      persistState()
    }
  }

  // ── Listen for Rust audio engine events ──────────────────────────────

  let lastPersistTime = 0

  // Position + playing state from engine (emitted every ~150ms).
  //
  // This is the *native* engine inside the desktop process. A browser plays
  // through its own <audio> element and must ignore it: applying it here pinned
  // the browser's progress bar and play button to whatever the desktop was
  // doing. Rust no longer broadcasts these; this guard keeps an older client
  // honest too.
  subscribe<[number, boolean]>('audio-position', (event) => {
    if (isRoomSyncActive()) return
    if (!isTauri()) return
    // Guard on role as well as host: a mirroring desktop still has a paused
    // sink ticking, which froze its UI and could even trip the crossfade
    // auto-advance below.
    if (isMirroring) return
    const [pos, playing] = event.payload
    const eventGen = (event.payload as unknown as [number, boolean, number?])[2]
    if (typeof eventGen === 'number' && eventGen > 0 && eventGen < minAcceptedPlayGen) return
    // A `play` request is still travelling to the engine thread, so these ticks
    // still describe the OUTGOING sink — which is paused whenever this device
    // was mirroring. Believing it would flip `isPlaying` back to false (and
    // publish that to every other device) in the very moment we are taking
    // playback over. A tick that says "playing" is safe: only the new sink can
    // produce one.
    if (pendingAudioPlay && !playing) return
    if (playing) {
      pendingAudioPlay = null
      isEngineLoaded = true
    }
    currentTime = pos
    
    // Auto-advance for crossfade
    if (crossfadeDuration > 0 && duration > 0 && !hasAutoAdvanced) {
      if (duration - currentTime <= crossfadeDuration) {
        hasAutoAdvanced = true;
        // With crossfade on, `audio-ended` never fires for this track because
        // the sink is replaced first — so the play count was silently never
        // incremented for anyone using crossfade.
        markCurrentPlayed();
        playNext(true);
      }
    }

    // Only sync isPlaying from Rust if we think we should be playing
    // (avoids race conditions during pause/resume)
    if (currentTrack) {
      isPlaying = playing
      if ('mediaSession' in navigator) {
        navigator.mediaSession.playbackState = playing ? 'playing' : 'paused';
      }

      // Periodically persist state every 5 seconds so we don't lose position on crash/close
      const now = Date.now()
      if (now - lastPersistTime > 5000) {
        persistState()
        lastPersistTime = now
      }
      publishState()
    }
  })

  // Duration emitted when a new track starts
  subscribe<number>('audio-duration', (event) => {
    if (isRoomSyncActive()) return
    if (!isTauri()) return
    const reported = plausibleDuration(event.payload)
    if (reported > 0) {
      duration = reported
    }
    isBuffering = false
    isReady = true
    persistState()
  })

  /** Tell the user we are playing the local copy instead of the stream. */
  function showUpgradeToast() {
    const msg = i18n.t('player.stream_upgraded') || 'Đã tự động chuyển sang bản nhạc chất lượng cao'
    upgradeToastMessage = msg
    setTimeout(() => {
      if (upgradeToastMessage === msg) {
        upgradeToastMessage = null
      }
    }, 5000)
  }

  // Stream upgrade available
  subscribe<{ stream_video_id: string, local_track_id: string, local_file_path: string, offset_seconds: number }>('stream-upgrade-available', async (event) => {
    const { stream_video_id, local_track_id, local_file_path, offset_seconds } = event.payload
    
    // We no longer need to wait for pendingAudioPlay!
    // audio_switch_source will now abort the pending stream download on the Rust side,
    // which prevents the stream from hijacking the offline file later.
    // This allows the upgrade to happen instantly!

    // Only upgrade if we are currently playing this exact stream
    if (currentTrack && currentTrack.source_type === 'stream' && currentTrack.file_path && currentTrack.file_path.endsWith(stream_video_id)) {
      console.log(`[Stream Upgrade] Upgrading stream ${stream_video_id} to local track ${local_track_id} with offset ${offset_seconds}`)

      // The match names the recording, so it settles the rest of the queue —
      // and may reveal that what is playing is a song this pass already
      // played, in which case there is nothing worth switching source for.
      noteStreamMatch(stream_video_id, local_track_id)
      if (registerOrSkipRecording(local_track_id)) return

      // Tell engine to seamlessly switch source with the calculated offset
      call('audio_switch_source', { filePath: local_file_path, offsetSeconds: offset_seconds, streamVideoId: stream_video_id })
        .then(() => {
          error = null;
          isBuffering = false;
        })
        .catch(reportAudioError('chuyển sang bản offline'))
        
      const oldTrackId = currentTrack.id
      const upgradeQueueEntry = (t: Track): Track => {
        if (
          t.id === oldTrackId ||
          videoIdOf(t) === stream_video_id ||
          (t.file_path && t.file_path.endsWith(stream_video_id))
        ) {
          return {
            ...t,
            id: local_track_id,
            file_path: local_file_path,
            source_type: 'file',
          }
        }
        return t
      }
      baseQueue = baseQueue.map(upgradeQueueEntry)
      unplayed = unplayed.map(upgradeQueueEntry)

      // Update our local state to point to the new track so UI reflects the change immediately
      currentTrack.id = local_track_id
      currentTrack.file_path = local_file_path
      currentTrack.source_type = 'file'
      
      showUpgradeToast()

      persistState()
    }
  })

  /**
   * Record a play for the current track exactly once per playback.
   * Reset by `applyTrackAndPlayState()` whenever a track (re)starts, so
   * repeat-one still counts each replay.
   */
  function markCurrentPlayed() {
    if (!currentTrack || hasCountedPlay) return
    hasCountedPlay = true
    if (!authState.canWrite) return
    call('increment_play_count', { trackId: currentTrack.id }).catch(silentAudioError('play count'))
  }

  // Track ended → auto-advance.
  //
  // Only the device whose engine finished the track may advance. When this
  // fired on every host, each one advanced its *own* queue and the devices
  // ended up playing different songs.
  subscribe('audio-ended', () => {
    if (isRoomSyncActive()) return
    if (!isTauri()) return
    if (isMirroring) return
    if (!currentTrack) return

    markCurrentPlayed()

    playNext(true)
  })

  // Error from engine
  subscribe<string>('audio-error', (event) => {
    if (isRoomSyncActive()) return
    if (!isTauri()) return
    error = event.payload
    isBuffering = false
    isPlaying = false
  })

  // Agent control
  subscribe<{ action: string; value?: number; track?: any; target_device_id?: string | null }>(
    'agent-playback-control',
    (event) => {
    const { action, value, track, target_device_id } = event.payload;
    // Rust names the device that should act: whoever is playing, or the
    // device the user is chatting from. A plain broadcast let every
    // non-mirroring client act, so with nothing playing an idle browser tab
    // claimed playback and — never having had a user gesture — sat silent.
    if (!agentActionIsForUs(target_device_id)) return
    if (action === 'next') {
      if (dispatchRoomMedia('next')) return
      playNext()
    }
    else if (action === 'previous' || action === 'prev') {
      if (dispatchRoomMedia('previous')) return
      playPrevious()
    }
    else if ((action === 'set_volume' || action === 'volume') && value !== undefined) {
      if (dispatchRoomVolume(value)) return
      setVolume(value)
    }
    else if (action === 'play' || action === 'resume') {
      if (dispatchRoomMedia('play')) return
      if (!isPlaying) togglePlay();
    }
    else if (action === 'pause') {
      if (dispatchRoomMedia('pause')) return
      if (isPlaying) togglePlay();
    }
    else if (action === 'set_crossfade' && value !== undefined) {
      setCrossfadeDuration(value);
    }
    else if (action === 'play_track' && track) {
      playTrack(mapRustTrack(track));
    }
    else if (action === 'seek' && value !== undefined) {
      seek(value);
    }
    else if (action === 'toggle_shuffle') {
      toggleShuffle();
    }
    else if (action === 'shuffle_on') {
      if (!isShuffle) toggleShuffle();
    }
    else if (action === 'shuffle_off') {
      if (isShuffle) toggleShuffle();
    }
    else if (action === 'cycle_repeat') {
      toggleRepeat();
    }
    else if (action === 'repeat_none') {
      if (dispatchRoomRepeat('off')) return
      while (repeatMode !== 'none') toggleRepeat();
    }
    else if (action === 'repeat_all') {
      if (dispatchRoomRepeat('all')) return
      while (repeatMode !== 'all') toggleRepeat();
    }
    else if (action === 'repeat_one') {
      if (dispatchRoomRepeat('one')) return
      while (repeatMode !== 'one') toggleRepeat();
    }
    else if (action === 'stop') {
      if (dispatchRoomMedia('pause')) return
      if (isPlaying) togglePlay();
      seek(0);
      currentTrack = null;
    }
    else if (action === 'mute') {
      if (dispatchRoomMute(true)) return
      if (volume > 0) toggleMute();
    }
    else if (action === 'unmute') {
      if (dispatchRoomMute(false)) return
      if (volume === 0) toggleMute();
    }
  })

  /**
   * Whether an agent action addressed to `target` belongs to this device.
   *
   * An unaddressed action comes from an older backend: fall back to the old
   * rule, which at least keeps a mirroring device from starting a second,
   * competing session.
   */
  function agentActionIsForUs(target?: string | null): boolean {
    if (isGuestMode()) {
      return Boolean(target && target === selfDeviceId)
    }
    return isAgentActionForSelf(selfDeviceId, target, isMirroring)
  }

  // ── Queue changes asked for in chat ──────────────────────────────────
  subscribe<{
    action: string
    track?: any
    tracks?: any[]
    position?: number | null
    query?: string
    from?: number
    to?: number
    target_device_id?: string | null
  }>(
    'agent-queue-control',
    (event) => {
      const { action, track, tracks, position, query, from, to, target_device_id } = event.payload
      if (!agentActionIsForUs(target_device_id)) return
      // Positions arrive 1-based, matching the numbered list the model was
      // shown, so what it says lines up with what the user read back.
      if (action === 'remove') {
        let index = position != null ? position - 1 : -1
        if (index < 0 && query) {
          const needle = query.toLowerCase()
          index = unplayed.findIndex((t) => String(t.title ?? '').toLowerCase().includes(needle))
        }
        if (index < 0 || index >= unplayed.length) return
        const dropped = unplayed[index]
        unplayed = unplayed.filter((_, i) => i !== index)
        if (dropped) baseQueue = baseQueue.filter((t) => t !== dropped)
        publishState(true)
        return
      }
      if (action === 'reorder') {
        if (from == null || to == null) return
        reorderLocal(from - 1, to - 1)
        publishState(true)
        return
      }
      if (action === 'clear') {
        unplayed = []
        baseQueue = currentTrack ? [currentTrack] : []
        publishState(true)
        return
      }
      const incoming =
        Array.isArray(tracks) && tracks.length > 0 ? tracks : track ? [track] : []
      if (incoming.length === 0) return
      if (action === 'add') {
        for (const item of incoming) {
          enqueueLocal(mapRustTrack(item))
        }
      } else if (action === 'play_next') {
        for (let i = incoming.length - 1; i >= 0; i--) {
          insertNextLocal(mapRustTrack(incoming[i]))
        }
      }
      publishState(true)
    },
  )

  // ── "Chuyển nhạc về đây" ─────────────────────────────────────────────
  subscribe<{ action: string; target_device_id?: string | null }>(
    'agent-device-control',
    (event) => {
      const { action, target_device_id } = event.payload
      // Addressed to the device the user is talking to, not to the player.
      if (target_device_id !== selfDeviceId) return
      if (action === 'take_over' && isMirroring) state.takeOverPlayback()
    },
  )

  subscribe<{ video_id: string; percent: number; phase: string }>('stream-progress', (event) => {
    const { percent, phase } = event.payload ?? ({} as never)
    if (typeof percent !== 'number') return
    // The transcode has no measurable progress; hold at 100 and let the
    // "đang xử lý" label carry the meaning.
    bufferProgress = phase === 'converting' ? 100 : Math.max(0, Math.min(100, percent))
  })

  subscribe('stream-buffered', () => {
    bufferProgress = null
  })

  // Agent download — triggered when AI agent initiates a download via download_track tool
  subscribe<{ url: string, playlist_limit?: number, target_playlist?: string, agent_session_id?: string }>('agent-download', (event) => {
    // One chat message reached every client; each starting the same download
    // meant duplicate work writing to the same library.
    if (!isTauri()) return
    const { url, playlist_limit, target_playlist } = event.payload;
    if (url) {
      const agentModel = /* resolved by the backend from shared settings */ '';
      const apiKey = /* API key lives in the OS keychain; Rust resolves it. */ '';
      const apiBaseUrl = /* resolved by the backend from shared settings */ '';
      const isPlaylist = url.includes('list=');
      call('download_youtube', { url, agentModel, apiKey, apiBaseUrl, isPlaylist, playlistLimit: playlist_limit || null, targetPlaylist: target_playlist || null, audioQuality: getDownloadQuality(), autoFixMetadata: getAutoFixMetadata() }).catch((err) => {
        console.error('Agent download failed:', err);
      });
    }
  })

  // Agent download finished — MUST live in this singleton (not OmniContextPane)
  // because OmniContextPane unmounts when the chat panel is closed, causing the
  // listener to be destroyed and the follow-up agent call to never fire.
  subscribe<{ url: string, successCount: number, successTracks: string[], errors: string[], targetPlaylist?: string, agent_session_id?: string | null, agentSessionId?: string | null }>('agent-download-finished', async (event) => {
    if (!isTauri()) return
    const { url, successCount, successTracks, errors, targetPlaylist } = event.payload;
    
    // CRITICAL: Exit immediately if not initiated by an AI agent session!
    const agentSessionId = event.payload.agent_session_id || event.payload.agentSessionId;
    if (!agentSessionId || !agentSessionId.trim()) return;
    const sessionId = agentSessionId.trim();

    if (targetPlaylist && successTracks.length > 0) {
      // The track is downloaded. Wait a moment for file watcher to insert it into DB
      setTimeout(async () => {
        try {
          // Tell the backend to link these tracks to the playlist, and save the chat message
          await call('process_download_followup', {
            sessionId,
            successTracks,
            targetPlaylist,
            url,
          });
          // The backend will emit omni-agent-system-response, we also emit omni-chat-updated just in case
          window.dispatchEvent(new CustomEvent('omni-chat-updated'));
        } catch (err) {
          console.error('Failed to process download followup:', err);
        }

        // After playlist linking, call agent_chat so AI can continue remaining tasks
        const trackList = successTracks.join(', ');
        const systemPrompt = `[SYSTEM_EVENT] Download hoàn tất: ${successCount} bài (${trackList}). Đã tự động thêm vào playlist '${targetPlaylist}'. Hãy thông báo kết quả cho user. Nếu user có yêu cầu gì khác trong cuộc hội thoại trước (ví dụ: sửa metadata, tìm lyrics, v.v.), hãy tiếp tục thực hiện ngay.`;
        const model = /* resolved by the backend from shared settings */ '';
        const apiBaseUrl = /* resolved by the backend from shared settings */ '';
        const apiKey = /* API key lives in the OS keychain; Rust resolves it. */ '';
        try {
          const reply = await call<string>('agent_chat', {
            deviceId: selfDeviceId,
            sessionId, prompt: systemPrompt, contextJson: '', agentModel: model, apiBaseUrl, apiKey
          });
          if (typeof reply === 'string' && reply.trim()) {
            window.dispatchEvent(
              new CustomEvent('omni-agent-system-response', {
                detail: {
                  message: reply,
                  content: reply,
                  role: 'agent',
                  source: 'llm',
                  sessionId,
                  session_id: sessionId,
                },
              }),
            );
          }
        } catch (err: any) {
          console.error('Download followup agent error:', err);
        }
      }, 3000);
    } else {
      // No target playlist — still call agent_chat with SYSTEM_EVENT for task chaining
      const trackList = successTracks && successTracks.length > 0 ? successTracks.join(', ') : 'Không có';
      const errorMsg = errors.length > 0 ? ` Lỗi: ${errors.length} bài (${errors.join('; ')}).` : '';
      const systemPrompt = `[SYSTEM_EVENT] Download hoàn tất từ ${url}. Thành công: ${successCount} bài (${trackList}).${errorMsg} Hãy thông báo kết quả cho user. Nếu user có yêu cầu gì khác trong cuộc hội thoại trước (ví dụ: sửa metadata, tìm lyrics, thêm vào playlist, v.v.), hãy tiếp tục thực hiện ngay.`;

      const model = /* resolved by the backend from shared settings */ '';
      const apiBaseUrl = /* resolved by the backend from shared settings */ '';
      const apiKey = /* API key lives in the OS keychain; Rust resolves it. */ '';
      try {
        const result: string = await call('agent_chat', {
          deviceId: selfDeviceId,
          sessionId, prompt: systemPrompt, contextJson: '', agentModel: model, apiBaseUrl, apiKey
        });
        if (typeof result === 'string' && result.trim()) {
          window.dispatchEvent(new CustomEvent('omni-agent-system-response', {
            detail: { message: result, content: result, role: 'agent', source: 'llm', sessionId, session_id: sessionId }
          }));
        }
      } catch (err: any) {
        console.error('Download followup agent error:', err);
      }
    }
  })

  // Destructive-action gate.
  //
  // The agent can no longer delete anything by itself: `execute_tool` only
  // *requests* a deletion, and it lands here where a real human has to click.
  // This is the capability-reduction half of the prompt-injection defence —
  // even a fully hijacked model cannot destroy the user's library.
  subscribe<{
    kind: string;
    track_id?: string;
    file_path?: string;
    title?: string;
    artist?: string;
    playlist_id?: string;
    folder_id?: string;
    name?: string;
    operation?: string;
    bare_operation?: string;
    summary?: string;
    mutation_query?: string;
    mutation_variables?: Record<string, unknown>;
    task_id?: string;
    approval_id?: string;
    idempotency_key?: string;
    agent_session_id?: string;
    agentSessionId?: string;
  }>(
    'agent-confirm-destructive',
    async (event) => {
      if (!isTauri()) return // G4: Destructive confirmations only execute on Desktop WebView
      const p = event.payload
      if (!p || typeof p !== 'object') return
      let approved = false
      let outcome = ''

      if (p.kind === 'delete_track') {
        if (!p.file_path && !p.track_id) return
        const title = p.title ?? ''
        const artist = p.artist ?? ''
        approved = await askHuman(
          i18n.t('dialogs.delete_track_prompt', { title, artist }),
          { title: i18n.t('dialogs.delete_track_title'), okLabel: i18n.t('dialogs.delete_btn'), danger: true },
        )
        if (approved) {
          try {
            await call('delete_track', {
              ...(p.file_path ? { filePath: p.file_path } : {}),
              ...(p.track_id ? { id: p.track_id } : {}),
            })
            window.dispatchEvent(new CustomEvent('reloadTracks'))
            outcome = `Người dùng đã đồng ý. Đã xoá "${title}" — ${artist}.`
          } catch (err) {
            outcome = `Xoá thất bại: ${err}`
          }
        } else {
          outcome = `Người dùng đã TỪ CHỐI xoá "${title}". Không được thử lại.`
        }
      } else if (p.kind === 'delete_playlist') {
        if (!p.playlist_id) return
        const name = p.name ?? ''
        approved = await askHuman(
          i18n.t('dialogs.delete_playlist_prompt', { name }),
          { title: i18n.t('dialogs.delete_track_title'), okLabel: i18n.t('dialogs.delete_btn'), danger: true },
        )
        if (approved) {
          try {
            await call('delete_playlist', { playlistId: p.playlist_id })
            window.dispatchEvent(new CustomEvent('reloadTracks'))
            outcome = `Người dùng đã đồng ý. Đã xoá playlist "${name}".`
          } catch (err) {
            outcome = `Xoá playlist thất bại: ${err}`
          }
        } else {
          outcome = `Người dùng đã TỪ CHỐI xoá playlist "${name}". Không được thử lại.`
        }
      } else if (p.kind === 'clear_memories') {
        approved = await askHuman(
          i18n.t('dialogs.delete_memory_prompt'),
          { title: i18n.t('dialogs.delete_memory_title'), okLabel: i18n.t('dialogs.delete_all_btn'), danger: true },
        )
        if (approved) {
          try {
            await call('clear_agent_memories')
            outcome = 'Người dùng đã đồng ý. Đã xoá toàn bộ bộ nhớ.'
          } catch (err) {
            outcome = `Xoá bộ nhớ thất bại: ${err}`
          }
        } else {
          outcome = 'Người dùng đã TỪ CHỐI xoá bộ nhớ. Không được thử lại.'
        }
      } else if (p.kind === 'remove_folder') {
        if (!p.folder_id) return
        const name = p.name ?? ''
        approved = await askHuman(
          i18n.t('dialogs.remove_folder_prompt', { name }),
          { title: i18n.t('dialogs.remove_folder_title'), okLabel: i18n.t('dialogs.remove_btn'), danger: true },
        )
        if (approved) {
          try {
            await call('remove_library_folder', { folderId: p.folder_id })
            window.dispatchEvent(new CustomEvent('reloadTracks'))
            outcome = `Người dùng đã đồng ý. Đã gỡ thư mục "${name}".`
          } catch (err) {
            outcome = `Gỡ thư mục thất bại: ${err}`
          }
        } else {
          outcome = `Người dùng đã TỪ CHỐI gỡ thư mục "${name}".`
        }
      } else if (
        p.kind === 'gap_approval' &&
        p.task_id &&
        p.approval_id &&
        p.operation &&
        p.mutation_query
      ) {
        const summary = p.summary || p.operation
        approved = await askHuman(
          i18n.t('dialogs.gap_approval_prompt', { summary }),
          { title: i18n.t('dialogs.gap_approval_title'), okLabel: i18n.t('dialogs.confirm_btn'), danger: false },
        )
        const decideFn =
          typeof decideAndResumeGapApproval === 'function'
            ? decideAndResumeGapApproval
            : optionalExport<typeof decideAndResumeGapApproval>(backendMod, 'decideAndResumeGapApproval')
        if (!decideFn) return
        if (approved) {
          try {
            await decideFn({
              taskId: p.task_id,
              approvalId: p.approval_id,
              idempotencyKey: p.idempotency_key,
              approve: true,
              mutationQuery: p.mutation_query,
              mutationVariables: p.mutation_variables,
              note: 'UI approved',
            })
            window.dispatchEvent(new CustomEvent('reloadTracks'))
            outcome = `Người dùng đã đồng ý. Đã thực hiện "${summary}".`
          } catch (err) {
            outcome = `Thực hiện thất bại: ${err}`
          }
        } else {
          try {
            await decideFn({
              taskId: p.task_id,
              approvalId: p.approval_id,
              idempotencyKey: p.idempotency_key,
              approve: false,
              note: 'UI denied',
            })
          } catch (err) {
            console.error('Failed to record GAP approval denial:', err)
          }
          outcome = `Người dùng đã TỪ CHỐI "${summary}". Không được thử lại.`
        }
      } else {
        return
      }

      // Report the outcome back into the conversation.
      const sessionId =
        p.agent_session_id ||
        p.agentSessionId ||
        safeLocalGet('omni_chat_session_id') ||
        ''
      if (!sessionId) return
      const chatOwner = isTauri() ? 'desktop' : selfDeviceId
      try {
        await call('save_agent_message', { sessionId, content: outcome, deviceId: chatOwner, device_id: chatOwner })
      } catch (err) {
        console.error('Failed to record destructive-action outcome:', err)
      }
      window.dispatchEvent(
        new CustomEvent('omni-agent-system-response', {
          detail: { role: 'agent', content: outcome, sessionId, session_id: sessionId },
        }),
      )
    },
  )

  // AI Auto-Sync requested by the agent.
  //
  // The agent used to have NO tool for this while the system prompt still told
  // it to "offer AI Sync" — so it reported success without doing anything. The
  // work happens here and the real outcome (including failures such as a
  // missing Python package) is reported back as a [SYSTEM_EVENT].
  subscribe<{
    track_id?: string;
    agent_session_id?: string;
    agentSessionId?: string;
  }>('agent-ai-sync-lyrics', async (event) => {
    // Runs local Python + PyTorch; the command is desktop-only.
    if (!isTauri()) return
    const sessionId =
      event.payload?.agent_session_id ||
      event.payload?.agentSessionId ||
      safeLocalGet('omni_chat_session_id') ||
      ''
    const reportBack = async (message: string) => {
      window.dispatchEvent(
        new CustomEvent('omni-agent-system-response', {
          detail: { role: 'agent', content: message, sessionId, session_id: sessionId },
        }),
      )
      if (!sessionId) return
      const chatOwner = isTauri() ? 'desktop' : selfDeviceId
      try {
        await call('save_agent_message', { sessionId, content: message, deviceId: chatOwner, device_id: chatOwner })
      } catch (err) {
        console.error('Failed to record AI-sync outcome:', err)
      }
    }

    const track = currentTrack
    if (!track) {
      await reportBack('[SYSTEM_EVENT] AI Auto-Sync thất bại: không có bài hát nào đang phát.')
      return
    }
    const requested = event.payload?.track_id
    if (requested && requested !== track.id) {
      await reportBack(
        `[SYSTEM_EVENT] AI Auto-Sync thất bại: bài đang phát không khớp với track_id được yêu cầu (${requested}).`,
      )
      return
    }
    if (!track.file_path) {
      await reportBack(
        '[SYSTEM_EVENT] AI Auto-Sync thất bại: bài hát hiện tại không có đường dẫn âm thanh hợp lệ.',
      )
      return
    }

    const cacheKey = `lyricsCache_${track.id}`
    let plain = ''
    try {
      const cached = JSON.parse(safeLocalGet(cacheKey) || '{}')
      if (cached.syncedLyrics) {
        await reportBack('[SYSTEM_EVENT] Bài này đã có lyrics synced sẵn, không cần AI Auto-Sync.')
        return
      }
      plain = cached.plainLyrics || ''
    } catch {
      plain = ''
    }
    if (!plain.trim()) {
      try {
        const fetched: any = await call('fetch_lyrics', {
          title: track.title || '',
          artist: track.artist || '',
          duration: parseDurationSeconds(track.duration),
          trackId: track.id,
          track_id: track.id,
          filePath: track.file_path || '',
          file_path: track.file_path || '',
        })
        if (fetched && typeof fetched === 'object') {
          if (typeof fetched.syncedLyrics === 'string' && fetched.syncedLyrics.trim()) {
            safeLocalSet(cacheKey, JSON.stringify(fetched))
            window.dispatchEvent(
              new CustomEvent('omni-lyrics-applied', { detail: { track_id: track.id } }),
            )
            await reportBack('[SYSTEM_EVENT] Bài này đã có lyrics synced sẵn, không cần AI Auto-Sync.')
            return
          }
          if (typeof fetched.plainLyrics === 'string' && fetched.plainLyrics.trim()) {
            safeLocalSet(cacheKey, JSON.stringify(fetched))
            plain = fetched.plainLyrics
          }
        }
      } catch (err) {
        console.warn('Fallback fetch_lyrics before AI Auto-Sync failed:', err)
      }
    }
    if (!plain.trim()) {
      await reportBack(
        '[SYSTEM_EVENT] AI Auto-Sync thất bại: chưa có lời bài hát dạng plain để đồng bộ. Hãy lấy hoặc đặt lyrics trước.',
      )
      return
    }

    window.dispatchEvent(new CustomEvent('omni-ai-sync-started', { detail: { track_id: track.id } }))
    try {
      const synced = (await call('align_lyrics_with_ai', {
        audioPath: track.file_path,
        plainLyrics: plain,
      })) as string
      if (!synced || !synced.trim()) {
        await reportBack('[SYSTEM_EVENT] AI Auto-Sync thất bại: kết quả trả về trống.')
        return
      }
      const merged = JSON.parse(safeLocalGet(cacheKey) || '{}')
      merged.syncedLyrics = synced
      safeLocalSet(cacheKey, JSON.stringify(merged))

      if (authState.canWrite) {
        try {
          await call('save_track_lyrics', {
            trackId: track.id,
            track_id: track.id,
            title: track.title || '',
            artist: track.artist || '',
            lrcContent: synced,
            lrc_content: synced,
            source: 'ai_sync',
          })
        } catch (err) {
          console.warn('Failed to save AI synced lyrics to SQLite:', err)
        }
      }

      window.dispatchEvent(
        new CustomEvent('omni-lyrics-applied', { detail: { track_id: track.id } }),
      )
      await reportBack(
        `[SYSTEM_EVENT] AI Auto-Sync hoàn tất cho "${track.title}". Lyrics đã được đồng bộ theo thời gian và hiển thị ở tab Lời bài hát.`,
      )
    } catch (err) {
      await reportBack(`[SYSTEM_EVENT] AI Auto-Sync thất bại: ${err}`)
    } finally {
      window.dispatchEvent(new CustomEvent('omni-ai-sync-finished'))
    }
  })

  // Agent favorite toggle — sync heart icon on currentTrack and libraryTracks idempotently
  subscribe<{ track_id: string; is_favorite?: boolean }>('agent-favorite-toggled', (event) => {
    const p = event.payload;
    if (!p?.track_id) return;
    const nextFav =
      typeof p.is_favorite === 'boolean'
        ? p.is_favorite
        : currentTrack?.id === p.track_id
          ? !currentTrack.is_favorite
          : undefined;
    if (nextFav === undefined) return;
    if (currentTrack && currentTrack.id === p.track_id) {
      currentTrack = { ...currentTrack, is_favorite: nextFav };
    }
    const idx = libraryTracks.findIndex((t) => t.id === p.track_id);
    if (idx !== -1) {
      libraryTracks[idx] = { ...libraryTracks[idx], is_favorite: nextFav };
    }
    baseQueue = baseQueue.map((t) => (t.id === p.track_id ? { ...t, is_favorite: nextFav } : t));
    unplayed = unplayed.map((t) => (t.id === p.track_id ? { ...t, is_favorite: nextFav } : t));
  })

  // Listen for agent applying lyrics and update cache + notify LyricsView
  subscribe<{ track_id: string, lyrics: any }>('apply-lyrics', async (event) => {
    if (isMirroring || !authState.canWrite) return
    const { track_id, lyrics } = event.payload;
    if (track_id && lyrics) {
      const cacheKey = `lyricsCache_${track_id}`;
      safeLocalSet(cacheKey, JSON.stringify(lyrics));

      const lrcContent = lyrics.syncedLyrics || lyrics.plainLyrics;
      if (lrcContent && authState.canWrite) {
        try {
          await call('save_track_lyrics', {
            trackId: track_id,
            track_id,
            title: currentTrack?.id === track_id ? (currentTrack.title || '') : '',
            artist: currentTrack?.id === track_id ? (currentTrack.artist || '') : '',
            lrcContent,
            lrc_content: lrcContent,
            source: lyrics.source || 'user',
          });
        } catch (e) {
          console.warn('Failed to save track lyrics to SQLite:', e);
        }
      }

      window.dispatchEvent(new CustomEvent('omni-lyrics-applied', { detail: { track_id } }));
    }
  })

  // Shazam recognition result callback — relay result to agent via [SYSTEM_EVENT]
  // ShazamView dispatches 'shazam-agent-result' when recognition finishes.
  //
  // Guarded: this runs at module scope, so an unguarded `window` reference
  // threw during import in any non-DOM context — which is why the whole of
  // audio-utils.test.ts silently never ran.
  if (typeof window !== 'undefined') {
  window.addEventListener('shazam-agent-result', async (e: Event) => {
    const detail = (e as CustomEvent).detail;
    if (!detail) return;

    // R3 Guard: Only auto-trigger LLM if initiated by the agent with an active session ID!
    // Manual Shazam runs (user clicked Shazam button) do not have an agent session and must not trigger unsolicited LLM calls.
    const agentSessionId = detail.agent_session_id || detail.agentSessionId;
    if (!agentSessionId || !agentSessionId.trim()) return;
    const sessionId = agentSessionId.trim();

    let prompt: string;
    if (detail.found) {
      prompt = `[SYSTEM_EVENT] Nhận diện bài hát thành công!
Kết quả: "${detail.title}" — ${detail.artist}${detail.album ? ` (Album: ${detail.album})` : ''}.
Hãy thông báo kết quả cho người dùng. Nếu trước đó người dùng yêu cầu tải bài hát này hoặc thực hiện hành động nào sau khi nhận diện, hãy thực hiện ngay.`;
    } else if (detail.error) {
      prompt = `[SYSTEM_EVENT] Nhận diện bài hát thất bại. Lỗi: ${detail.error}. Hãy thông báo cho người dùng và đề nghị thử lại.`;
    } else {
      prompt = `[SYSTEM_EVENT] Nhận diện bài hát không tìm thấy kết quả. Hãy thông báo cho người dùng rằng không nhận diện được bài hát và đề nghị thử lại ở nơi yên tĩnh hơn hoặc để gần nguồn âm thanh hơn.`;
    }

    const model = /* resolved by the backend from shared settings */ '';
    const apiBaseUrl = /* resolved by the backend from shared settings */ '';
    const apiKey = /* API key lives in the OS keychain; Rust resolves it. */ '';

    try {
      const result: string = await call('agent_chat', {
        deviceId: selfDeviceId,
        sessionId, prompt, contextJson: '', agentModel: model, apiBaseUrl, apiKey
      });
      window.dispatchEvent(new CustomEvent('omni-agent-system-response', {
        detail: { role: 'agent', content: result, sessionId, session_id: sessionId }
      }));
    } catch (err: any) {
      console.error('Shazam agent callback error:', err);
      window.dispatchEvent(new CustomEvent('omni-agent-system-response', {
        detail: { role: 'agent', content: `Lỗi khi xử lý kết quả nhận diện: ${err}`, sessionId, session_id: sessionId }
      }));
    }
  })
  }

  // Fix metadata completion callback — relay result to agent via [SYSTEM_EVENT]
  // downloader.rs emits 'fix-metadata-progress' with step='done' or step='error'.
  subscribe<{
    trackId: string;
    step: string;
    message: string;
    metadata?: any;
    agent_session_id?: string;
    agentSessionId?: string;
  }>('fix-metadata-progress', async (event) => {
    if (!isTauri()) return // G4: Terminal callback only dispatched on Desktop host
    const { step, message, metadata, agent_session_id, agentSessionId: rawAgentSessionId } = event.payload;
    // Only handle terminal states
    if (step !== 'done' && step !== 'error') return;

    // R3 Guard: Only trigger agent followup if fix_metadata was initiated by an agent with an active session ID!
    // Manual Fix Metadata runs do not have an agent session and must not trigger unsolicited LLM calls.
    const resolvedAgentSessionId = agent_session_id || rawAgentSessionId;
    if (!resolvedAgentSessionId || !resolvedAgentSessionId.trim()) return;
    const sessionId = resolvedAgentSessionId.trim();

    let prompt: string;
    if (step === 'done') {
      const title = metadata?.title || '';
      const artist = metadata?.artist || '';
      prompt = `[SYSTEM_EVENT] Sửa metadata hoàn tất thành công! ${title ? `Bài hát: "${title}"` : ''}${artist ? ` — ${artist}` : ''}. ${message}. Hãy thông báo kết quả cho người dùng.`;
    } else {
      prompt = `[SYSTEM_EVENT] Sửa metadata thất bại. Lỗi: ${message}. Hãy thông báo cho người dùng.`;
    }

    const model = /* resolved by the backend from shared settings */ '';
    const apiBaseUrl = /* resolved by the backend from shared settings */ '';
    const apiKey = /* API key lives in the OS keychain; Rust resolves it. */ '';

    try {
      const result: string = await call('agent_chat', {
        deviceId: selfDeviceId,
        sessionId, prompt, contextJson: '', agentModel: model, apiBaseUrl, apiKey
      });
      window.dispatchEvent(new CustomEvent('omni-agent-system-response', {
        detail: { role: 'agent', content: result, sessionId, session_id: sessionId }
      }));
    } catch (err: any) {
      console.error('Fix metadata agent callback error:', err);
      window.dispatchEvent(new CustomEvent('omni-agent-system-response', {
        detail: { role: 'agent', content: `Lỗi khi sửa metadata: ${err}`, sessionId, session_id: sessionId }
      }));
    }
  })

  // OS Media Controls (Souvlaki)
  // The OS media keys belong to the desktop host and are broadcast to every
  // client. Only the desktop, and only when it owns playback, may act on them.
  const osMediaKey = (action: 'play' | 'pause' | 'toggle' | 'next' | 'previous', fn: () => void) => () => {
    if (!isTauri()) return
    if (dispatchRoomMedia(action)) return
    if (isMirroring) return
    fn()
  };
  subscribe('os-media-play', osMediaKey('play', () => { if (!isPlaying) togglePlay() }));
  subscribe('os-media-pause', osMediaKey('pause', () => { if (isPlaying) togglePlay() }));
  subscribe('os-media-toggle', osMediaKey('toggle', () => togglePlay()));
  subscribe('os-media-next', osMediaKey('next', () => playNext()));
  subscribe('os-media-prev', osMediaKey('previous', () => playPrevious()));

  const eqPresets: Record<string, number[]> = {
    'Flat':           [0, 0, 0, 0, 0, 0, 0, 0, 0, 0],
    'Acoustic':       [2, 1.5, 0, -1, 0, 1.5, 2, 3.5, 3, 2],
    'Balanced':       [1.5, 1.5, 0.5, 0, 0, 0, 0.5, 1.5, 1.5, 1],
    'Bass Booster':   [6, 5, 3, 1, 0, 0, 0, 0, 0, 0],
    'Classical':      [0, 0, 0, -1, -1.5, 0, 1, 2, 2.5, 2],
    'Electronic':     [4, 3.5, 1, 0, -1, 0, 2, 3, 4, 3.5],
    'Hip-Hop':        [5, 4.5, 3, 1, -1, -1, 1, 2, 3, 2],
    'Jazz':           [1, 1.5, 0, 1, 0, -0.5, 0.5, 2, 2.5, 1.5],
    'Pop':            [-1, 0, 1, 2.5, 3, 2.5, 2, 1, -0.5, -1],
    'R&B / Soul':     [3, 3.5, 2, 1, 0, 1, 2, 1.5, 1, 0.5],
    'Rock':           [3.5, 3, 1, -1, -1.5, 0, 2.5, 3.5, 4, 3],
    'Treble Booster': [0, 0, 0, 0, 0, 0.5, 2, 4, 5, 5],
    'Late Night':     [3, 2, 0.5, 0, 1.5, 2, 1.5, 0, -1, -2],
    'Vocal Clarity':  [-2, -1.5, 0, 1.5, 3, 4, 3.5, 2, 0, -1],
  };

  function applyEqPreset(name: string) {
    // Case-insensitive lookup: find the key that matches ignoring case
    const matchedKey = Object.keys(eqPresets).find(k => k.toLowerCase() === name.toLowerCase());
    const preset = matchedKey ? eqPresets[matchedKey] : undefined;
    if (preset && matchedKey) {
      preset.forEach((val, i) => setEqBand(i, val));
      activePreset = matchedKey;
      persistState();
    }
  }

  subscribe<{
    action: string
    target: string
    band?: number | null
    gain?: number | null
    gains?: number[]
    target_device_id?: string | null
  }>('agent-audio-eq', (event) => {
    const p = event.payload
    if (!p) return
    if (isGuestMode() && p.target_device_id !== selfDeviceId) return
    if (
      p.target_device_id &&
      p.target_device_id !== selfDeviceId &&
      !(isTauri() && p.target_device_id === deviceId())
    ) {
      return
    }
    const { action, target, band, gain, gains } = p;
    if (action === 'restore_gains' || Array.isArray(gains)) {
      const gainsArr = Array.isArray(gains)
        ? gains
        : (typeof target === 'string' ? target.split(',').map(s => parseFloat(s.trim())) : []);
      gainsArr.forEach((val: number, i: number) => {
        if (i < eqBands.length && !isNaN(val)) {
          setEqBand(i, Math.max(-12, Math.min(12, val)));
        }
      });
      activePreset = null;
      persistState();
    } else if (action === 'set_band') {
      if (band != null && gain != null && band >= 0 && band < eqBands.length) {
        setEqBand(band, Math.max(-12, Math.min(12, gain)));
        activePreset = null;
      }
    } else if (action === 'reset') {
      applyEqPreset('Flat');
    } else if (action === 'apply_preset') {
      if (typeof target !== 'string' || !target.trim()) return;
      if (target.includes(',')) {
        const parsed = target.split(',').map(s => parseFloat(s.trim()));
        if (parsed.length > 0 && !parsed.some(isNaN)) {
          parsed.forEach((val, i) => {
            if (i < eqBands.length) setEqBand(i, Math.max(-12, Math.min(12, val)));
          });
          activePreset = null;
          persistState();
          return;
        }
      }
      const matchedKey = Object.keys(eqPresets).find(k => k.toLowerCase() === target.toLowerCase());
      if (matchedKey) {
        applyEqPreset(matchedKey);
      } else {
        call('get_eq_presets').then((dbPresets: any) => {
          if (Array.isArray(dbPresets)) {
            const p = dbPresets.find(p => p.name.toLowerCase() === target.toLowerCase());
            if (p && p.gains) {
               p.gains.forEach((val: number, i: number) => setEqBand(i, val));
               activePreset = p.name;
               persistState();
            }
          }
        }).catch(reportAudioError("tải preset tuỳ chỉnh"));
      }
    } else if (action === 'enable_auto_eq') {
      state.setAutoEqEnabled(true);
    } else if (action === 'disable_auto_eq') {
      state.setAutoEqEnabled(false);
    }
  })

  // ── Utility ──────────────────────────────────────────────────────────

  function shuffleArray<T>(array: T[]): T[] {
    const copy = [...array]
    for (let i = copy.length - 1; i > 0; i--) {
      const j = Math.floor(Math.random() * (i + 1))
      ;[copy[i], copy[j]] = [copy[j], copy[i]]
    }
    return copy
  }

  // ── Core playback (delegates to Rust) ────────────────────────────────

  function applyTrackAndPlayState() {
    const track = currentTrack
    if (!track?.file_path) {
      // Callers set isPlaying before calling here; returning silently left a
      // player that claimed to be playing forever.
      isPlaying = false
      error = 'Bài hát này không có tệp để phát'
      return
    }

    if ('mediaSession' in navigator) {
      navigator.mediaSession.metadata = new MediaMetadata({
        title: track.title,
        artist: track.artist,
        album: track.album,
        artwork: track.cover ? [{ src: track.cover, sizes: '512x512', type: 'image/jpeg' }] : []
      });
      // These were the only OS hooks without a mirroring guard (compare
      // `osMediaKey` below). macOS arbitrates Now Playing between the desktop
      // app and a browser tab, so the device that just went passive gets a
      // system Pause — and on a mirror `togglePlay()` does not pause anything
      // locally, it *forwards a pause to whoever is playing*, silencing the
      // device that just took over.
      navigator.mediaSession.setActionHandler('play', () => {
        console.info('[omni-sync] mediaSession PLAY from OS, isMirroring =', isMirroring);
        if (dispatchRoomMedia('play')) return;
        if (isMirroring) return;
        if (!isPlaying) togglePlay();
      });
      navigator.mediaSession.setActionHandler('pause', () => {
        console.info('[omni-sync] mediaSession PAUSE from OS, isMirroring =', isMirroring);
        if (dispatchRoomMedia('pause')) return;
        if (isMirroring) return;
        if (isPlaying) togglePlay();
      });
      navigator.mediaSession.setActionHandler('previoustrack', () => {
        if (dispatchRoomMedia('previous')) return;
        if (isMirroring) return;
        playPrevious();
      });
      navigator.mediaSession.setActionHandler('nexttrack', () => {
        if (dispatchRoomMedia('next')) return;
        if (isMirroring) return;
        playNext(false);
      });
    }

    // Tell Rust backend to update macOS/Windows OS Media Controls
    // The OS media controls belong to the desktop host; a browser tab has no
    // business driving them, and these commands are not exposed over HTTP.
    if (isTauri()) {
    call('update_os_metadata', {
      title: track.title || 'Unknown',
      artist: track.artist || 'Unknown',
      album: track.album || 'Unknown',
      coverUrl: track.rawCoverUrl || track.cover || null
    }).catch(silentAudioError('OS media metadata'));
    
    call('update_os_playback_state', { playing: isPlaying })
      .catch(silentAudioError('OS playback state'));
    }

    if (isPlaying) {
      const resumePos = pendingResumePos
      pendingResumePos = null
      currentRecording = recordingKey(track, streamMatches)
      playedRecordings.add(currentRecording)
      if (autoEqEnabled) {
        triggerTwoPhaseAutoEq(track)
      }
      currentTime = 0
      // Seed from the catalogue's "m:ss" so the bar has a scale before the
      // engine reports one — and keeps one for streams whose container never
      // reports a usable length. A real engine value overwrites this.
      duration = parseDurationSeconds(track.duration) ?? 0
      isReady = false
      isEngineLoaded = true
      error = null
      hasAutoAdvanced = false
      hasCountedPlay = false
      if (track.source_type === 'stream') {
        isBuffering = true
        let videoId = track.file_path
        if (videoId.startsWith('yt:')) {
          videoId = videoId.slice(3)
        }
        // Desktop-only: fingerprinting looks for a copy of the same recording
        // in the local library. A browser client has no library of its own, so
        // calling it there only ever produced a silenced 403 per track.
        if (isTauri()) {
          call('fingerprint_stream', { videoId }).catch(silentAudioError('background fingerprint'))
        }
      }
      const trackIdSnapshot = track.id
      const videoIdSnapshot = videoIdOf(track)
      // Hand the resume position to the player instead of seeking after the
      // fact: both engines can open the file at an offset, and the old
      // play-then-seek let a fraction of a second of the intro through first.
      if (resumePos != null && resumePos > 0) currentTime = resumePos
      const gen = ++playGeneration
      minAcceptedPlayGen = gen
      pendingAudioPlay = Promise.resolve(
        audio.play(track.file_path, crossfadeDuration, resumePos ?? 0, gen),
      ).then((upgraded) => {
        if (gen !== playGeneration) return
        pendingAudioPlay = null
        if (upgraded && currentTrack && currentTrack.id === trackIdSnapshot) {
          // Served straight from a local file that a previous fingerprint run
          // proved identical. This path is instant and used to be completely
          // silent, which made it look like the track was still streaming.
          currentTrack.file_path = upgraded.file_path
          currentTrack.source_type = 'file'
          // Re-point at the LOCAL track so play count, favourite and lyrics
          // are attributed to it rather than to the stream row.
          if (upgraded.local_track_id) {
            currentTrack.id = upgraded.local_track_id
          }
          // The local copy identifies the recording; every other upload of it
          // still queued behind us is now known to be a repeat.
          noteStreamMatch(videoIdSnapshot, upgraded.local_track_id)
          showUpgradeToast()
          persistState()
          if (registerOrSkipRecording(recordingKey(currentTrack, streamMatches))) return
        }
        if (upgraded && resumePos != null && resumePos > 0) {
          // The stream was swapped for a local file mid-flight, so the offset
          // we passed applied to the source that got replaced.
          Promise.resolve(audio.seek(resumePos)).catch(reportAudioError('khôi phục vị trí phát'))
          currentTime = resumePos
        }
      }).catch((err) => {
        // Ignore rejections from a superseded play() or an expected HTMLMediaElement
        // AbortError when a new track load interrupts an in-flight play() request.
        if (gen !== playGeneration || isAbortError(err)) return
        pendingAudioPlay = null
        isBuffering = false
        isPlaying = false
        if (isAutoplayBlockedSafe(err)) {
          autoplayBlocked = true
          error = null
          armPersonalGestureUnlock()
          return
        }
        if (!error) {
          error = err instanceof Error ? err.message : String(err)
        }
        // Nothing is loaded, so the next Play must reload rather than call
        // resume() on an engine that was never started.
        isEngineLoaded = false
      })
      // Apply current volume to the engine
      Promise.resolve(audio.setVolume(volume)).catch(reportAudioError('đổi âm lượng'))
      // Resolve the next track's stream URL now, while this one plays.
      // Extraction is the slowest part of starting a YouTube track and it does
      // not depend on anything the listener does next.
      // A sliding window rather than just the next one: skipping twice in a row
      // is common, and each resolution costs a round trip that is free here and
      // expensive on the critical path.
      if (isTauri()) {
        for (const next of unplayed.slice(0, 3)) {
          const path = next?.file_path
          if (typeof path === 'string' && path.startsWith('yt:')) {
            call('prefetch_stream', { videoId: path.slice(3) }).catch(
              silentAudioError('chuẩn bị bài kế tiếp'),
            )
          }
        }
      }
    } else {
      ++playGeneration
      Promise.resolve(audio.pause()).catch(reportAudioError('tạm dừng'))
    }
    // Persist state after every track change for reload recovery
    persistState()
  }

  /**
   * Drop queue entries that would play the current track's audio again.
   *
   * Called whenever a fingerprint match lands, because a match is the moment
   * two entries that read as unrelated uploads become known to be one
   * recording. Never touches `currentTrack` itself.
   */
  function pruneDuplicateQueueEntries() {
    // A mirroring device renders someone else's queue; editing it here would
    // only diverge from the owner until the next snapshot overwrote it.
    if (isMirroring) return
    const current = currentTrack
    if (!current) return
    const survivors = dedupeByRecording(
      unplayed.filter((t) => !sameRecording(t, current, streamMatches)),
      streamMatches,
    )
    if (survivors.length === unplayed.length) return
    const dropped = new Set(unplayed.filter((t) => !survivors.includes(t)))
    unplayed = survivors
    // Also out of `baseQueue`, or a repeat-all wrap would deal them back in.
    baseQueue = baseQueue.filter((t) => !dropped.has(t))
    publishState(true)
  }

  /** Record a confirmed match and let it settle the rest of the queue. */
  function noteStreamMatch(videoId: string | undefined, localTrackId: string | undefined) {
    if (!videoId || !localTrackId) return
    streamMatches.set(videoId, localTrackId)
    pruneDuplicateQueueEntries()
  }

  /**
   * Take on a recording identity, or skip the track for being a repeat.
   *
   * A fingerprint match can arrive mid-play and rename what is playing: the
   * stream that started as "some upload" turns out to be a recording this
   * pass of the queue already played. Nothing is wrong with the audio, it is
   * simply the same song a second time — which is what the listener did not
   * ask for. Returns true when the track was skipped.
   *
   * An explicit click is always honoured: asking for a song twice is allowed,
   * drifting into it by auto-advance is not.
   */
  function registerOrSkipRecording(recording: string): boolean {
    if (recording === currentRecording) return false
    if (startedByAutoAdvance && repeatMode !== 'one' && playedRecordings.has(recording)) {
      playNext(true)
      return true
    }
    currentRecording = recording
    playedRecordings.add(recording)
    return false
  }

  /**
   * Ask which queue entries are already known to be the same recording.
   *
   * Reads confirmed matches only and never starts an analysis, so a queue
   * built from a search page settles within one round trip instead of
   * discovering its duplicates ~25s into playing each of them.
   */
  function resolveQueueMatches() {
    if (!isTauri()) return
    const videoIds = [...new Set(
      baseQueue
        .map((t) => videoIdOf(t))
        .filter((id): id is string => !!id && !streamMatches.has(id)),
    )]
    if (videoIds.length === 0) return
    call<Record<string, string>>('resolve_stream_matches', { videoIds })
      .then((matches) => {
        let learned = false
        for (const [videoId, trackId] of Object.entries(matches ?? {})) {
          if (!streamMatches.has(videoId)) {
            streamMatches.set(videoId, trackId)
            learned = true
          }
        }
        if (learned) pruneDuplicateQueueEntries()
      })
      .catch(silentAudioError('nhận diện bản trùng trong hàng đợi'))
  }

  function setQueueInternal(tracks: Track[], startIndex: number) {
    if (startIndex < 0 || startIndex >= tracks.length) startIndex = 0
    const clicked = tracks[startIndex]
    // One entry per recording. A search page for a single song is a dozen
    // uploads of that song, and playing all of them is playing one song a
    // dozen times — which is what a finished track looked like it was doing.
    baseQueue = dedupeByRecording(tracks, streamMatches, clicked?.id)
    const clickedIndex = clicked ? baseQueue.findIndex((t) => t.id === clicked.id) : -1
    const index = clickedIndex >= 0 ? clickedIndex : 0
    currentTrack = baseQueue[index] ?? null
    playbackHistory = []
    playedRecordings.clear()

    const remaining = baseQueue.slice(index + 1)
    unplayed = isShuffle ? shuffleArray(remaining) : remaining
    resolveQueueMatches()
  }

  function detectYoutubeContainer(track: Track): { kind: 'playlist' | 'mix'; id: string } | null {
    const raw = youtubeVideoId(track).trim()
    if (!raw || !/^[A-Za-z0-9_-]+$/.test(raw)) return null
    if (raw.length > 11 && raw.startsWith('RD')) return { kind: 'mix', id: raw }
    if (
      raw.length > 11 &&
      (raw.startsWith('PL') ||
        raw.startsWith('OLAK5uy_') ||
        raw.startsWith('UU') ||
        raw.startsWith('FL') ||
        raw.startsWith('LL'))
    ) {
      return { kind: 'playlist', id: raw }
    }
    return null
  }

  function playTrackInternal(
    track: Track,
    tracks: Track[] | undefined,
    mode: YoutubePlaybackMode,
    collectionTitle: string | null,
    mixSeedId: string | null,
  ) {
    if (!isTauri() && !isRoomSyncActive()) {
      audio.unlockSync()
    }
    autoplayBlocked = false
    disarmPersonalGestureUnlock()
    activePlaybackMode = mode
    activeCollectionTitle = collectionTitle
    activeMixSeedId = mixSeedId
    if (tracks && tracks.length > 0) {
      const index = tracks.findIndex((t) => t.id === track.id)
      setQueueInternal(tracks, index >= 0 ? index : 0)
    } else {
      setQueueInternal([track], 0)
    }

    currentTime = 0
    pendingResumePos = null
    wasPlayingBeforeRoom = false
    isPlaying = true
    startedByAutoAdvance = false

    // Mutual exclusion: pause/stop room playback when personal audio starts
    if (isRoomSyncActive()) {
      notifyPersonalPlaybackStarted()
    } else if (isInRoomMembership()) {
      notifyPersonalPlaybackStarted()
    }

    // Claiming playback makes this the active device; others will mirror.
    // Name the device explicitly: routing by "current owner" resolved to
    // whoever had published last, which after our own publish is us.
    if (isMirroring) {
      relinquishRemote(ownerId())
    } else if (remoteSnapshot?.device_id && remoteSnapshot.device_id !== selfDeviceId && !isStale(remoteSnapshot)) {
      relinquishRemote(remoteSnapshot.device_id)
    }
    isMirroring = false
    applyTrackAndPlayState()
    persistState()
    publishState(true)
  }

  /**
   * Start playing a specific track (with deterministic self-healing fallback if a
   * legacy/stale DB entry holds a YouTube Mix `RD...` or Playlist `PL...` ID).
   */
  function playTrack(track: Track, tracks?: Track[]) {
    const container = detectYoutubeContainer(track)
    if (container) {
      if (container.kind === 'mix') {
        void startDynamicYoutubeMix(container.id, track.title || container.id)
      } else {
        void (async () => {
          try {
            const raw = (await call('youtube_playlist', { playlistId: container.id, limit: 25 })) as any[]
            const mapped = raw.map(mapRustTrack).filter((t) => !detectYoutubeContainer(t))
            if (mapped.length > 0) {
              playStaticYoutubePlaylist(mapped, track.title || container.id)
            } else {
              error = `Không tìm thấy bài hát hợp lệ trong playlist ${container.id}`
              toasts.error(error)
            }
          } catch (e) {
            error = String(e)
            toasts.error(i18n.t('search.playlist_failed', { error: String(e) }))
          }
        })()
      }
      return
    }
    playTrackInternal(track, tracks, 'single', null, null)
  }

  /** Play a single YouTube track directly without waiting for Mix expansion. */
  function playSingleYoutubeTrack(track: Track) {
    playTrackInternal(track, [track], 'single', null, null)
  }

  /** Play an expanded static YouTube playlist in order. */
  function playStaticYoutubePlaylist(tracks: Track[], title: string) {
    const valid = tracks.filter((t) => !detectYoutubeContainer(t))
    if (valid.length === 0) return
    playTrackInternal(valid[0], valid, 'playlist', title, null)
  }

  /** Start or expand a dynamic YouTube Radio Mix (`RD...` ID, URL, or 11-char seed video ID). */
  async function startDynamicYoutubeMix(
    seedOrMixId: string,
    title: string,
    initialTracks?: Track[],
  ) {
    try {
      let tracks: Track[]
      if (initialTracks && initialTracks.length > 0) {
        tracks = initialTracks.filter((t) => !detectYoutubeContainer(t))
      } else {
        const isMixId = seedOrMixId.startsWith('RD') && seedOrMixId.length > 11
        const payload = isMixId
          ? { mixId: seedOrMixId, limit: 15 }
          : seedOrMixId.startsWith('http://') || seedOrMixId.startsWith('https://')
            ? { url: seedOrMixId, limit: 15 }
            : { videoId: seedOrMixId, limit: 15 }
        const raw = (await call('youtube_mix', payload)) as any[]
        tracks = raw.map(mapRustTrack).filter((t) => !detectYoutubeContainer(t))
      }
      if (tracks.length === 0) {
        error = `Không mở được YouTube Mix (${title})`
        toasts.error(error)
        return
      }
      playTrackInternal(tracks[0], tracks, 'mix', title, seedOrMixId)
    } catch (e) {
      error = String(e)
      toasts.error(i18n.t('search.mix_failed', { error: String(e) }))
    }
  }

  /** Toggle play/pause. */
  function togglePlay() {
    if (!currentTrack) return
    if (isMirroring) {
      // Address the device we are mirroring by name. Routing by "current
      // owner" made this land on whichever device had just taken over.
      sendRemote(isPlaying ? 'pause' : 'play', undefined, remoteSnapshot?.device_id)
      return
    }
    wasPlayingBeforeRoom = false
    isPlaying = !isPlaying
    if (isPlaying) {
      if (isRoomSyncActive()) {
        notifyPersonalPlaybackStarted()
      } else if (isInRoomMembership()) {
        notifyPersonalPlaybackStarted()
      }
      if (!isTauri() && !isRoomSyncActive()) {
        audio.unlockSync()
      }
      autoplayBlocked = false
      disarmPersonalGestureUnlock()
      if (!isEngineLoaded) {
        startedByAutoAdvance = false
        applyTrackAndPlayState()
      } else {
        Promise.resolve(audio.resume()).catch((err) => {
          if (isAutoplayBlockedSafe(err)) {
            isPlaying = false
            autoplayBlocked = true
            error = null
            armPersonalGestureUnlock()
            return
          }
          // If warm resume failed because source was evicted, reload cleanly at currentTime
          if (currentTrack && isPlaying) {
            if (currentTime > 0 && pendingResumePos == null) {
              pendingResumePos = currentTime
            }
            isEngineLoaded = false
            startedByAutoAdvance = false
            applyTrackAndPlayState()
            return
          }
          isPlaying = false
          if (isTauri()) {
            call('update_os_playback_state', { playing: false }).catch(silentAudioError('OS playback state'))
          }
          publishState(true)
          reportAudioError('tiếp tục phát')(err)
        })
      }
    } else {
      ++playGeneration
      Promise.resolve(audio.pause()).catch(reportAudioError('tạm dừng'))
    }
    
    // Tell OS Controls
    if (isTauri()) {
      call('update_os_playback_state', { playing: isPlaying }).catch(silentAudioError('OS playback state'));
    }
    persistState();
    publishState(true);
  }

  /** The YouTube video id behind a track, or '' for a local file. */
  function youtubeVideoId(track: Track): string {
    if (track.video_id) return track.video_id
    const p = track.file_path
    return typeof p === 'string' && p.startsWith('yt:') ? p.slice(3) : ''
  }

  /**
   * What to play once the queue runs dry.
   *
   * For a YouTube track this asks YouTube for its own Mix — the list the
   * YouTube UI autoplays from — which is the only source that actually knows
   * what resembles the song. `get_similar_track` matches on the local library's
   * `genre` column, and a freshly streamed YouTube track has no genre, so it
   * fell through to that query's random-track fallback: autoplay after a
   * YouTube song jumped to an unrelated local file.
   *
   * Local files keep using `get_similar_track` — the library is the right
   * source there, and it needs no network.
   *
   * Tracks already queued or already played are filtered out, otherwise a mix
   * that overlaps the queue replays songs the listener just heard.
   */
  async function suggestNextTracks(track: Track): Promise<any[]> {
    const gen = playGeneration
    const videoId = youtubeVideoId(track)

    if (videoId) {
      try {
        const mix = (await call('youtube_mix', { videoId })) as any[]
        if (gen !== playGeneration) return []
        const seen = new Set([
          ...baseQueue.map((t) => t.id),
          ...playbackHistory.map((t) => t.id),
          track.id,
        ])
        const fresh = mix.filter((m) => m?.id && !seen.has(m.id))
        if (fresh.length > 0) return fresh
      } catch (e) {
        if (gen !== playGeneration) return []
        // Offline, yt-dlp missing, or YouTube refused — fall through to the
        // library rather than ending playback.
        console.warn('youtube_mix failed, falling back to library:', e)
      }
    }

    if (gen !== playGeneration) return []
    const similar = await call('get_similar_track', { trackId: track.id })
    if (gen !== playGeneration) return []
    return similar ? [similar] : []
  }

  /** Advance to the next track in the queue. */
  function playNext(autoAdvance = false) {
    if (!currentTrack) return

    // This device is not the one making sound. Advancing here would pop a
    // queue the active device has never seen — that is exactly how the two
    // ended up on different songs. Ask the owner instead.
    //
    // An auto-advance is dropped rather than forwarded: the owner's own track
    // ended too, and forwarding would skip a song.
    if (isMirroring) {
      if (!autoAdvance) sendRemote('next', undefined, remoteSnapshot?.device_id)
      return
    }
    if (!autoAdvance && !isTauri() && !isRoomSyncActive()) {
      audio.unlockSync()
      autoplayBlocked = false
      disarmPersonalGestureUnlock()
    }

    // If auto-advancing (e.g. track ended or crossfade triggered) and repeat is set to one
    if (autoAdvance && repeatMode === 'one') {
      // Replay the exact same track
      currentTime = 0
      isPlaying = true
      applyTrackAndPlayState()
      publishState(true)
      return
    }

    if (unplayed.length === 0) {
      if (repeatMode !== 'none' && baseQueue.length > 0) {
        let nextPool = [...baseQueue]
        if (isShuffle) {
          nextPool = shuffleArray(nextPool)
          if (nextPool.length > 1 && nextPool[0].id === currentTrack.id) {
            nextPool.push(nextPool.shift()!)
          }
        }
        playbackHistory.push(currentTrack)
        if (playbackHistory.length > 100) playbackHistory.shift()
        // A wrap starts a new pass, so everything is allowed to play again.
        playedRecordings.clear()
        currentTrack = nextPool[0]
        unplayed = nextPool.slice(1)
      } else {
        // End of queue: refill from suggestions instead of stopping.
        if (currentTrack) {
          const wasAutoAdvance = autoAdvance
          const gen = playGeneration
          suggestNextTracks(currentTrack).then((suggestions: any[]) => {
            if (gen !== playGeneration) return
            if (suggestions.length > 0) {
              for (const s of suggestions) addToQueue(mapRustTrack(s))
              playNext(wasAutoAdvance)
            } else {
              // No similar track found, reset to start of queue
              isPlaying = false
              if (baseQueue.length > 0) {
                currentTrack = baseQueue[0]
                unplayed = baseQueue.slice(1)
              }
              currentTime = 0
              Promise.resolve(audio.seek(0)).catch(reportAudioError('tua bài hát'))
              Promise.resolve(audio.pause()).catch(reportAudioError('tạm dừng'))
            }
          }).catch(() => {
            if (gen !== playGeneration) return
            isPlaying = false
            Promise.resolve(audio.pause()).catch(reportAudioError('tạm dừng'))
          })
        } else {
          // currentTrack is null (should rarely happen here)
          isPlaying = false
          if (baseQueue.length > 0) {
            currentTrack = baseQueue[0]
            unplayed = baseQueue.slice(1)
          }
          currentTime = 0
          Promise.resolve(audio.seek(0)).catch(reportAudioError('tua bài hát'))
          Promise.resolve(audio.pause()).catch(reportAudioError('tạm dừng'))
        }
        return
      }
    } else {
      playbackHistory.push(currentTrack)
      if (playbackHistory.length > 100) playbackHistory.shift()
      const { next, skipped, rest } = takeNextDistinct(
        unplayed,
        playedRecordings,
        streamMatches,
      )
      if (skipped.length > 0) {
        const dropped = new Set(skipped)
        baseQueue = baseQueue.filter((t) => !dropped.has(t))
      }
      unplayed = rest
      currentTrack = next
    }

    currentTime = 0
    isPlaying = true
    startedByAutoAdvance = autoAdvance
    applyTrackAndPlayState()
    // Tell the other devices immediately, so they mirror this choice rather
    // than waiting a second and, worse, making their own.
    publishState(true)

    // Proactive Radio Mix refill: keep dynamic Mix playing continuously without stalling.
    if (
      activePlaybackMode === 'mix' &&
      unplayed.length <= 2 &&
      !isRefillingMix &&
      currentTrack &&
      !isMirroring
    ) {
      const refillGen = playGeneration
      const seedTrack = currentTrack
      isRefillingMix = true
      suggestNextTracks(seedTrack)
        .then((suggestions: any[]) => {
          if (refillGen !== playGeneration || activePlaybackMode !== 'mix') return
          const existingIds = new Set([
            ...(currentTrack ? [currentTrack.id] : []),
            ...unplayed.map((t) => t.id),
            ...playbackHistory.map((t) => t.id),
          ])
          for (const s of suggestions) {
            const mapped = mapRustTrack(s)
            if (mapped?.id && !existingIds.has(mapped.id)) {
              existingIds.add(mapped.id)
              unplayed = [...unplayed, mapped]
              baseQueue = [...baseQueue, mapped]
            }
          }
          publishedQueueSig = ''
          publishState(true)
        })
        .catch(() => {})
        .finally(() => {
          isRefillingMix = false
        })
    }
  }

  /** Go back to the previous track in history. */
  function playPrevious() {
    if (!currentTrack) return
    if (isMirroring) {
      sendRemote('previous', undefined, remoteSnapshot?.device_id)
      return
    }
    if (!isTauri() && !isRoomSyncActive()) {
      audio.unlockSync()
      autoplayBlocked = false
      disarmPersonalGestureUnlock()
    }

    // If we're past 3 seconds, restart current track
    if (currentTime > 3) {
      currentTime = 0
      pendingResumePos = null
      if (!isEngineLoaded) {
        if (isPlaying) applyTrackAndPlayState()
      } else {
        Promise.resolve(audio.seek(0)).catch(reportAudioError('tua bài hát'))
      }
      persistState()
      publishState(true)
      return
    }

    if (playbackHistory.length > 0) {
      unplayed.unshift(currentTrack)
      // It is queued up again, so this pass has not heard it after all —
      // otherwise stepping back would make the next advance skip straight
      // over the track we just stepped away from.
      playedRecordings.delete(recordingKey(currentTrack, streamMatches))
      currentTrack = playbackHistory.pop()!

      currentTime = 0
      pendingResumePos = null
      isPlaying = true
      startedByAutoAdvance = false
      applyTrackAndPlayState()
      publishState(true)
    } else {
      currentTime = 0
      pendingResumePos = null
      if (!isEngineLoaded) {
        if (isPlaying) applyTrackAndPlayState()
      } else {
        Promise.resolve(audio.seek(0)).catch(reportAudioError('tua bài hát'))
      }
      persistState()
      publishState(true)
    }
  }

  /** Apply a shuffle state locally, rebuilding the upcoming order. */
  function applyShuffle(next: boolean) {
    isShuffle = next
    if (!currentTrack) return
    if (isShuffle) {
      unplayed = shuffleArray(unplayed)
    } else {
      const currentIndex = baseQueue.findIndex(t => t.id === currentTrack!.id)
      unplayed = currentIndex >= 0 ? baseQueue.slice(currentIndex + 1) : []
    }
  }

  function toggleShuffle() {
    // Shuffle and repeat belong to the session, and the owner's snapshot
    // rewrites both once a second — so a mirror that flipped them locally
    // watched the button spring back on its own.
    if (isMirroring) {
      sendRemote('set_shuffle', isShuffle ? 0 : 1, ownerId())
      return
    }
    applyShuffle(!isShuffle)
  }

  function toggleRepeat() {
    const next = repeatMode === 'none' ? 'all' : repeatMode === 'all' ? 'one' : 'none'
    if (isMirroring) {
      sendRemote('set_repeat', undefined, ownerId(), { mode: next })
      return
    }
    repeatMode = next
  }

  function cyclePlaybackMode() {
    if (isMirroring) {
      // One button, two pieces of session state: express it as the two
      // commands the owner already understands.
      if (!isShuffle && repeatMode === 'none') sendRemote('set_shuffle', 1, ownerId())
      else if (isShuffle) {
        sendRemote('set_shuffle', 0, ownerId())
        sendRemote('set_repeat', undefined, ownerId(), { mode: 'all' })
      } else sendRemote('set_repeat', undefined, ownerId(), { mode: 'none' })
      return
    }
    if (!isShuffle && repeatMode === 'none') {
      isShuffle = true
      repeatMode = 'none'
      if (currentTrack) {
        unplayed = shuffleArray(unplayed)
      }
    } else if (isShuffle) {
      isShuffle = false
      repeatMode = 'all'
      if (currentTrack) {
        const currentIndex = baseQueue.findIndex(t => t.id === currentTrack!.id)
        unplayed = currentIndex >= 0 ? baseQueue.slice(currentIndex + 1) : []
      }
    } else if (repeatMode === 'all') {
      isShuffle = false
      repeatMode = 'one'
    } else if (repeatMode === 'one') {
      isShuffle = false
      repeatMode = 'none'
    }
  }

  /**
   * Seek to a specific time in seconds.
   */
  function seek(seconds: number): void {
    const durationLimit = duration || Infinity
    const clamped = Math.max(0, Math.min(seconds, durationLimit))
    currentTime = clamped
    if (isMirroring) {
      // Paint optimistically; the owner's next snapshot is the truth.
      sendRemote('seek', clamped, remoteSnapshot?.device_id)
      return
    }
    
    if (!isEngineLoaded) {
      pendingResumePos = clamped // Save for when the engine actually loads on Play
    } else {
      pendingResumePos = null // Ensure seek overrides any pending resume position
      Promise.resolve(audio.seek(clamped)).catch(reportAudioError('tua bài hát'))
    }
    
    persistState()
  }

  /** Set volume from 0–100. */
  function setVolume(value: number) {
    volume = Math.max(0, Math.min(100, value))
    // Keep the local engine in step even while mirroring: it is silent now,
    // but it is what plays when this device takes over. Skip touching the shared
    // Desktop engine while Room audio actively owns local playback.
    if (!isRoomSyncActive()) {
      Promise.resolve(audio.setVolume(volume)).catch(reportAudioError('đổi âm lượng'))
    }
    safeLocalSet('volume', volume.toString())
    // The slider has to reach the device that is actually making sound —
    // otherwise it moved nothing at all.
    if (isMirroring) sendRemote('set_volume', volume, ownerId())
  }

  function setCrossfadeDuration(value: number) {
    crossfadeDuration = Math.max(0, Math.min(12, value));
    safeLocalSet('crossfadeDuration', crossfadeDuration.toString());
  }

  function toggleMute() {
    if (volume > 0) {
      previousVolume = volume
      setVolume(0)
    } else {
      setVolume(previousVolume > 0 ? previousVolume : 80)
    }
  }

  // ── Queue editing ────────────────────────────────────────────────────
  //
  // A mirroring device does not own the queue: it renders the owner's, and the
  // owner's next snapshot overwrites whatever it changed. Editing locally
  // therefore looked like it worked for about a second and then silently undid
  // itself. Each of these forwards instead, and the change comes back in the
  // snapshot. The local edit is still applied first so the list does not lag a
  // round-trip behind the finger that moved it.

  /** The device we are mirroring, i.e. who to address queue changes to. */
  function ownerId(): string | undefined {
    return remoteSnapshot?.device_id
  }

  /** Rebuild a track that arrived over the wire, cover URLs and all. */
  function wireTrack(raw: unknown): Track | null {
    if (!raw) return null
    const t = fromWireTrack(raw as Track, resolveCoverUrl)
    return t ? (normalizeTrack(t) as Track) : null
  }

  function enqueueLocal(track: Track) {
    baseQueue = [...baseQueue, track]
    unplayed = [...unplayed, track]
  }

  function insertNextLocal(track: Track) {
    unplayed = [track, ...unplayed]
  }

  /** Reorder `unplayed` to match `ids`; anything unnamed keeps its order after. */
  function applyQueueOrder(ids: string[]) {
    const byId = new Map(unplayed.map((t) => [String(t.id), t]))
    const ordered: Track[] = []
    for (const id of ids) {
      const t = byId.get(String(id))
      if (t) {
        ordered.push(t)
        byId.delete(String(id))
      }
    }
    // Tracks the sender did not know about (added since it last mirrored)
    // must survive rather than vanish from the owner's queue.
    unplayed = [...ordered, ...unplayed.filter((t) => byId.has(String(t.id)))]
  }

  /** Jump to a track that is already queued, or play it outright. */
  function jumpToLocal(track: Track) {
    const index = unplayed.findIndex((t) => t.id === track.id)
    if (index >= 0) {
      reorderLocal(index, 0)
      playNext()
    } else {
      playTrack(track)
    }
  }

  function reorderLocal(from: number, to: number) {
    if (from < 0 || from >= unplayed.length || to < 0 || to >= unplayed.length) return
    const newUnplayed = [...unplayed]
    const [moved] = newUnplayed.splice(from, 1)
    newUnplayed.splice(to, 0, moved)
    unplayed = newUnplayed
  }

  /** Append a track to the end of the queue without interrupting playback. */
  function addToQueue(track: Track) {
    if (isMirroring) {
      sendRemote('enqueue', undefined, ownerId(), { track: toWireTrack(track) })
      return
    }
    enqueueLocal(track)
  }

  /** Replace the entire queue and start from a specific index. */
  function setQueue(tracks: Track[], startIndex = 0) {
    if (isRoomSyncActive() || isInRoomMembership()) {
      notifyPersonalPlaybackStarted()
    }
    // Claiming playback, exactly like playTrack: without this a caller could
    // start a second, parallel session on top of the one being mirrored.
    if (isMirroring) {
      relinquishRemote(ownerId())
    } else if (remoteSnapshot?.device_id && remoteSnapshot.device_id !== selfDeviceId && !isStale(remoteSnapshot)) {
      relinquishRemote(remoteSnapshot.device_id)
    }
    isMirroring = false
    setQueueInternal(tracks, startIndex)
    currentTime = 0
    pendingResumePos = null
    wasPlayingBeforeRoom = false
    isPlaying = currentTrack !== null
    startedByAutoAdvance = false
    applyTrackAndPlayState()
    persistState()
    publishState(true)
  }

  /** Insert a track immediately next in the queue. */
  function insertNext(track: Track) {
    if (isMirroring) {
      sendRemote('insert_next', undefined, ownerId(), { track: toWireTrack(track) })
      return
    }
    insertNextLocal(track)
  }

  /** Reorder the unplayed queue array (for drag & drop). */
  function reorderUnplayed(from: number, to: number) {
    reorderLocal(from, to)
    if (isMirroring) {
      sendRemote('reorder_queue', undefined, ownerId(), {
        ids: unplayed.map((t) => String(t.id)),
      })
    }
  }

  /**
   * Play a track the user picked out of the queue list.
   *
   * On a mirror this used to be a dead click — there was no way to say "jump
   * to this one", only "next", which would have played the owner's next track
   * instead of the one under the cursor.
   */
  function playQueued(track: Track, index: number) {
    if (isMirroring) {
      sendRemote('play_track', undefined, ownerId(), { track: toWireTrack(track) })
      return
    }
    if (index >= 0) {
      reorderLocal(index, 0)
      playNext()
    } else {
      playTrack(track)
    }
  }

  // ── EQ control (sends to Rust engine) ────────────────────────────────

  function setEqBand(index: number, gain: number) {
    eqBands[index] = gain
    Promise.resolve(audio.setEqBand(index, gain)).catch(reportAudioError('áp dụng EQ'))
    // `eqBands` is restored from the saved player state, but nothing wrote it
    // back here — a slider move (or an EQ change asked for in chat) was lost on
    // the next reload unless some unrelated event happened to save first.
    persistState()
  }

  // ── Auto-EQ: Two-Phase Intelligent Equalization (G6) ──────────────────

  const trackEqMemoryCache = new Map<string, number[]>()
  let autoEqTimer: ReturnType<typeof setTimeout> | null = null
  let eqBlendTimer: ReturnType<typeof setInterval> | null = null

  function cancelEqTimers() {
    if (autoEqTimer) {
      clearTimeout(autoEqTimer)
      autoEqTimer = null
    }
    if (eqBlendTimer) {
      clearInterval(eqBlendTimer)
      eqBlendTimer = null
    }
  }

  /**
   * Smoothly ramps eqBands from current values to target values over durationMs
   * using 15 intermediate steps with cosine smoothing to prevent audible clicks.
   */
  function smoothlyBlendEq(targetBands: number[], durationMs = 600) {
    if (eqBlendTimer) {
      clearInterval(eqBlendTimer)
      eqBlendTimer = null
    }
    const steps = 15
    const stepInterval = Math.max(20, Math.floor(durationMs / steps))
    const startBands = [...eqBands]
    let currentStep = 0

    eqBlendTimer = setInterval(() => {
      currentStep++
      const progress = Math.min(1.0, currentStep / steps)
      // Cosine smoothing: 0.5 * (1 - cos(pi * progress))
      const smoothProgress = 0.5 * (1 - Math.cos(Math.PI * progress))

      for (let i = 0; i < 10; i++) {
        const start = startBands[i] ?? 0
        const target = targetBands[i] ?? 0
        const current = Math.round((start + (target - start) * smoothProgress) * 10) / 10
        const clamped = Math.max(-12, Math.min(12, current))
        eqBands[i] = clamped
        Promise.resolve(audio.setEqBand(i, clamped)).catch(reportAudioError('áp dụng EQ'))
      }

      if (currentStep >= steps) {
        if (eqBlendTimer) {
          clearInterval(eqBlendTimer)
          eqBlendTimer = null
        }
        persistState()
      }
    }, stepInterval)
  }

  function triggerTwoPhaseAutoEq(track: Track) {
    if (!autoEqEnabled || !track) return
    cancelEqTimers()

    const trackId = track.id
    // ── Phase 1 (< 1ms): Instant Cache or Heuristic Application ──
    const memCached = trackEqMemoryCache.get(trackId)
    if (memCached && memCached.length === 10) {
      memCached.forEach((val, i) => {
        eqBands[i] = val
        Promise.resolve(audio.setEqBand(i, val)).catch(reportAudioError('áp dụng EQ'))
      })
      persistState()
      return
    }

    // Apply instant System-1 heuristic immediately
    const s1Curve = computeSystemOneHeuristic(track)
    s1Curve.forEach((val, i) => {
      eqBands[i] = val
      Promise.resolve(audio.setEqBand(i, val)).catch(reportAudioError('áp dụng EQ'))
    })
    persistState()

    // Asynchronously check SQLite WAL cache (<0.5ms)
    call('get_cached_track_eq', { trackId })
      .then((dbCached: any) => {
        if (currentTrack?.id !== trackId) return // Track changed while reading DB
        if (Array.isArray(dbCached) && dbCached.length === 10) {
          trackEqMemoryCache.set(trackId, dbCached)
          smoothlyBlendEq(dbCached, 300)
          return
        }

        // ── Phase 2: Debounce 2.5s -> System-2 LLM blend -> SQLite Cache ──
        autoEqTimer = setTimeout(async () => {
          if (!autoEqEnabled || currentTrack?.id !== trackId) return
          try {
            const result: any = await call('analyze_eq', {
              title: track.title || '',
              artist: track.artist || '',
              album: track.album || '',
              genre: track.genre || '',
              model: '', // Backend resolves from app_settings
              apiKey: '', // Backend resolves from keychain
              apiBaseUrl: '', // Backend resolves from app_settings
              trackId,
            })
            if (currentTrack?.id === trackId && Array.isArray(result?.bands) && result.bands.length === 10) {
              trackEqMemoryCache.set(trackId, result.bands)
              smoothlyBlendEq(result.bands, 600)
              console.info('Auto-EQ Phase 2 blend completed for', track.title)
            }
          } catch (err) {
            console.warn('Auto-EQ Phase 2 skipped/failed, staying on System-1 curve:', err)
          }
        }, 2500)
      })
      .catch((err) => {
        console.warn('Failed to query SQLite EQ cache:', err)
      })
  }

  function analyzeAndApplyEQ() {
    if (currentTrack) {
      triggerTwoPhaseAutoEq(currentTrack)
    }
  }

  function scheduleAutoEQ() {
    if (!autoEqEnabled || !currentTrack) return
    triggerTwoPhaseAutoEq(currentTrack)
  }

  return {
    // Read-only reactive state (use getters so consumers stay reactive)
    get currentTrack() {
      return currentTrack
    },
    get isPlaying() {
      return isPlaying
    },
    get isBuffering() {
      return isBuffering
    },
    get bufferProgress() {
      return bufferProgress
    },
    get volume() {
      return volume
    },
    get currentTime() {
      return currentTime
    },
    get duration() {
      return duration
    },
    get queue() {
      return baseQueue
    },
    get tracks() {
      return libraryTracks
    },
    get unplayed() {
      return unplayed
    },
    get playbackHistory() {
      return playbackHistory
    },
    get isShuffle() {
      return isShuffle
    },
    get repeatMode() {
      return repeatMode
    },
    get isReady() {
      return isReady
    },
    get error() {
      return error
    },
    get upgradeToastMessage() {
      return upgradeToastMessage
    },
    /** True when another device is playing and this one only mirrors it. */
    get isMirroring() {
      return isMirroring
    },
    /** Name of the device currently making sound, when it is not this one. */
    get activeDeviceName() {
      return isMirroring ? (remoteSnapshot?.device_name ?? 'Thiết bị khác') : null
    },
    /** Take playback back onto this device, from wherever it is now. */
    takeOverPlayback() {
      console.info('[omni-sync] takeOverPlayback', {
        from: remoteSnapshot?.device_name,
        track: currentTrack?.title,
        source: currentTrack?.source_type,
        pos: currentTime,
        engineLoaded: isEngineLoaded,
      })
      if (!currentTrack) return
      // Refuse before touching any state: a takeover that cannot play leaves
      // the player claiming to play while frozen at the mirrored position.
      if (!currentTrack.file_path) {
        error = 'Bài hát này không có tệp để phát trên thiết bị này'
        return
      }
      notifyPersonalPlaybackStarted()
      // Stream tracks used to be refused here: a browser had no way to fetch
      // YouTube audio. `/api/stream` now relays it, so taking over a stream
      // from another device works like taking over a local file.
      // Name the device we are taking from: our own publish below may reach
      // the server first, and an owner-derived target would then be us.
      relinquishRemote(remoteSnapshot?.device_id)
      // Continue the *other device's* session, not this one's. Without this the
      // device that took over kept its own queue and the two drifted apart from
      // the very next track.
      const inherited = (remoteSnapshot?.queue ?? [])
        .map((t) => normalizeTrack(fromWireTrack(t as Track, resolveCoverUrl)))
        .filter(Boolean) as Track[]
      if (inherited.length > 0) {
        unplayed = inherited
        baseQueue = [currentTrack, ...inherited]
        publishedQueueSig = ''
      }
      if (!isTauri() && !isRoomSyncActive()) {
        audio.unlockSync()
      }
      isMirroring = false
      wasPlayingBeforeRoom = false
      autoplayBlocked = false
      disarmPersonalGestureUnlock()
      isPlaying = true
      // Pick up where the other device was, rather than restarting the track.
      pendingResumePos = currentTime > 0 ? currentTime : null
      startedByAutoAdvance = false
      // Publish ownership before <audio> opens /api/stream range requests so the
      // mutation does not queue behind media fetches under HTTP/1.1 socket limits.
      publishState(true)
      applyTrackAndPlayState()
    },
    get previousVolume() { return previousVolume },
    get crossfadeDuration() { return crossfadeDuration },
    get autoEqEnabled() { return autoEqEnabled },
    get wasPlayingBeforeRoom() { return wasPlayingBeforeRoom },
    get autoplayBlocked() { return autoplayBlocked },
    get activePlaybackMode() { return activePlaybackMode },
    get activeCollectionTitle() { return activeCollectionTitle },
    get activeMixSeedId() { return activeMixSeedId },

    playTrack,
    playSingleYoutubeTrack,
    playStaticYoutubePlaylist,
    startDynamicYoutubeMix,
    playQueued,
    togglePlay,
    unlockPersonalAudio,
    stop() {
      isMirroring = false
      wasPlayingBeforeRoom = false
      autoplayBlocked = false
      disarmPersonalGestureUnlock()
      isPlaying = false
      isEngineLoaded = false
      currentTime = 0
      pendingResumePos = null
      audio.stop()
      publishState(true)
    },
    /**
     * Suspend personal playback while listening to a Room without wiping
     * `currentTrack`, `currentTime`, or `unplayed` queue — keeping the Personal
     * audio channel/element warm in memory so switching back is instant.
     */
    suspendForRoom() {
      autoplayBlocked = false
      disarmPersonalGestureUnlock()
      const inFlightPlay = pendingAudioPlay
      const activeBeforeSuspend = isPlaying || inFlightPlay !== null
      if (activeBeforeSuspend) {
        wasPlayingBeforeRoom = true
      }
      ++playGeneration
      pendingAudioPlay = null
      isMirroring = false
      isPlaying = false
      isBuffering = false
      if (inFlightPlay && isTauri() && currentTrack?.source_type === 'stream') {
        // Cold YouTube stream extraction was still in flight on Tauri; abort it cleanly
        // so it cannot finish downloading and start playing Personal audio later.
        isEngineLoaded = false
        if (currentTime > 0) {
          pendingResumePos = currentTime
        }
        Promise.resolve(audio.stop()).catch(silentAudioError('stop interrupted personal load'))
      } else if (isEngineLoaded) {
        // Keep the isolated Personal channel/element warm at exact frame!
        Promise.resolve(audio.pause()).catch(silentAudioError('suspend personal audio'))
        if (inFlightPlay) {
          inFlightPlay.then(() => {
            if (!isPlaying && isEngineLoaded) {
              Promise.resolve(audio.pause()).catch(silentAudioError('suspend late personal audio'))
            }
          }).catch(() => {})
        }
      } else if (currentTime > 0) {
        pendingResumePos = currentTime
      }
      persistState()
    },
    /**
     * Restore local personal volume, playback state, and OS Now Playing metadata
     * when switching playback source from Room back to Personal.
     */
    restorePersonalContext(opts?: { autoResume?: boolean }) {
      Promise.resolve(audio.setVolume(volume)).catch(silentAudioError('restore personal volume'))
      const shouldAutoResume = Boolean(
        opts?.autoResume && wasPlayingBeforeRoom && currentTrack && !isMirroring,
      )
      wasPlayingBeforeRoom = false

      if (shouldAutoResume && currentTrack) {
        isPlaying = true
        if (isEngineLoaded) {
          Promise.resolve(audio.resume()).catch(() => {
            if (currentTrack && isPlaying) {
              if (currentTime > 0 && pendingResumePos == null) {
                pendingResumePos = currentTime
              }
              isEngineLoaded = false
              startedByAutoAdvance = false
              applyTrackAndPlayState()
            }
          })
        } else {
          if (currentTime > 0 && pendingResumePos == null) {
            pendingResumePos = currentTime
          }
          startedByAutoAdvance = false
          applyTrackAndPlayState()
        }
      } else {
        isPlaying = false
        isBuffering = false
        if (isEngineLoaded) {
          Promise.resolve(audio.pause()).catch(silentAudioError('ensure personal paused'))
        }
      }

      if (currentTrack) {
        if (typeof navigator !== 'undefined' && 'mediaSession' in navigator) {
          try {
            navigator.mediaSession.metadata = new MediaMetadata({
              title: currentTrack.title,
              artist: currentTrack.artist,
              album: currentTrack.album,
              artwork: currentTrack.cover
                ? [{ src: currentTrack.cover, sizes: '512x512', type: 'image/jpeg' }]
                : [],
            })
            navigator.mediaSession.playbackState = isPlaying ? 'playing' : 'paused'
          } catch {}
        }
        if (isTauri()) {
          call('update_os_metadata', {
            title: currentTrack.title || 'Unknown',
            artist: currentTrack.artist || 'Unknown',
            album: currentTrack.album || 'Unknown',
            coverUrl: currentTrack.rawCoverUrl || currentTrack.cover || null,
          }).catch(silentAudioError('OS media metadata'))
          call('update_os_playback_state', { playing: isPlaying }).catch(
            silentAudioError('OS playback state'),
          )
        }
      } else {
        releaseOsPlayback()
      }
      persistState()
      publishState(true)
    },
    playNext,
    playPrevious,
    toggleShuffle,
    toggleRepeat,
    seek,
    setVolume,
    setCrossfadeDuration,
    toggleMute,
    addToQueue,
    setQueue,
    insertNext,
    purgeMissingTracks,
    reorderUnplayed,
    cyclePlaybackMode,
    setEqBand,
    eqFrequencies,
    get upcomingQueue() {
      return unplayed.slice(0, 20).map((t) => ({ id: t.id, title: t.title, artist: t.artist }))
    },
    get eqBands() {
      return eqBands
    },
    get activePreset() {
      return activePreset
    },
    setActivePreset(preset: string | null) {
      activePreset = preset
    },
    setAutoEqEnabled(enabled: boolean) {
      autoEqEnabled = enabled
      if (enabled) {
        if (currentTrack) triggerTwoPhaseAutoEq(currentTrack)
      } else {
        cancelEqTimers()
        // Reset all bands to flat
        eqBands.forEach((_, i) => {
          eqBands[i] = 0
          Promise.resolve(audio.setEqBand(i, 0)).catch(reportAudioError('đặt lại EQ'))
        })
      }
    },
    /** Force-reset audio pipeline back to flat EQ. */
    resetAudioPipeline() {
      cancelEqTimers()
      eqBands.forEach((_, i) => {
        eqBands[i] = 0
        Promise.resolve(audio.setEqBand(i, 0)).catch(reportAudioError('đặt lại EQ'))
      })
      autoEqEnabled = false
    },
    /** Teardown background timers and resources. */
    destroy() {
      disarmPersonalGestureUnlock()
      clearInterval(mirrorWatchdog)
      cleanupAutoResync()
      cleanupAuthTokenListener()
      if (typeof window !== 'undefined' && typeof window.removeEventListener === 'function') {
        window.removeEventListener('omni-refresh-playback-snapshot', runInitialSnapshotFetch)
      }
    }
  }
}

/** Global singleton audio state used across the application. */
let state: ReturnType<typeof createAudioState>
state = createAudioState()
export const audioState = state!

/**
 * Parse a "m:ss" duration string (or raw numeric seconds from wire payloads)
 * back into seconds. Returns 0 for malformed input instead of throwing.
 */
export function parseDurationString(d: string | number | null | undefined): number {
  if (typeof d === 'string' && (!d.includes(':') || d.split(':').length !== 2)) {
    // Preserve legacy parseDurationString contract tested in audio-utils.test.ts ('42' -> 0, '1:2:3' -> 0)
    return 0
  }
  return parseDurationSeconds(d) ?? 0
}

/** Instant local System-1 expected-value rubric curve (<0.05ms) */
export function computeSystemOneHeuristic(track: { title?: string; artist?: string; album?: string; genre?: string }): number[] {
  const combined = `${track.title || ''} ${track.artist || ''} ${track.album || ''} ${track.genre || ''}`.toLowerCase()
  if (/hip.?hop|rap|trap|drill|phonk|edm|dance|house|electronic|bass/.test(combined)) {
    return [3.5, 4.0, 2.0, -0.6, -0.2, 0.5, 1.2, 2.0, 3.0, 3.2]
  } else if (/rock|metal|punk|indie|guitar|alternative/.test(combined)) {
    return [2.0, 3.0, 1.0, -1.2, -0.4, 0.8, 2.6, 3.2, 2.5, 1.8]
  } else if (/acoustic|folk|singer|ballad|piano|classical|jazz/.test(combined)) {
    return [1.5, 1.8, 0.8, -0.6, 0.2, 1.4, 2.2, 2.8, 3.2, 2.5]
  } else if (/pop|synth|r&b|soul/.test(combined)) {
    return [2.0, 2.5, 1.2, -0.4, 0.0, 1.2, 2.0, 2.2, 2.5, 2.0]
  }
  return [1.5, 1.5, 0.5, 0, 0, 0, 0.5, 1.5, 1.5, 1.0] // Balanced default
}
