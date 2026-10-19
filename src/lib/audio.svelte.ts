import { call, subscribe, fileUrl, isTauri } from './backend'
import { WebAudioPlayer, isAbortError } from './webAudio'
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
} from './deviceSync'
import { getDownloadQuality, getAutoFixMetadata } from './settingsState.svelte.ts'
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

/**
 * Track payload shared between the Tauri backend and the Svelte frontend.
 * `duration` is formatted as "m:ss" for display; the backend sends seconds,
 * and App.svelte maps it before passing tracks around.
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

export function resolveCoverUrl(coverUrl?: string | null): string | undefined {
  if (!coverUrl) return undefined;
  if (coverUrl.startsWith('http://') || coverUrl.startsWith('https://') || coverUrl.startsWith('data:')) {
    return coverUrl;
  }
  let path = coverUrl;
  if (path.startsWith('asset://localhost')) {
    path = path.substring('asset://localhost'.length);
  }
  try {
    return fileUrl(path);
  } catch (e) {
    return coverUrl;
  }
}

export function mapRustTrack(t: any): Track {
  const rawCover = t.cover || t.cover_url || t.coverUrl;
  return {
    id: t.id,
    title: t.title,
    artist: t.artist,
    album: t.album,
    duration: t.duration !== undefined && typeof t.duration === 'number' ? formatDuration(t.duration) : (t.duration || '0:00'),
    cover: resolveCoverUrl(rawCover),
    file_path: t.file_path || t.filePath,
    source_type: t.source_type || t.sourceType || 'file',
    video_id: t.video_id || t.videoId,
    is_favorite: t.is_favorite || t.isFavorite || false,
    play_count: t.play_count || t.playCount || 0,
    genre: t.genre,
    rawCoverUrl: rawCover
  };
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
    toasts.error(`Không thực hiện được: ${action}`)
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
function createAudioBridge(cb: {
  onPosition: (s: number, playing: boolean) => void
  onDuration: (s: number) => void
  onEnded: () => void
  onError: (m: string) => void
}) {
  const web = isTauri() ? null : new WebAudioPlayer(cb)

  return {
    /** True when playback happens in this browser rather than on the desktop. */
    isLocalWeb: web !== null,
    /** `startAt` starts the track there instead of at 0:00. */
    async play(filePath: string, crossfadeDuration: number, startAt = 0) {
      if (web) {
        await web.play(filePath, startAt)
        return null
      }
      return call<{ file_path: string; local_track_id: string } | null>('audio_play', {
        filePath,
        crossfadeDuration,
        startOffset: startAt,
      })
    },
    pause() {
      if (web) return web.pause()
      return call('audio_pause')
    },
    resume() {
      if (web) return web.resume()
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
  /** Volume level from 0–100. */
  let volume = $state(80)
  /** Saved volume to restore after unmuting. */
  let previousVolume = $state<number>(1.0)
  let upgradeToastMessage = $state<string | null>(null)
  /** Crossfade duration in seconds. */
  let crossfadeDuration = $state(parseInt(localStorage.getItem('crossfadeDuration') || '0', 10))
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
  /** True once enough metadata has loaded to know the duration. */
  let isReady = $state(false)
  /** True if the track has actually been loaded into the backend engine. */
  let isEngineLoaded = $state(false)
  /** Last playback error message, or null when healthy. */
  let error: string | null = $state(null)
  /** One-shot resume position (seconds) set only during session restore. */
  let pendingResumePos: number | null = $state(null)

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
  const selfDeviceId = deviceId()
  const selfDeviceName = deviceName()
  let lastPublishAt = 0

  /**
   * In browser mode the position/duration/ended signals come from the local
   * Web Audio element rather than from Rust events, so they are wired here.
   */
  const audio = createAudioBridge({
    onPosition: (pos, playing) => {
      currentTime = pos
      if (currentTrack) isPlaying = playing
      if (playing && error) error = null
      // Only the WebAudioPlayer reaches this callback, and publishState is
      // throttled to 1/s. Without it a browser that owns playback never
      // refreshes its snapshot, which goes stale after 30s and drops every
      // other device out of mirroring while it is still audible.
      publishState()
    },
    onDuration: (d) => {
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
      // A mirroring device renders someone else's session; it must not advance.
      if (isMirroring) return
      if (!currentTrack) return
      markCurrentPlayed()
      playNext(true)
    },
    onError: (m) => {
      error = m
      isBuffering = false
      isPlaying = false
    },
  })

  /**
   * Push our state so other devices can mirror it. Throttled: position ticks
   * ~4x/second and every push is a broadcast to every connected client.
   */
  function publishState(force = false) {
    if (isMirroring) return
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
    isMirroring = false
    isPlaying = false
    isEngineLoaded = false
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

  /** Adopt another device's state for display without starting local audio. */
  function applyRemoteSnapshot(snap: PlaybackSnapshot) {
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
      ++playGeneration
      // Our own engine no longer holds what this player is showing, so the next
      // Play must reload the track rather than resume() whatever is still
      // loaded — that used to start a different song than the one on screen.
      isEngineLoaded = false
      Promise.resolve(audio.pause()).catch(() => {})
      // Hand Now Playing back to the OS. A device that still claims it keeps
      // receiving the media keys and macOS's own arbitration pauses — which is
      // how a passive device ended up telling the active one to stop.
      releaseOsPlayback()
    }
    // The sending device's cover URL is meaningless here; rebuild it locally.
    if (snap.track) currentTrack = fromWireTrack(snap.track as Track, resolveCoverUrl) as Track
    // Adopt the owner's queue so the up-next list is truthful, and so this
    // device continues the same session however it later becomes active.
    // Only on a real array: `undefined` means "unchanged", not "empty".
    if (Array.isArray(snap.queue)) {
      unplayed = snap.queue
        .map((t) => fromWireTrack(t as Track, resolveCoverUrl))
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
    if (!e.payload || e.payload.device_id === selfDeviceId) return
    applyRemoteSnapshot(e.payload)
  })

  // Remote transport commands are executed ONLY by the active device.
  subscribe<{
    command: string
    value: number | null
    payload: { track?: unknown; ids?: string[]; mode?: string } | null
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
        ++playGeneration
        isPlaying = false
        // Whatever our engine holds is no longer what this player shows.
        isEngineLoaded = false
        // Remember where we were. Clearing `isEngineLoaded` sends the next
        // Play down the full load path, which starts at 0 unless something
        // supplies a resume point — so pressing Play here after handing off
        // restarted the song. `releaseMirror` does the same for the other way
        // out of passive mode.
        pendingResumePos = currentTime > 0 ? currentTime : null
        Promise.resolve(audio.pause()).catch(() => {})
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
          break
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
        case 'play_track': {
          const t = wireTrack(payload?.track)
          if (t) jumpToLocal(t)
          break
        }
        case 'set_shuffle':
          if (value != null) applyShuffle(value !== 0)
          break
        case 'set_repeat':
          if (payload?.mode === 'none' || payload?.mode === 'all' || payload?.mode === 'one') {
            repeatMode = payload.mode
          }
          break
      }
      publishState(true)
    },
  )

  // On startup, adopt whatever is already playing elsewhere.
  fetchSnapshot().then((snap) => {
    if (snap) applyRemoteSnapshot(snap)
  })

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
      localStorage.setItem('omni_player_state', JSON.stringify(data))
    } catch { /* quota exceeded — non-critical */ }
  }

  function restoreState(): boolean {
    try {
      const raw = localStorage.getItem('omni_player_state')
      if (!raw) return false
      const data = JSON.parse(raw)
      if (data.currentTrack) {
        // Rebuild every cover URL for *this* run, not just the playing track.
        const rehydrate = (t: Track) => fromWireTrack(t, resolveCoverUrl) as Track
        currentTrack = rehydrate(data.currentTrack)
        baseQueue = (data.baseQueue ?? []).map(rehydrate)
        unplayed = (data.unplayed ?? []).map(rehydrate)
        playbackHistory = (data.playbackHistory ?? []).map(rehydrate)
        isShuffle = data.isShuffle ?? false
        repeatMode = data.repeatMode ?? 'none'
        volume = data.volume ?? 80
        duration = plausibleDuration(data.duration)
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

  /**
   * Cleans up the queue by removing any tracks that no longer exist in the provided
   * validTracks list (e.g., deleted from disk/database).
   */
  function purgeMissingTracks(validTracks: Track[]) {
    const validIds = new Set(validTracks.map(t => t.id))

    // If current track is missing, stop playback and clear it
    if (currentTrack && !validIds.has(currentTrack.id)) {
      if (isPlaying) {
        togglePlay()
      }
      currentTrack = null
      duration = 0
      currentTime = 0
      isReady = false
    }

    // Filter missing tracks from queues
    const beforeCount = baseQueue.length + unplayed.length
    baseQueue = baseQueue.filter(t => validIds.has(t.id))
    unplayed = unplayed.filter(t => validIds.has(t.id))
    playbackHistory = playbackHistory.filter(t => validIds.has(t.id))

    if (baseQueue.length + unplayed.length < beforeCount) {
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
    if (!isTauri()) return
    // Guard on role as well as host: a mirroring desktop still has a paused
    // sink ticking, which froze its UI and could even trip the crossfade
    // auto-advance below.
    if (isMirroring) return
    const [pos, playing] = event.payload
    // A `play` request is still travelling to the engine thread, so these ticks
    // still describe the OUTGOING sink — which is paused whenever this device
    // was mirroring. Believing it would flip `isPlaying` back to false (and
    // publish that to every other device) in the very moment we are taking
    // playback over. A tick that says "playing" is safe: only the new sink can
    // produce one.
    if (pendingAudioPlay && !playing) return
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
    call('increment_play_count', { trackId: currentTrack.id }).catch(silentAudioError('play count'))
  }

  // Track ended → auto-advance.
  //
  // Only the device whose engine finished the track may advance. When this
  // fired on every host, each one advanced its *own* queue and the devices
  // ended up playing different songs.
  subscribe('audio-ended', () => {
    if (!isTauri()) return
    if (isMirroring) return
    if (!currentTrack) return

    markCurrentPlayed()

    playNext(true)
  })

  // Error from engine
  subscribe<string>('audio-error', (event) => {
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
    if (action === 'next') playNext();
    else if (action === 'previous') playPrevious();
    else if (action === 'set_volume' && value !== undefined) setVolume(value);
    else if (action === 'play') {
      if (!isPlaying) togglePlay();
    }
    else if (action === 'pause') {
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
    else if (action === 'shuffle_on') {
      if (!isShuffle) toggleShuffle();
    }
    else if (action === 'shuffle_off') {
      if (isShuffle) toggleShuffle();
    }
    else if (action === 'repeat_none') {
      while (repeatMode !== 'none') toggleRepeat();
    }
    else if (action === 'repeat_all') {
      while (repeatMode !== 'all') toggleRepeat();
    }
    else if (action === 'repeat_one') {
      while (repeatMode !== 'one') toggleRepeat();
    }
    else if (action === 'stop') {
      if (isPlaying) togglePlay();
      seek(0);
      currentTrack = null;
    }
    else if (action === 'mute') {
      if (volume > 0) toggleMute();
    }
    else if (action === 'unmute') {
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
    if (target) return target === selfDeviceId
    return !isMirroring
  }

  // ── Queue changes asked for in chat ──────────────────────────────────
  subscribe<{
    action: string
    track?: any
    position?: number | null
    query?: string
    from?: number
    to?: number
    target_device_id?: string | null
  }>(
    'agent-queue-control',
    (event) => {
      const { action, track, position, query, from, to, target_device_id } = event.payload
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
      if (!track) return
      const t = mapRustTrack(track)
      if (action === 'add') enqueueLocal(t)
      else if (action === 'play_next') insertNextLocal(t)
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
  subscribe<{ url: string, playlist_limit?: number, target_playlist?: string }>('agent-download', (event) => {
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
  subscribe<{ url: string, successCount: number, successTracks: string[], errors: string[], targetPlaylist?: string }>('agent-download-finished', async (event) => {
    if (!isTauri()) return
    const { url, successCount, successTracks, errors, targetPlaylist } = event.payload;
    
    const sessionId = localStorage.getItem('omni_chat_session_id') || '';
    if (!sessionId) {
      console.warn('No chat session ID found, cannot send system event to agent');
      return;
    }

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
          const result: string = await call('agent_chat', {
            deviceId: deviceId(),
            sessionId, prompt: systemPrompt, contextJson: '', agentModel: model, apiBaseUrl, apiKey
          });
          window.dispatchEvent(new CustomEvent('omni-agent-system-response', {
            detail: { role: 'agent', content: result }
          }));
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
          deviceId: deviceId(),
          sessionId, prompt: systemPrompt, contextJson: '', agentModel: model, apiBaseUrl, apiKey
        });
        window.dispatchEvent(new CustomEvent('omni-agent-system-response', {
          detail: { role: 'agent', content: result }
        }));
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
  subscribe<{ kind: string; track_id?: string; file_path?: string; title?: string; artist?: string; playlist_id?: string; folder_id?: string; name?: string }>(
    'agent-confirm-destructive',
    async (event) => {
      const p = event.payload
      let approved = false
      let outcome = ''

      if (p.kind === 'delete_track') {
        approved = await askHuman(
          `Trợ lý AI muốn xoá vĩnh viễn bài hát:\n\n"${p.title}" — ${p.artist}\n\nHành động này không thể hoàn tác.`,
          { title: 'Trợ lý AI yêu cầu xoá', okLabel: 'Xoá', danger: true },
        )
        if (approved) {
          try {
            await call('delete_track', { filePath: p.file_path })
            window.dispatchEvent(new CustomEvent('reloadTracks'))
            outcome = `Người dùng đã đồng ý. Đã xoá "${p.title}" — ${p.artist}.`
          } catch (err) {
            outcome = `Xoá thất bại: ${err}`
          }
        } else {
          outcome = `Người dùng đã TỪ CHỐI xoá "${p.title}". Không được thử lại.`
        }
      } else if (p.kind === 'delete_playlist') {
        approved = await askHuman(
          `Trợ lý AI muốn xoá playlist:\n\n"${p.name}"`,
          { title: 'Trợ lý AI yêu cầu xoá', okLabel: 'Xoá', danger: true },
        )
        if (approved) {
          try {
            await call('delete_playlist', { playlistId: p.playlist_id })
            window.dispatchEvent(new CustomEvent('reloadTracks'))
            outcome = `Người dùng đã đồng ý. Đã xoá playlist "${p.name}".`
          } catch (err) {
            outcome = `Xoá playlist thất bại: ${err}`
          }
        } else {
          outcome = `Người dùng đã TỪ CHỐI xoá playlist "${p.name}". Không được thử lại.`
        }
      } else if (p.kind === 'clear_memories') {
        approved = await askHuman(
          'Trợ lý AI muốn xoá TOÀN BỘ những gì đã ghi nhớ về bạn.',
          { title: 'Xoá bộ nhớ trợ lý', okLabel: 'Xoá hết', danger: true },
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
        approved = await askHuman(
          `Trợ lý AI muốn gỡ thư mục nhạc:\n\n"${p.name}"\n\nCác bài trong thư mục sẽ biến mất khỏi thư viện.`,
          { title: 'Gỡ thư mục nhạc', okLabel: 'Gỡ', danger: true },
        )
        if (approved) {
          try {
            await call('remove_library_folder', { folderId: p.folder_id })
            window.dispatchEvent(new CustomEvent('reloadTracks'))
            outcome = `Người dùng đã đồng ý. Đã gỡ thư mục "${p.name}".`
          } catch (err) {
            outcome = `Gỡ thư mục thất bại: ${err}`
          }
        } else {
          outcome = `Người dùng đã TỪ CHỐI gỡ thư mục "${p.name}".`
        }
      } else {
        return
      }

      // Report the outcome back into the conversation.
      const sessionId = localStorage.getItem('omni_chat_session_id') || ''
      if (!sessionId) return
      try {
        await call('save_agent_message', { sessionId, content: outcome })
      } catch (err) {
        console.error('Failed to record destructive-action outcome:', err)
      }
      window.dispatchEvent(
        new CustomEvent('omni-agent-system-response', {
          detail: { role: 'agent', content: outcome },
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
  subscribe<{ track_id?: string }>('agent-ai-sync-lyrics', async (event) => {
    // Runs local Python + PyTorch; the command is desktop-only.
    if (!isTauri()) return
    const reportBack = async (message: string) => {
      const sessionId = localStorage.getItem('omni_chat_session_id') || ''
      window.dispatchEvent(
        new CustomEvent('omni-agent-system-response', {
          detail: { role: 'agent', content: message },
        }),
      )
      if (!sessionId) return
      try {
        await call('save_agent_message', { sessionId, content: message })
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
    if (!track.file_path || track.file_path.startsWith('yt:') || track.source_type === 'stream') {
      await reportBack(
        '[SYSTEM_EVENT] AI Auto-Sync thất bại: cần file nhạc offline. Bài này đang phát từ YouTube — hãy tải về máy trước.',
      )
      return
    }

    const cacheKey = `lyricsCache_${track.id}`
    let plain = ''
    try {
      const cached = JSON.parse(localStorage.getItem(cacheKey) || '{}')
      if (cached.syncedLyrics) {
        await reportBack('[SYSTEM_EVENT] Bài này đã có lyrics synced sẵn, không cần AI Auto-Sync.')
        return
      }
      plain = cached.plainLyrics || ''
    } catch {
      plain = ''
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
      const merged = JSON.parse(localStorage.getItem(cacheKey) || '{}')
      merged.syncedLyrics = synced
      localStorage.setItem(cacheKey, JSON.stringify(merged))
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

  // Agent favorite toggle — sync heart icon on currentTrack
  subscribe<{ track_id: string }>('agent-favorite-toggled', (event) => {
    if (currentTrack && currentTrack.id === event.payload.track_id) {
      currentTrack = { ...currentTrack, is_favorite: !currentTrack.is_favorite };
    }
  })

  // Listen for agent applying lyrics and update cache + notify LyricsView
  subscribe<{ track_id: string, lyrics: any }>('apply-lyrics', (event) => {
    const { track_id, lyrics } = event.payload;
    if (track_id && lyrics) {
      const cacheKey = `lyricsCache_${track_id}`;
      localStorage.setItem(cacheKey, JSON.stringify(lyrics));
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

    const sessionId = localStorage.getItem('omni_chat_session_id') || '';
    if (!sessionId) return;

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
        deviceId: deviceId(),
        sessionId, prompt, contextJson: '', agentModel: model, apiBaseUrl, apiKey
      });
      window.dispatchEvent(new CustomEvent('omni-agent-system-response', {
        detail: { role: 'agent', content: result }
      }));
    } catch (err: any) {
      console.error('Shazam agent callback error:', err);
      window.dispatchEvent(new CustomEvent('omni-agent-system-response', {
        detail: { role: 'agent', content: `Lỗi khi xử lý kết quả nhận diện: ${err}` }
      }));
    }
  })
  }

  // Fix metadata completion callback — relay result to agent via [SYSTEM_EVENT]
  // downloader.rs emits 'fix-metadata-progress' with step='done' or step='error'.
  subscribe<{ trackId: string, step: string, message: string, metadata?: any }>('fix-metadata-progress', async (event) => {
    const { step, message, metadata } = event.payload;
    // Only handle terminal states
    if (step !== 'done' && step !== 'error') return;

    const sessionId = localStorage.getItem('omni_chat_session_id') || '';
    if (!sessionId) return;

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
        deviceId: deviceId(),
        sessionId, prompt, contextJson: '', agentModel: model, apiBaseUrl, apiKey
      });
      window.dispatchEvent(new CustomEvent('omni-agent-system-response', {
        detail: { role: 'agent', content: result }
      }));
    } catch (err: any) {
      console.error('Fix metadata agent callback error:', err);
    }
  })

  // OS Media Controls (Souvlaki)
  // The OS media keys belong to the desktop host and are broadcast to every
  // client. Only the desktop, and only when it owns playback, may act on them.
  const osMediaKey = (fn: () => void) => () => {
    if (!isTauri() || isMirroring) return
    fn()
  };
  subscribe('os-media-play', osMediaKey(() => { if (!isPlaying) togglePlay() }));
  subscribe('os-media-pause', osMediaKey(() => { if (isPlaying) togglePlay() }));
  subscribe('os-media-toggle', osMediaKey(() => togglePlay()));
  subscribe('os-media-next', osMediaKey(() => playNext()));
  subscribe('os-media-prev', osMediaKey(() => playPrevious()));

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
    }
  }

  subscribe<{ action: string; target: string; band?: number | null; gain?: number | null }>('agent-audio-eq', (event) => {
    const { action, target, band, gain } = event.payload;
    if (action === 'set_band') {
      if (band != null && gain != null && band >= 0 && band < eqBands.length) {
        setEqBand(band, Math.max(-12, Math.min(12, gain)));
        activePreset = null;
      }
    } else if (action === 'reset') {
      applyEqPreset('Flat');
    } else if (action === 'apply_preset') {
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
        if (isMirroring) return;
        if (!isPlaying) togglePlay();
      });
      navigator.mediaSession.setActionHandler('pause', () => {
        console.info('[omni-sync] mediaSession PAUSE from OS, isMirroring =', isMirroring);
        if (isMirroring) return;
        if (isPlaying) togglePlay();
      });
      navigator.mediaSession.setActionHandler('previoustrack', playPrevious);
      navigator.mediaSession.setActionHandler('nexttrack', () => playNext(false));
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
      currentTime = 0
      // Seed from the catalogue's "m:ss" so the bar has a scale before the
      // engine reports one — and keeps one for streams whose container never
      // reports a usable length. A real engine value overwrites this.
      duration = parseDurationString(track.duration)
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
      pendingAudioPlay = Promise.resolve(
        audio.play(track.file_path, crossfadeDuration, resumePos ?? 0),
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
        if (!error) {
          error = err instanceof Error ? err.message : String(err)
        }
        isPlaying = false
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

  /**
   * Start playing a specific track.
   */
  function playTrack(track: Track, tracks?: Track[]) {
    if (tracks && tracks.length > 0) {
      const index = tracks.findIndex((t) => t.id === track.id)
      setQueueInternal(tracks, index >= 0 ? index : 0)
    } else {
      setQueueInternal([track], 0)
    }

    currentTrack = track
    currentTime = 0
    pendingResumePos = null
    isPlaying = true
    startedByAutoAdvance = false
    // Claiming playback makes this the active device; others will mirror.
    // Name the device explicitly: routing by "current owner" resolved to
    // whoever had published last, which after our own publish is us.
    if (isMirroring) relinquishRemote(ownerId())
    isMirroring = false
    applyTrackAndPlayState()
    persistState()
    publishState(true)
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
    isPlaying = !isPlaying
    if (isPlaying) {
      if (!isEngineLoaded) {
        startedByAutoAdvance = false
        applyTrackAndPlayState()
      } else {
        Promise.resolve(audio.resume()).catch(reportAudioError('tiếp tục phát'))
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
    const videoId = youtubeVideoId(track)

    if (videoId) {
      try {
        const mix = (await call('youtube_mix', { videoId })) as any[]
        const seen = new Set([
          ...baseQueue.map((t) => t.id),
          ...playbackHistory.map((t) => t.id),
          track.id,
        ])
        const fresh = mix.filter((m) => m?.id && !seen.has(m.id))
        if (fresh.length > 0) return fresh
      } catch (e) {
        // Offline, yt-dlp missing, or YouTube refused — fall through to the
        // library rather than ending playback.
        console.warn('youtube_mix failed, falling back to library:', e)
      }
    }

    const similar = await call('get_similar_track', { trackId: track.id })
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

    // If auto-advancing (e.g. track ended or crossfade triggered) and repeat is set to one
    if (autoAdvance && repeatMode === 'one') {
      // Replay the exact same track
      currentTime = 0
      isPlaying = true
      applyTrackAndPlayState()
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
          suggestNextTracks(currentTrack).then((suggestions: any[]) => {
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
  }

  /** Go back to the previous track in history. */
  function playPrevious() {
    if (!currentTrack) return
    if (isMirroring) {
      sendRemote('previous', undefined, remoteSnapshot?.device_id)
      return
    }

    // If we're past 3 seconds, restart current track
    if (currentTime > 3) {
      Promise.resolve(audio.seek(0)).catch(reportAudioError('tua bài hát'))
      currentTime = 0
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
      isPlaying = true
      startedByAutoAdvance = false
      applyTrackAndPlayState()
      publishState(true)
    } else {
      Promise.resolve(audio.seek(0)).catch(reportAudioError('tua bài hát'))
      currentTime = 0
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
    const durationLimit = duration || 0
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
    // but it is what plays when this device takes over.
    Promise.resolve(audio.setVolume(volume)).catch(reportAudioError('đổi âm lượng'))
    localStorage.setItem('volume', volume.toString())
    // The slider has to reach the device that is actually making sound —
    // otherwise it moved nothing at all.
    if (isMirroring) sendRemote('set_volume', volume, ownerId())
  }

  function setCrossfadeDuration(value: number) {
    crossfadeDuration = Math.max(0, Math.min(12, value));
    localStorage.setItem('crossfadeDuration', crossfadeDuration.toString());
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
    return (fromWireTrack(raw as Track, resolveCoverUrl) as Track) ?? null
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
    // Claiming playback, exactly like playTrack: without this a caller could
    // start a second, parallel session on top of the one being mirrored.
    if (isMirroring) relinquishRemote(ownerId())
    isMirroring = false
    setQueueInternal(tracks, startIndex)
    currentTime = 0
    pendingResumePos = null
    isPlaying = currentTrack !== null
    startedByAutoAdvance = false
    applyTrackAndPlayState()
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

  // ── Auto-EQ: genre-based preset selection ────────────────────────────

  let autoEqTimer: ReturnType<typeof setTimeout> | null = null

  async function analyzeAndApplyEQ() {
    if (!autoEqEnabled || !currentTrack) return

    // ── Try AI LLM analysis first (if configured) ──
    const model = /* resolved by the backend from shared settings */ ''
    const apiKey = /* API key lives in the OS keychain; Rust resolves it. */ ''
    const apiBaseUrl = /* resolved by the backend from shared settings */ '';

    if (model) {
      try {
        const result: any = await call('analyze_eq', {
          title: currentTrack.title || '',
          artist: currentTrack.artist || '',
          album: currentTrack.album || '',
          genre: currentTrack.genre || '',
          model,
          apiKey,
          apiBaseUrl,
        })
        if (result?.bands && Array.isArray(result.bands) && result.bands.length === 10) {
          result.bands.forEach((val: number, i: number) => {
            const clamped = Math.max(-12, Math.min(12, val))
            eqBands[i] = clamped
            Promise.resolve(audio.setEqBand(i, clamped)).catch(reportAudioError('áp dụng EQ'))
          })
          persistState()
          console.log('AI EQ applied:', result.reason || 'No reason provided')
          return
        }
      } catch (err) {
        console.warn('AI EQ fallback to genre preset:', err)
      }
    }

    // ── Fallback: genre-based preset mapping ──
    const genre = (currentTrack.genre || '').toLowerCase()
    const title = (currentTrack.title || '').toLowerCase()
    const artist = (currentTrack.artist || '').toLowerCase()
    const combined = `${genre} ${title} ${artist}`

    let preset: string
    if (/hip.?hop|rap|trap|drill|grime/.test(combined)) {
      preset = 'hip_hop'
    } else if (/edm|electro|house|techno|trance|dubstep|dnb|drum.?n.?bass|synth/.test(combined)) {
      preset = 'electronic'
    } else if (/rock|metal|punk|grunge|hard|indie.?rock|alt/.test(combined)) {
      preset = 'rock'
    } else if (/classical|symphony|orchestra|opera|concerto|sonata|chamber/.test(combined)) {
      preset = 'classical'
    } else if (/jazz|swing|bebop|bossa|fusion|smooth.?jazz/.test(combined)) {
      preset = 'jazz'
    } else if (/r&b|rnb|soul|neo.?soul|motown|funk/.test(combined)) {
      preset = 'rnb'
    } else if (/acoustic|folk|singer|songwriter|unplugged|bluegrass|country/.test(combined)) {
      preset = 'acoustic'
    } else if (/pop|dance|disco|k.?pop|synth.?pop/.test(combined)) {
      preset = 'pop'
    } else {
      preset = 'balanced'
    }

    const presetName = autoEqGenreMap[preset] || 'Balanced'
    const gains = eqPresets[presetName]
    if (!gains) return
    gains.forEach((val, i) => {
      eqBands[i] = val
      Promise.resolve(audio.setEqBand(i, val)).catch(reportAudioError('áp dụng EQ'))
    })
    persistState()
  }

  function scheduleAutoEQ() {
    if (!autoEqEnabled) return
    if (autoEqTimer) clearTimeout(autoEqTimer)
    autoEqTimer = setTimeout(() => analyzeAndApplyEQ(), 2000)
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
        .map((t) => fromWireTrack(t as Track, resolveCoverUrl))
        .filter(Boolean) as Track[]
      if (inherited.length > 0) {
        unplayed = inherited
        baseQueue = [currentTrack, ...inherited]
        publishedQueueSig = ''
      }
      isMirroring = false
      isPlaying = true
      // Pick up where the other device was, rather than restarting the track.
      pendingResumePos = currentTime > 0 ? currentTime : null
      startedByAutoAdvance = false
      applyTrackAndPlayState()
      publishState(true)
    },
    get previousVolume() { return previousVolume },
    get crossfadeDuration() { return crossfadeDuration },
    get autoEqEnabled() { return autoEqEnabled },
    
    playTrack,
    playQueued,
    togglePlay,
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
      if (enabled) scheduleAutoEQ()
      if (!enabled) {
        if (autoEqTimer) { clearTimeout(autoEqTimer); autoEqTimer = null }
        // Reset all bands to flat
        eqBands.forEach((_, i) => {
          eqBands[i] = 0
          Promise.resolve(audio.setEqBand(i, 0)).catch(reportAudioError('đặt lại EQ'))
        })
      }
    },
    /** Force-reset audio pipeline back to flat EQ. */
    resetAudioPipeline() {
      eqBands.forEach((_, i) => {
        eqBands[i] = 0
        Promise.resolve(audio.setEqBand(i, 0)).catch(reportAudioError('đặt lại EQ'))
      })
      autoEqEnabled = false
      if (autoEqTimer) { clearTimeout(autoEqTimer); autoEqTimer = null }
    }
  }
}

/** Global singleton audio state used across the application. */
let state: ReturnType<typeof createAudioState>
state = createAudioState()
export const audioState = state!

/**
 * Longest length accepted as a real track length, in seconds.
 *
 * A container that does not know its own length (YouTube's fragmented streams
 * among them) reports `u64::MAX` frames; decoded at 44.1 kHz that arrives as
 * 418293516410647s and rendered `6971558606844:07` in the end-time slot. 0 is
 * the value the player already treats as "length not known yet".
 */
const MAX_PLAUSIBLE_DURATION = 24 * 60 * 60

/** Keep a reported length only if it could belong to a real track. */
export function plausibleDuration(seconds: unknown): number {
  return typeof seconds === 'number' &&
    Number.isFinite(seconds) &&
    seconds > 0 &&
    seconds <= MAX_PLAUSIBLE_DURATION
    ? seconds
    : 0
}

/** Format seconds as "m:ss". */
export function formatDuration(seconds: number): string {
  if (!Number.isFinite(seconds) || seconds < 0) return '0:00'
  const m = Math.floor(seconds / 60)
  const s = Math.floor(seconds % 60)
  return `${m}:${s.toString().padStart(2, '0')}`
}

/**
 * Parse a "m:ss" duration string back into seconds.
 * Returns 0 for malformed input instead of throwing.
 */
export function parseDurationString(d: string): number {
  const parts = d.split(':').map((p) => parseInt(p, 10))
  if (parts.length === 2 && parts.every((n) => !Number.isNaN(n))) {
    return parts[0] * 60 + parts[1]
  }
  return 0
}
