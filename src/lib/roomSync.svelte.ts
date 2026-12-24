import { call, subscribe, isTauri, fileUrl, apiBaseUrl, authToken, type UnlistenFn } from './backend'
import { buildGapRequest } from './gapClient'
import { deviceId, deviceName, setRoomSyncActive } from './deviceSync'
import { safeLocalGet, safeLocalSet } from './storage'
import { setRoomPlaybackCoordinator } from './deviceSync'
import * as deviceSyncMod from './deviceSync'
import { audioState } from './audio.svelte'
import * as audioMod from './audio.svelte'
import { authState } from './authState.svelte'
import { i18n } from './i18n/index.svelte'
import { toasts } from './toastState.svelte'
import { WebAudioPlayer } from './webAudio'

function optionalExport<T>(mod: unknown, key: string): T | undefined {
  try {
    return (mod as Record<string, unknown>)?.[key] as T | undefined
  } catch {
    return undefined
  }
}

function safeIsGuestMode(): boolean {
  return Boolean(optionalExport<() => boolean>(deviceSyncMod, 'isGuestMode')?.())
}

function setRoomMembershipFlag(active: boolean) {
  optionalExport<(v: boolean) => void>(deviceSyncMod, 'setRoomMembershipActive')?.(active)
}

function isAutoplayBlockedErr(err: unknown): boolean {
  if (!err) return false
  if (
    typeof err === 'object' &&
    'name' in err &&
    (err as { name?: string }).name === 'NotAllowedError'
  ) {
    return true
  }
  const msg = String((err as { message?: string })?.message || err).toLowerCase()
  return (
    msg.includes('notallowederror') ||
    msg.includes('not allowed by the user agent') ||
    msg.includes("didn't interact with the document") ||
    msg.includes('user gesture') ||
    msg.includes('play() failed because the user') ||
    msg.includes('audiocontext was not allowed to start') ||
    msg.includes('audiocontext suspended')
  )
}

/**
 * True ONLY when Personal audio is actively playing locally on THIS device.
 * Passive cross-device mirroring (`audioState.isMirroring === true`) must never
 * suppress local Room audio playback.
 */
function isPersonalAudioPlayingLocally(): boolean {
  return Boolean(audioState.isPlaying && !(audioState as any).isMirroring)
}

export type RoomVisibility = 'public' | 'private'
export type RoomPlaybackMode = 'sync' | 'jukebox'
export type RoomRole = 'owner' | 'dj' | 'listener'
export type RoomRepeatMode = 'off' | 'all' | 'one'
export type RoomRequestPolicy = 'approval' | 'auto' | 'off'

export interface RoomMeta {
  id: string
  name: string
  description: string
  visibility: RoomVisibility
  has_password: boolean
  owner_device_id: string
  owner_name: string
  cover_url: string
  max_members: number
  playback_mode: RoomPlaybackMode
  created_at: number
  // Room v2 fields:
  is_pinned?: boolean
  repeat_mode?: RoomRepeatMode
  request_policy?: RoomRequestPolicy
  sync_volume?: boolean
  auto_play_queue?: boolean
  creator_device_id?: string
  creator_secret_hash?: string
  linked_playlist_id?: string
  member_count?: number
  report_count?: number
  reports?: RoomReportEntry[]
  is_playing?: boolean
  current_track_id?: string | null
  current_track_title?: string | null
  current_track_artist?: string | null
}

export interface RoomReportEntry {
  id: string
  room_id: string
  reporter_device_id: string
  reporter_name: string
  reason: string
  created_at: number
}

export interface RoomMember {
  device_id: string
  device_name: string
  role: RoomRole
  joined_at: number
  last_seen_at: number
}

export interface QueueEntry {
  id: string
  track_id: string
  position: number
  added_by: string
  added_at: number
  requester_name?: string
  note?: string
  title: string
  artist: string
  duration: number
  cover_url: string
  file_path?: string
  source_type?: string
  video_id?: string
}

export interface RoomRequestEntry {
  id: string
  room_id: string
  track_id: string
  requested_by: string
  requester_name: string
  note: string
  upvotes: string[]
  status?: 'pending' | 'approved' | 'rejected'
  created_at: number
  title?: string
  artist?: string
  duration?: number
  cover_url?: string
}

export interface SavedRoomPreset {
  id: string
  name: string
  description?: string
  visibility: RoomVisibility
  playback_mode: RoomPlaybackMode
  repeat_mode?: RoomRepeatMode
  request_policy?: RoomRequestPolicy
  track_ids: string[]
  track_count?: number
  cover_url?: string
  saved_at: number
}

export interface RoomTrack {
  id: string
  title: string
  artist: string
  duration: number
  cover_url: string
  file_path?: string
  source_type?: string
  video_id?: string
  requester_name?: string
  note?: string
}

export interface RoomPlayback {
  track: RoomTrack | null
  current_track_note?: string | null
  current_track_requester_name?: string | null
  position_seconds: number
  is_playing: boolean
  volume: number
  queue: QueueEntry[]
  history?: QueueEntry[]
}

export interface RoomData {
  meta: RoomMeta
  members: Record<string, RoomMember>
  playback: RoomPlayback
  requests?: RoomRequestEntry[]
  reports?: RoomReportEntry[]
}

export interface CreateRoomParams {
  name: string
  description?: string
  visibility?: RoomVisibility
  password?: string
  maxMembers?: number
  max_members?: number
  playbackMode?: RoomPlaybackMode
  playback_mode?: RoomPlaybackMode
  coverUrl?: string
  cover_url?: string
  requestPolicy?: RoomRequestPolicy
  request_policy?: RoomRequestPolicy
  isPinned?: boolean
  is_pinned?: boolean
  syncVolume?: boolean
  sync_volume?: boolean
  autoPlayQueue?: boolean
  auto_play_queue?: boolean
  repeatMode?: RoomRepeatMode
  repeat_mode?: RoomRepeatMode
}

export interface UpdateRoomParams {
  roomId?: string
  room_id?: string
  name?: string
  description?: string
  visibility?: RoomVisibility
  password?: string
  maxMembers?: number
  max_members?: number
  playbackMode?: RoomPlaybackMode
  playback_mode?: RoomPlaybackMode
  coverUrl?: string
  cover_url?: string
  requestPolicy?: RoomRequestPolicy
  request_policy?: RoomRequestPolicy
  isPinned?: boolean
  is_pinned?: boolean
  syncVolume?: boolean
  sync_volume?: boolean
  autoPlayQueue?: boolean
  auto_play_queue?: boolean
  repeatMode?: RoomRepeatMode
  repeat_mode?: RoomRepeatMode
}

const DRIFT_TOLERANCE_SECONDS = 2.0
const WEB_PLL_DEADBAND_SECONDS = 0.2
const WEB_HARD_SEEK_THRESHOLD_SECONDS = 3.0
const SYNC_HARD_SEEK_COOLDOWN_MS = 5000

export interface RoomAudioCallbacks {
  onPosition?: (pos: number) => void
  onEnded?: () => void
  onAutoplayBlockedChange?: (blocked: boolean) => void
  onPlaybackReady?: (trackId: string | null) => void
  onError?: (message: string, trackId: string | null) => void
}

function formatAudioErrorMessage(err: unknown): string {
  if (typeof err === 'string') return err.trim()
  if (err && typeof err === 'object' && 'message' in err) {
    const msg = (err as { message?: unknown }).message
    if (typeof msg === 'string') return msg.trim()
  }
  return String(err ?? '').trim()
}

function isAbortLikeAudioError(message: string): boolean {
  return /cancel|abort/i.test(message)
}

const MEDIA_ERROR_RETRY_COOLDOWN_MS = 5000
const MAX_MEDIA_ERROR_RETRIES = 3

export class RoomAudioEngine {
  private webAudio: WebAudioPlayer | null = null
  private currentTrackId: string | null = null
  private currentFilePath: string | null = null
  private isLocallyPlaying = false
  private autoplayBlocked = false
  private lastFailedTrackId: string | null = null
  private lastFailureAt = 0
  private mediaErrorRetryCount = 0
  private hasEnded = false
  private localPosition = 0
  private loadingTrackId: string | null = null
  private resumeInFlight = false
  private playInFlight = false
  private desktopSeekInFlight = false
  private nativeTrackLoaded = false
  private lastAppliedVolume: number | null = null
  private loadGen = 0
  private playSeq = 0
  private nativeGenCounter = 0
  private minAcceptedPosGen = 0
  private desiredPaused = false
  private lastSyncSeekAt = 0
  private lastPlayStartedAt = 0
  private latestTarget: { remotePosition: number; isPlaying: boolean } | null = null
  private unlistenPosition: UnlistenFn | null = null
  private unlistenEnded: UnlistenFn | null = null
  private unlistenError: UnlistenFn | null = null
  private callbacks?: RoomAudioCallbacks

  constructor(callbacks?: RoomAudioCallbacks) {
    this.callbacks = callbacks
    if (!isTauri() && typeof document !== 'undefined') {
      try {
        this.webAudio = new WebAudioPlayer({
          onPosition: (pos) => {
            this.localPosition = pos
            this.callbacks?.onPosition?.(pos)
          },
          onEnded: () => {
            this.hasEnded = true
            this.isLocallyPlaying = false
            this.callbacks?.onEnded?.()
          },
          onAutoplayBlocked: () => {
            this.isLocallyPlaying = false
            this.setAutoplayBlocked(true)
          },
          onError: (err) => {
            console.warn('[room-audio] WebAudioPlayer error:', err)
          },
        })
      } catch (e) {
        console.warn('[room-audio] failed to instantiate WebAudioPlayer:', e)
      }
    } else if (isTauri()) {
      this.ensurePositionListener()
    }
  }

  private setAutoplayBlocked(blocked: boolean) {
    if (this.autoplayBlocked === blocked) return
    this.autoplayBlocked = blocked
    this.callbacks?.onAutoplayBlockedChange?.(blocked)
  }

  private recordMediaFailure(trackId: string | null = this.currentTrackId) {
    if (this.lastFailedTrackId === trackId) {
      this.mediaErrorRetryCount += 1
    } else {
      this.lastFailedTrackId = trackId
      this.mediaErrorRetryCount = 1
    }
    this.lastFailureAt = Date.now()
  }

  isAutoplayBlocked(): boolean {
    return this.autoplayBlocked
  }

  isPlayingLocally(): boolean {
    return this.isLocallyPlaying
  }

  async ensurePositionListener() {
    if (!isTauri()) return
    if (!this.unlistenPosition) {
      try {
        this.unlistenPosition = await subscribe<[number, boolean]>('room-audio-position', (event) => {
          const [pos, _playing, gen] = event.payload as unknown as [number, boolean, number?]
          if (typeof gen === 'number' && gen < this.minAcceptedPosGen) return
          if (!this.isLocallyPlaying) return
          this.localPosition = pos
          this.callbacks?.onPosition?.(pos)
        })
      } catch (e) {
        console.warn('[room-audio] failed to subscribe to room-audio-position:', e)
      }
    }
    if (!this.unlistenEnded) {
      try {
        this.unlistenEnded = await subscribe('room-audio-ended', () => {
          if (!this.isLocallyPlaying) return
          this.hasEnded = true
          this.nativeTrackLoaded = false
          this.isLocallyPlaying = false
          this.callbacks?.onEnded?.()
        })
      } catch (e) {
        console.warn('[room-audio] failed to subscribe to room-audio-ended:', e)
      }
    }
    if (!this.unlistenError) {
      try {
        this.unlistenError = await subscribe<string>('room-audio-error', (event) => {
          console.warn('[room-audio] desktop room-audio-error:', event.payload)
          this.nativeTrackLoaded = false
          this.isLocallyPlaying = false
          this.recordMediaFailure(this.currentTrackId)
          const msg = formatAudioErrorMessage(event.payload)
          if (msg && !isAbortLikeAudioError(msg)) {
            this.callbacks?.onError?.(msg, this.currentTrackId)
          }
        })
      } catch (e) {
        console.warn('[room-audio] failed to subscribe to room-audio-error:', e)
      }
    }
  }

  cleanupPositionListener() {
    const unlisten = this.unlistenPosition
    this.unlistenPosition = null
    if (unlisten) {
      try {
        Promise.resolve(unlisten()).catch(() => {})
      } catch {}
    }
    const unlistenEnd = this.unlistenEnded
    this.unlistenEnded = null
    if (unlistenEnd) {
      try {
        Promise.resolve(unlistenEnd()).catch(() => {})
      } catch {}
    }
    const unlistenErr = this.unlistenError
    this.unlistenError = null
    if (unlistenErr) {
      try {
        Promise.resolve(unlistenErr()).catch(() => {})
      } catch {}
    }
  }

  async syncPlayback(
    track: RoomTrack | null,
    remotePosition: number,
    isPlaying: boolean,
    volume: number,
    resolveFilePath: (id: string) => Promise<string | null>,
  ) {
    if (!track) {
      this.stop()
      return
    }

    const clampedVolume = Math.max(0, Math.min(100, Number.isFinite(volume) ? volume : 80))
    this.setVolume(clampedVolume)

    // Guard against concurrent 1s `room-state` ticks hammering play/seek while
    // file path resolution or stream extraction is still awaiting for this track.
    if (this.loadingTrackId === track.id) {
      this.latestTarget = { remotePosition, isPlaying }
      return
    }

    // If `play()` or `load()` was invoked directly by path before `syncPlayback()`
    // knew the `RoomTrack.id`, adopt the matching `track.id` instead of cold-reloading.
    if (
      this.currentTrackId === null &&
      this.currentFilePath &&
      (track.file_path === this.currentFilePath ||
        (track.video_id && this.currentFilePath === `yt:${track.video_id}`))
    ) {
      this.currentTrackId = track.id
    }

    if (this.currentTrackId !== track.id) {
      const gen = ++this.loadGen
      this.loadingTrackId = track.id
      this.latestTarget = { remotePosition, isPlaying }
      try {
        const path =
          track.file_path ||
          (track.video_id ? `yt:${track.video_id}` : null) ||
          (await resolveFilePath(track.id))
        if (gen !== this.loadGen) return
        if (!path) {
          console.warn('[room-audio] unable to resolve file path for track', track.id)
          this.currentTrackId = null
          this.currentFilePath = null
          return
        }
        this.currentTrackId = track.id
        this.currentFilePath = path
        this.hasEnded = false
        this.lastFailedTrackId = null
        this.lastFailureAt = 0
        this.mediaErrorRetryCount = 0

        const target = this.latestTarget ?? { remotePosition, isPlaying }
        if (target.isPlaying) {
          await this.play(path, target.remotePosition)
        } else {
          await this.load(path, target.remotePosition)
        }
        if (gen !== this.loadGen) return
        // Reconcile if room state changed while play/load was awaiting
        if (this.latestTarget) {
          if (!this.latestTarget.isPlaying) {
            if (this.isLocallyPlaying) this.pause()
            else this.setAutoplayBlocked(false)
          } else if (
            this.isLocallyPlaying &&
            Math.abs(this.getPosition() - this.latestTarget.remotePosition) >
              (this.webAudio ? 3.5 : DRIFT_TOLERANCE_SECONDS)
          ) {
            this.lastSyncSeekAt = Date.now()
            this.seek(this.latestTarget.remotePosition)
          }
        }
      } finally {
        if (this.loadGen === gen) {
          this.loadingTrackId = null
        }
      }
      return
    }

    const sameFailedTrack = this.lastFailedTrackId === track.id
    const retryBackoffMs =
      MEDIA_ERROR_RETRY_COOLDOWN_MS * Math.pow(2, Math.max(0, this.mediaErrorRetryCount - 1))
    const exhaustedRetries =
      sameFailedTrack && this.mediaErrorRetryCount >= MAX_MEDIA_ERROR_RETRIES
    const inMediaErrorCooldown =
      sameFailedTrack &&
      (exhaustedRetries || Date.now() - this.lastFailureAt < retryBackoffMs)

    // When actual audio reaches EOF slightly earlier than metadata `duration`,
    // stay quiet until the server advances rather than reloading the track in a loop.
    if (
      isPlaying &&
      !this.autoplayBlocked &&
      this.currentFilePath &&
      this.hasEnded &&
      remotePosition >= 2.0
    ) {
      this.localPosition = remotePosition
      return
    }

    // Repeat-One / Previous-after-EOF recovery: once Web `<audio>` fires `ended`
    // or Desktop `rodio::Sink` empties at EOF, `seek(0)` alone produces silence.
    // Reloading via `play()` restarts audio cleanly on both Web and Desktop.
    const localPos = this.getPosition()
    if (
      isPlaying &&
      !this.autoplayBlocked &&
      !inMediaErrorCooldown &&
      this.currentFilePath &&
      ((this.hasEnded && remotePosition < 2.0) ||
        (remotePosition < 1.5 && localPos > 5 && !this.isLocallyPlaying))
    ) {
      await this.play(this.currentFilePath, remotePosition)
      return
    }

    if (!isPlaying) {
      if (this.isLocallyPlaying || this.playInFlight || this.resumeInFlight) {
        this.pause()
      } else {
        this.setAutoplayBlocked(false)
      }
      return
    }

    if (!this.isLocallyPlaying) {
      if (this.resumeInFlight || this.playInFlight) {
        this.latestTarget = { remotePosition, isPlaying }
        this.localPosition = remotePosition
        return
      }
      if (this.autoplayBlocked) {
        // If browser AudioContext became unlocked externally, resume immediately;
        // otherwise keep localPosition fresh without spamming play() every 1s
        // while waiting for the first user gesture.
        const ctxNowRunning =
          this.webAudio &&
          typeof (this.webAudio as any).isAudioContextRunning === 'function' &&
          Boolean((this.webAudio as any).isAudioContextRunning())
        if (!ctxNowRunning) {
          this.localPosition = remotePosition
          return
        }
      } else if (inMediaErrorCooldown) {
        this.localPosition = remotePosition
        return
      }
      this.latestTarget = { remotePosition, isPlaying }
      await this.resume(remotePosition)
    }

    if (this.isLocallyPlaying) {
      const updatedLocalPos = this.getPosition()
      const signedDrift = remotePosition - updatedLocalPos
      const absDrift = Math.abs(signedDrift)
      if (this.webAudio) {
        const busy =
          typeof (this.webAudio as any).isBufferingOrSeeking === 'function' &&
          Boolean((this.webAudio as any).isBufferingOrSeeking())
        if (busy) {
          return
        }
        const now = Date.now()
        const inSeekCooldown =
          now - Math.max(this.lastSyncSeekAt, this.lastPlayStartedAt) < SYNC_HARD_SEEK_COOLDOWN_MS
        if (absDrift <= WEB_PLL_DEADBAND_SECONDS) {
          ;(this.webAudio as any).setPlaybackRate?.(1.0)
        } else if (
          absDrift <= WEB_HARD_SEEK_THRESHOLD_SECONDS ||
          (inSeekCooldown && absDrift <= 6.0)
        ) {
          const nudge = Math.max(0.95, Math.min(1.05, 1.0 + signedDrift * 0.035))
          ;(this.webAudio as any).setPlaybackRate?.(nudge)
        } else {
          ;(this.webAudio as any).setPlaybackRate?.(1.0)
          this.lastSyncSeekAt = now
          this.seek(remotePosition)
        }
      } else if (absDrift > DRIFT_TOLERANCE_SECONDS) {
        if (this.desktopSeekInFlight) return
        if (this.currentFilePath?.startsWith('yt:')) {
          const now = Date.now()
          const inSeekCooldown =
            now - Math.max(this.lastSyncSeekAt, this.lastPlayStartedAt) < SYNC_HARD_SEEK_COOLDOWN_MS
          if (inSeekCooldown && absDrift <= 6.0) {
            return
          }
        }
        this.seek(remotePosition)
      }
    }
  }

  async play(filePath: string, startAt = 0) {
    const seq = ++this.playSeq
    this.desiredPaused = false
    this.pendingTauriLoad = null
    this.nativeTrackLoaded = false
    this.playInFlight = true
    this.currentFilePath = filePath
    this.hasEnded = false
    this.localPosition = startAt
    try {
      if (isTauri()) {
        await this.ensurePositionListener()
        if (seq !== this.playSeq || this.desiredPaused) return
      }
      if (this.webAudio) {
        this.isLocallyPlaying = false
        try {
          const started = await this.webAudio.play(filePath, startAt)
          if (started === false || seq !== this.playSeq || this.desiredPaused) {
            // Superseded or aborted by a newer play/pause/resume transition
            return
          }
          this.isLocallyPlaying = true
          this.lastPlayStartedAt = Date.now()
          ;(this.webAudio as any)?.setPlaybackRate?.(1.0)
          this.lastFailedTrackId = null
          this.mediaErrorRetryCount = 0
          this.setAutoplayBlocked(false)
        } catch (e) {
          this.isLocallyPlaying = false
          if (isAutoplayBlockedErr(e)) {
            this.setAutoplayBlocked(true)
          } else {
            this.recordMediaFailure(this.currentTrackId)
            console.warn('[room-audio] webAudio play error:', e)
            const msg = formatAudioErrorMessage(e)
            if (msg && !isAbortLikeAudioError(msg)) {
              this.callbacks?.onError?.(msg, this.currentTrackId)
            }
          }
          return
        }
        try {
          this.callbacks?.onPlaybackReady?.(this.currentTrackId)
        } catch {}
      } else if (isTauri()) {
        const playGen = ++this.nativeGenCounter
        this.minAcceptedPosGen = playGen
        this.isLocallyPlaying = false
        this.setAutoplayBlocked(false)
        try {
          await call('audio_play', {
            filePath,
            crossfadeDuration: 0,
            startOffset: startAt,
            channel: 'room',
            playGen,
          })
          if (seq !== this.playSeq || this.desiredPaused) {
            if (this.desiredPaused && this.currentFilePath === filePath) {
              this.nativeTrackLoaded = true
              call('audio_pause', { channel: 'room' }).catch(() => {})
            }
            return
          }
          this.nativeTrackLoaded = true
          this.isLocallyPlaying = true
          this.lastPlayStartedAt = Date.now()
          this.lastFailedTrackId = null
          this.mediaErrorRetryCount = 0
          try {
            this.callbacks?.onPlaybackReady?.(this.currentTrackId)
          } catch {}
        } catch (e) {
          if (seq !== this.playSeq) return
          this.nativeTrackLoaded = false
          this.isLocallyPlaying = false
          this.recordMediaFailure(this.currentTrackId)
          console.warn('[room-audio] desktop audio_play error:', e)
          const msg = formatAudioErrorMessage(e)
          if (msg && !isAbortLikeAudioError(msg)) {
            this.callbacks?.onError?.(msg, this.currentTrackId)
          }
        }
      } else {
        // Headless / non-DOM unit test environment with no WebAudioPlayer
        this.isLocallyPlaying = true
        this.setAutoplayBlocked(false)
        try {
          this.callbacks?.onPlaybackReady?.(this.currentTrackId)
        } catch {}
      }
    } finally {
      if (seq === this.playSeq) {
        this.playInFlight = false
      }
    }
  }

  private pendingTauriLoad: { filePath: string; startAt: number } | null = null

  async load(filePath: string, startAt = 0) {
    this.currentFilePath = filePath
    this.hasEnded = false
    this.nativeTrackLoaded = false
    this.isLocallyPlaying = false
    this.setAutoplayBlocked(false)
    this.localPosition = startAt
    if (this.webAudio) {
      try {
        this.webAudio.preload(filePath, startAt)
      } catch (e) {
        console.warn('[room-audio] webAudio preload error:', e)
      }
    } else if (isTauri()) {
      // Defer starting the native desktop sink until playback actually resumes:
      // calling `audio_play` followed by `audio_pause` produced an audible blip
      // whenever joining a paused room.
      this.pendingTauriLoad = { filePath, startAt }
    }
  }

  pause() {
    this.playSeq++
    this.desiredPaused = true
    const wasInFlight = this.playInFlight
    this.playInFlight = false
    this.isLocallyPlaying = false
    this.setAutoplayBlocked(false)
    if (this.webAudio) {
      ;(this.webAudio as any).setPlaybackRate?.(1.0)
      this.webAudio.pause()
    } else if (isTauri() && !this.pendingTauriLoad && (this.nativeTrackLoaded || wasInFlight)) {
      call('audio_pause', { channel: 'room' }).catch(() => {})
    }
  }

  /**
   * Pause Room audio in-place while keeping the loaded `<audio>` element or
   * native `AudioChannel::Room` sink warm in memory for instant zero-lag resume.
   */
  suspend() {
    this.playSeq++
    this.desiredPaused = true
    const wasInFlight = this.playInFlight
    this.playInFlight = false
    this.isLocallyPlaying = false
    this.setAutoplayBlocked(false)
    if (this.latestTarget) {
      this.latestTarget = { ...this.latestTarget, isPlaying: false }
    }
    if (this.webAudio) {
      ;(this.webAudio as any).setPlaybackRate?.(1.0)
      this.webAudio.pause()
    } else if (isTauri() && !this.pendingTauriLoad && (this.nativeTrackLoaded || wasInFlight)) {
      call('audio_pause', { channel: 'room' }).catch(() => {})
    }
  }

  async resume(startAt?: number) {
    if (this.resumeInFlight || this.playInFlight) return
    if (isTauri() && (this.pendingTauriLoad || !this.nativeTrackLoaded)) {
      const targetPath = this.pendingTauriLoad?.filePath ?? this.currentFilePath
      const targetStart = startAt ?? this.pendingTauriLoad?.startAt ?? this.localPosition
      if (!targetPath) return
      this.pendingTauriLoad = null
      this.resumeInFlight = true
      try {
        await this.play(targetPath, targetStart)
      } finally {
        this.resumeInFlight = false
      }
      if (this.latestTarget) {
        if (!this.latestTarget.isPlaying) {
          if (this.isLocallyPlaying) this.pause()
        } else if (
          this.isLocallyPlaying &&
          Math.abs(this.getPosition() - this.latestTarget.remotePosition) > DRIFT_TOLERANCE_SECONDS
        ) {
          this.seek(this.latestTarget.remotePosition)
        }
      }
      return
    }
    const missingWebSource =
      this.webAudio &&
      (typeof this.webAudio.hasLoadedSource === 'function' ? !this.webAudio.hasLoadedSource() : false)
    if (missingWebSource && this.currentFilePath) {
      await this.play(this.currentFilePath, startAt ?? this.localPosition)
      return
    }
    const seq = ++this.playSeq
    this.desiredPaused = false
    if (isTauri()) {
      await this.ensurePositionListener()
      if (seq !== this.playSeq || this.desiredPaused) return
    }
    if (this.webAudio) {
      let seekTarget: number | undefined
      if (startAt !== undefined && Math.abs(this.webAudio.currentTime - startAt) > DRIFT_TOLERANCE_SECONDS) {
        this.webAudio.seek(startAt)
        this.localPosition = startAt
        seekTarget = startAt
      }
      this.resumeInFlight = true
      try {
        const started = await this.webAudio.resume(seekTarget)
        if (started === false || seq !== this.playSeq || this.desiredPaused) {
          // Superseded or aborted by a newer play/pause/resume transition
          return
        }
        this.isLocallyPlaying = true
        this.lastPlayStartedAt = Date.now()
        ;(this.webAudio as any)?.setPlaybackRate?.(1.0)
        this.lastFailedTrackId = null
        this.mediaErrorRetryCount = 0
        this.setAutoplayBlocked(false)
      } catch (e) {
        this.isLocallyPlaying = false
        if (isAutoplayBlockedErr(e)) {
          this.setAutoplayBlocked(true)
        } else {
          this.recordMediaFailure(this.currentTrackId)
          console.warn('[room-audio] webAudio resume error:', e)
        }
        return
      } finally {
        this.resumeInFlight = false
      }
      try {
        this.callbacks?.onPlaybackReady?.(this.currentTrackId)
      } catch {}
    } else if (isTauri()) {
      this.resumeInFlight = true
      this.setAutoplayBlocked(false)
      try {
        if (startAt !== undefined && Math.abs(this.localPosition - startAt) > DRIFT_TOLERANCE_SECONDS) {
          await call('audio_seek', { seconds: startAt, channel: 'room' }).catch(() => {})
          this.localPosition = startAt
        }
        if (seq !== this.playSeq || this.desiredPaused) return
        await call('audio_resume', { channel: 'room' })
        if (seq !== this.playSeq || this.desiredPaused) {
          if (this.desiredPaused) {
            call('audio_pause', { channel: 'room' }).catch(() => {})
          }
          return
        }
        this.isLocallyPlaying = true
        try {
          this.callbacks?.onPlaybackReady?.(this.currentTrackId)
        } catch {}
      } catch (e) {
        this.nativeTrackLoaded = false
        this.isLocallyPlaying = false
        if (seq === this.playSeq && !this.desiredPaused && this.currentFilePath) {
          const fallbackPath = this.currentFilePath
          const fallbackStart = startAt ?? this.localPosition
          this.resumeInFlight = false
          await this.play(fallbackPath, fallbackStart)
          return
        }
        console.warn('[room-audio] desktop audio_resume error:', e)
      } finally {
        this.resumeInFlight = false
      }
    } else {
      this.isLocallyPlaying = true
      this.setAutoplayBlocked(false)
      try {
        this.callbacks?.onPlaybackReady?.(this.currentTrackId)
      } catch {}
    }
  }

  /**
   * Synchronously unlock `AudioContext` + `<audio>` inside a trusted user gesture
   * (click / pointerup / touchend / keydown) and immediately start synced Room audio.
   */
  async unlockFromGesture(
    track: RoomTrack | null,
    targetPosition: number,
    isPlaying: boolean,
    volume: number,
    resolveFilePath: (id: string) => Promise<string | null>,
  ): Promise<boolean> {
    if (this.webAudio && typeof (this.webAudio as any).unlockSync === 'function') {
      ;(this.webAudio as any).unlockSync()
    }
    const clampedVolume = Math.max(0, Math.min(100, Number.isFinite(volume) ? volume : 80))
    this.setVolume(clampedVolume)

    if (!track || !isPlaying) {
      this.setAutoplayBlocked(false)
      return true
    }

    const hasLoaded =
      this.webAudio &&
      (typeof this.webAudio.hasLoadedSource === 'function'
        ? this.webAudio.hasLoadedSource()
        : Boolean(this.currentFilePath))
    if (hasLoaded && this.currentTrackId === track.id) {
      this.lastFailedTrackId = null
      this.mediaErrorRetryCount = 0
      await this.resume(targetPosition)
      return this.isLocallyPlaying
    }

    this.lastFailedTrackId = null
    this.mediaErrorRetryCount = 0
    this.setAutoplayBlocked(false)
    await this.syncPlayback(track, targetPosition, true, clampedVolume, resolveFilePath)
    return this.isLocallyPlaying
  }

  seek(seconds: number) {
    this.localPosition = seconds
    if (this.webAudio) {
      ;(this.webAudio as any).setPlaybackRate?.(1.0)
      this.lastSyncSeekAt = Date.now()
      this.webAudio.seek(seconds)
    } else if (isTauri()) {
      if (this.pendingTauriLoad) {
        this.pendingTauriLoad.startAt = seconds
      } else {
        this.lastSyncSeekAt = Date.now()
        this.desktopSeekInFlight = true
        Promise.resolve(call('audio_seek', { seconds, channel: 'room' }))
          .catch(() => {})
          .finally(() => {
            this.desktopSeekInFlight = false
          })
      }
    }
  }

  setVolume(value: number) {
    if (this.lastAppliedVolume === value) return
    this.lastAppliedVolume = value
    if (this.webAudio) {
      this.webAudio.setVolume(value)
    } else if (isTauri()) {
      call('audio_set_volume', { value, channel: 'room' }).catch(() => {
        if (this.lastAppliedVolume === value) {
          this.lastAppliedVolume = null
        }
      })
    }
  }

  stop() {
    this.loadGen++
    this.playSeq++
    this.desiredPaused = true
    this.nativeTrackLoaded = false
    this.playInFlight = false
    this.resumeInFlight = false
    this.desktopSeekInFlight = false
    this.lastAppliedVolume = null
    this.minAcceptedPosGen = this.nativeGenCounter + 1
    this.loadingTrackId = null
    this.latestTarget = null
    this.pendingTauriLoad = null
    this.isLocallyPlaying = false
    this.lastFailedTrackId = null
    this.lastFailureAt = 0
    this.mediaErrorRetryCount = 0
    this.lastSyncSeekAt = 0
    this.lastPlayStartedAt = 0
    this.setAutoplayBlocked(false)
    this.hasEnded = false
    this.currentTrackId = null
    this.currentFilePath = null
    this.localPosition = 0
    this.cleanupPositionListener()
    if (this.webAudio) {
      ;(this.webAudio as any).setPlaybackRate?.(1.0)
      this.webAudio.stop()
    } else if (isTauri()) {
      call('audio_stop', { channel: 'room' }).catch(() => {})
    }
  }

  /**
   * Suspend room audio cleanly when personal playback starts. Now that Desktop
   * runs dedicated `Personal` and `Room` channels, `suspend()` pauses only the
   * Room channel and keeps it warm without disturbing Personal playback.
   */
  detachForPersonalPlayback() {
    this.suspend()
  }

  getPosition(): number {
    if (this.webAudio) {
      return this.webAudio.currentTime
    }
    return this.localPosition
  }

  destroy() {
    this.stop()
    this.cleanupPositionListener()
    this.webAudio?.destroy()
    this.webAudio = null
  }
}

export class RoomSyncService {
  rooms = $state<RoomMeta[]>([])
  currentRoom = $state<RoomData | null>(null)
  myRole = $state<RoomRole>('listener')
  localCurrentTime = $state<number>(0)
  driftTolerance = DRIFT_TOLERANCE_SECONDS
  isConnecting = $state<boolean>(false)
  lastError = $state<string | null>(null)
  localHeadphoneVolume = $state<number>(100)
  localRoomAudioMuted = $state<boolean>(false)
  autoplayBlocked = $state<boolean>(false)
  lastAudioError = $state<string | null>(null)
  playbackSource = $state<'room' | 'personal'>('room')
  savedPresets = $state<SavedRoomPreset[]>([])

  isInRoom = $derived(this.currentRoom !== null)
  activePlaybackSource = $derived<'room' | 'personal'>(
    this.currentRoom !== null ? this.playbackSource : 'personal'
  )
  members = $derived<RoomMember[]>(
    this.currentRoom ? Object.values(this.currentRoom.members) : []
  )
  queue = $derived<QueueEntry[]>(
    this.currentRoom?.playback.queue ?? []
  )
  playbackState = $derived<RoomPlayback | null>(
    this.currentRoom?.playback ?? null
  )
  isPlaying = $derived<boolean>(
    this.currentRoom?.playback.is_playing ?? false
  )
  currentTrack = $derived<RoomTrack | null>(
    this.currentRoom?.playback.track ?? null
  )
  duration = $derived<number>(
    Number(this.currentRoom?.playback.track?.duration) || 0
  )
  repeatMode = $derived<RoomRepeatMode>(
    this.currentRoom?.meta.repeat_mode ?? 'off'
  )
  isVolumeSynced = $derived<boolean>(
    Boolean(this.currentRoom?.meta.sync_volume)
  )
  isCafePinnedAdmin = $derived<boolean>(
    (isTauri() || (authState.canWrite && !safeIsGuestMode())) &&
      Boolean(this.currentRoom?.meta.is_pinned)
  )
  effectiveVolume = $derived<number>(
    this.currentRoom?.meta.sync_volume
      ? (this.currentRoom?.playback.volume ?? 80)
      : this.localHeadphoneVolume
  )
  requests = $derived<RoomRequestEntry[]>(
    this.currentRoom?.requests ?? []
  )
  pendingRequestsCount = $derived<number>(
    (this.currentRoom?.requests ?? []).filter((r) => !r.status || r.status === 'pending').length
  )

  isOwner = $derived(this.myRole === 'owner' || this.isCafePinnedAdmin)
  isDj = $derived(this.myRole === 'dj')
  isListener = $derived(this.myRole === 'listener' && !this.isCafePinnedAdmin)
  canControlPlayback = $derived(
    this.myRole === 'owner' || this.myRole === 'dj' || this.isCafePinnedAdmin
  )
  canManageQueue = $derived(
    this.myRole === 'owner' || this.myRole === 'dj' || this.isCafePinnedAdmin
  )
  canAddToQueue = $derived(
    this.myRole === 'owner' ||
      this.myRole === 'dj' ||
      this.isCafePinnedAdmin ||
      this.currentRoom?.meta.playback_mode === 'jukebox'
  )
  canManageMembers = $derived(this.myRole === 'owner' || this.isCafePinnedAdmin)

  private lastLocalPosTickAt = 0
  private lastRoomTickAt = 0
  private lastOsTrackId: string | null = null
  private lastOsPlaying: boolean | null = null
  private lastAudioErrorToastAt = 0
  private lastAudioErrorKey = ''
  private cleanupGestureUnlock: (() => void) | null = null
  private unlockingAudioInFlight: Promise<boolean> | null = null
  private audioEngine = new RoomAudioEngine({
    onPosition: (pos) => {
      if (this.currentRoom && this.playbackSource === 'room' && !this.localRoomAudioMuted) {
        this.lastLocalPosTickAt = Date.now()
        this.localCurrentTime = pos
      }
    },
    onEnded: () => {
      if (
        !this.currentRoom ||
        this.playbackSource !== 'room' ||
        this.localRoomAudioMuted ||
        !this.canControlPlayback ||
        !this.isPlaying ||
        this.duration > 0
      ) {
        return
      }
      if (this.repeatMode === 'one') {
        void this.seek(0).catch(() => {})
      } else {
        void this.skip().catch(() => {})
      }
    },
    onPlaybackReady: (trackId) => {
      this.lastAudioError = null
      if (!this.currentRoom) return
      Promise.resolve(
        call('room_playback_ready', {
          roomId: this.currentRoom.meta.id,
          room_id: this.currentRoom.meta.id,
          trackId: trackId ?? undefined,
          track_id: trackId ?? undefined,
          deviceId: this.effectiveDeviceId(),
          device_id: this.effectiveDeviceId(),
          memberToken: this.getMemberToken(this.currentRoom.meta.id) ?? undefined,
          member_token: this.getMemberToken(this.currentRoom.meta.id) ?? undefined,
        }),
      ).catch(() => {})
    },
    onAutoplayBlockedChange: (blocked) => {
      this.autoplayBlocked = blocked
      if (blocked && this.currentRoom && this.playbackSource === 'room' && !this.localRoomAudioMuted) {
        this.armGestureAudioUnlock()
      } else if (!blocked) {
        this.disarmGestureAudioUnlock()
      }
    },
    onError: (msg, trackId) => {
      if (!this.currentRoom || this.playbackSource !== 'room' || this.localRoomAudioMuted) return
      this.lastAudioError = msg
      const key = `${trackId ?? ''}:${msg}`
      const now = Date.now()
      if (key !== this.lastAudioErrorKey || now - this.lastAudioErrorToastAt >= 15000) {
        this.lastAudioErrorKey = key
        this.lastAudioErrorToastAt = now
        toasts.error(msg)
      }
    },
  })
  private unlisteners: UnlistenFn[] = []
  private cleanupWindowListeners: Array<() => void> = []
  private resyncDebounceTimer: ReturnType<typeof setTimeout> | null = null
  trackPathCache = new Map<string, string>()
  private tracksFetchedOnce = false
  private inflightTracksFetch: Promise<void> | null = null
  private activeMemberDeviceId: string | null = null
  private roomActionGen = 0
  private pendingJoinRoomId: string | null = null
  private memberTokens = new Map<string, string>()
  private creatorTokens = new Map<string, string>()
  private lastJoinPasswordByRoom = new Map<string, string>()
  private silentRejoinInFlight: Promise<boolean> | null = null
  private lastPrefetchedNextVideoId: string | null = null
  private heartbeatInterval: ReturnType<typeof setInterval> | null = null

  private suspendPersonalAudioForRoom() {
    try {
      if (typeof (audioState as any).suspendForRoom === 'function') {
        ;(audioState as any).suspendForRoom()
      } else {
        audioState.stop()
      }
    } catch (e) {
      console.warn('[room-sync] error suspending personal audio for room:', e)
    }
  }

  private async attemptSilentRejoin(
    roomId: string,
    freshRoom?: RoomData | null,
  ): Promise<boolean> {
    if (this.silentRejoinInFlight) return this.silentRejoinInFlight
    const storedPassword = this.lastJoinPasswordByRoom.get(roomId)
    const creatorToken = this.getCreatorToken(roomId)
    const isAdmin = isTauri() || (authState.canWrite && !safeIsGuestMode())
    const isPrivate = (freshRoom ?? this.currentRoom)?.meta.visibility === 'private'
    if (isPrivate && !storedPassword && !creatorToken && !isAdmin) {
      return false
    }

    const gen = this.roomActionGen
    const selfId = this.effectiveDeviceId()
    const run = (async () => {
      try {
        const res = await call<{ role: RoomRole; room: RoomData; member_token?: string }>(
          'room_join',
          {
            roomId,
            room_id: roomId,
            password: storedPassword || undefined,
            deviceName: deviceName(),
            device_name: deviceName(),
            deviceId: selfId,
            device_id: selfId,
            creatorToken,
            creator_token: creatorToken,
            adminBypass: isAdmin,
            admin_bypass: isAdmin,
          },
        )
        if (gen !== this.roomActionGen || !this.currentRoom || this.currentRoom.meta.id !== roomId) {
          return false
        }
        if (res.member_token) {
          this.setMemberToken(roomId, res.member_token)
        }
        let nextRoom = res.room
        if (
          nextRoom?.playback &&
          !nextRoom.playback.track &&
          ((nextRoom.playback as any).trackId || (nextRoom.playback as any).track_id)
        ) {
          if (freshRoom?.playback?.track) {
            nextRoom = { ...freshRoom, members: res.room.members }
          } else {
            const hydrated = await this.getRoom(roomId).catch(() => null)
            if (hydrated?.playback?.track) {
              nextRoom = hydrated
            }
          }
        }
        if (gen !== this.roomActionGen || !this.currentRoom || this.currentRoom.meta.id !== roomId) {
          return false
        }
        this.activeMemberDeviceId = selfId
        this.currentRoom = nextRoom
        this.myRole = res.role
        this.startHeartbeat(roomId)
        return true
      } catch {
        return false
      }
    })().finally(() => {
      if (this.silentRejoinInFlight === run) {
        this.silentRejoinInFlight = null
      }
    })
    this.silentRejoinInFlight = run
    return run
  }

  effectiveDeviceId(): string {
    return this.activeMemberDeviceId || deviceId()
  }

  getMemberToken(roomId?: string): string | undefined {
    const id = roomId || this.currentRoom?.meta.id
    if (!id) return undefined
    if (this.memberTokens.has(id)) return this.memberTokens.get(id)
    const raw = safeLocalGet('omni_room_member_tokens')
    if (raw) {
      try {
        const stored = JSON.parse(raw)
        return stored[id]
      } catch {}
    }
    return undefined
  }

  setMemberToken(roomId: string, token: string) {
    this.memberTokens.set(roomId, token)
    try {
      const stored = JSON.parse(safeLocalGet('omni_room_member_tokens') || '{}')
      stored[roomId] = token
      safeLocalSet('omni_room_member_tokens', JSON.stringify(stored))
    } catch {}
  }

  getCreatorToken(roomId?: string): string | undefined {
    const id = roomId || this.currentRoom?.meta.id
    if (!id) return undefined
    if (this.creatorTokens.has(id)) return this.creatorTokens.get(id)
    const raw = safeLocalGet('omni_room_creator_tokens')
    if (raw) {
      try {
        const stored = JSON.parse(raw)
        return stored[id]
      } catch {}
    }
    return undefined
  }

  setCreatorToken(roomId: string, token: string) {
    this.creatorTokens.set(roomId, token)
    try {
      const stored = JSON.parse(safeLocalGet('omni_room_creator_tokens') || '{}')
      stored[roomId] = token
      safeLocalSet('omni_room_creator_tokens', JSON.stringify(stored))
    } catch {}
  }

  startHeartbeat(roomId: string) {
    this.stopHeartbeat()
    this.heartbeatInterval = setInterval(async () => {
      if (!this.isInRoom || this.currentRoom?.meta.id !== roomId) {
        this.stopHeartbeat()
        return
      }
      try {
        await call('room_heartbeat', {
          roomId,
          room_id: roomId,
          deviceId: this.effectiveDeviceId(),
          device_id: this.effectiveDeviceId(),
          memberToken: this.getMemberToken(roomId),
          member_token: this.getMemberToken(roomId),
        })
      } catch (e) {
        const msg = e instanceof Error ? e.message : String(e ?? '')
        if (/not a member of room|not in room|room member token/i.test(msg)) {
          void this.attemptSilentRejoin(roomId)
        }
        console.warn('[room-sync] heartbeat failed:', e)
      }
    }, 25_000)
  }

  stopHeartbeat() {
    if (this.heartbeatInterval) {
      clearInterval(this.heartbeatInterval)
      this.heartbeatInterval = null
    }
  }

  setLocalVolume(value: number) {
    const clamped = Math.max(0, Math.min(100, Number.isFinite(value) ? Math.round(value) : 100))
    this.localHeadphoneVolume = clamped
    if (
      this.playbackSource === 'room' &&
      !this.localRoomAudioMuted &&
      !isPersonalAudioPlayingLocally()
    ) {
      this.audioEngine.setVolume(clamped)
    }
  }

  /**
   * Register capture-phase user-activation listeners so opening a shared room URL
   * (`http://<lan-ip>:37711/?token=...&room=...`) without a prior gesture automatically
   * unlocks WebAudio + starts synced Room audio on the very first click, tap, or keypress
   * anywhere on the page — with zero need to leave and re-join the room.
   */
  private armGestureAudioUnlock() {
    if (this.cleanupGestureUnlock || isTauri()) return
    if (typeof window === 'undefined' || typeof window.addEventListener !== 'function') return

    const events = ['click', 'pointerup', 'touchend', 'keydown'] as const
    const onGesture = (ev: Event) => {
      if (!this.currentRoom || this.playbackSource !== 'room' || this.localRoomAudioMuted) {
        this.disarmGestureAudioUnlock()
        return
      }
      const target = (ev as { target?: unknown })?.target as { closest?: (sel: string) => unknown } | null
      if (target && typeof target.closest === 'function' && target.closest('[data-no-room-unlock]')) {
        return
      }
      void this.unlockRoomAudio()
    }

    for (const evt of events) {
      window.addEventListener(evt, onGesture, { capture: true, passive: true })
    }
    this.cleanupGestureUnlock = () => {
      if (typeof window !== 'undefined' && typeof window.removeEventListener === 'function') {
        for (const evt of events) {
          window.removeEventListener(evt, onGesture, { capture: true } as EventListenerOptions)
        }
      }
    }
  }

  private disarmGestureAudioUnlock() {
    const cleanup = this.cleanupGestureUnlock
    this.cleanupGestureUnlock = null
    if (cleanup) {
      try {
        cleanup()
      } catch {}
    }
  }

  /**
   * Unlock browser `AudioContext` + `<audio>` inside a user gesture and resume
   * Room audio at the exact live interpolated position.
   */
  async unlockRoomAudio(): Promise<boolean> {
    if (!this.currentRoom) {
      this.autoplayBlocked = false
      this.disarmGestureAudioUnlock()
      return false
    }
    if (this.unlockingAudioInFlight) {
      return this.unlockingAudioInFlight
    }

    try {
      if (typeof (audioState as any).suspendForRoom === 'function') {
        ;(audioState as any).suspendForRoom()
      } else if (isPersonalAudioPlayingLocally()) {
        audioState.stop()
      }
    } catch {}

    this.playbackSource = 'room'
    this.localRoomAudioMuted = false
    setRoomSyncActive(true)
    setRoomMembershipFlag(true)

    const pb = this.currentRoom.playback
    const elapsed =
      pb?.is_playing && this.lastRoomTickAt > 0
        ? Math.min(2.0, Math.max(0, (Date.now() - this.lastRoomTickAt) / 1000))
        : 0
    const targetPos = (pb?.position_seconds ?? 0) + elapsed
    this.localCurrentTime = targetPos
    const shouldSyncVolume = !!this.currentRoom.meta.sync_volume
    const effectiveVolume = shouldSyncVolume ? (pb?.volume ?? 80) : this.localHeadphoneVolume

    const p = this.audioEngine
      .unlockFromGesture(
        pb?.track ?? null,
        targetPos,
        Boolean(pb?.is_playing),
        effectiveVolume,
        (id) => this.resolveFilePath(id, pb?.track),
      )
      .then((ok) => {
        if (ok || !pb?.is_playing) {
          this.autoplayBlocked = false
          this.disarmGestureAudioUnlock()
        }
        if (pb) {
          this.syncOsRoomMetadata(pb.track, pb.is_playing)
        }
        return ok
      })
      .finally(() => {
        if (this.unlockingAudioInFlight === p) {
          this.unlockingAudioInFlight = null
        }
      })

    this.unlockingAudioInFlight = p
    return p
  }

  loadSavedPresets() {
    const data = safeLocalGet('omni_saved_room_presets')
    if (!data) return
    try {
      this.savedPresets = JSON.parse(data)
    } catch {
      this.savedPresets = []
    }
  }

  saveCurrentRoomPreset(name?: string) {
    if (!this.currentRoom) return
    const meta = this.currentRoom.meta
    const queue = this.currentRoom.playback.queue || []
    const trackIds = queue.map((e) => e.track_id)
    if (this.currentRoom.playback.track?.id) {
      trackIds.unshift(this.currentRoom.playback.track.id)
    }
    const preset: SavedRoomPreset = {
      id: `preset-${Date.now()}`,
      name: name?.trim() || meta.name,
      description: meta.description,
      visibility: meta.visibility,
      playback_mode: meta.playback_mode,
      repeat_mode: meta.repeat_mode || 'off',
      request_policy: meta.request_policy || 'approval',
      track_ids: Array.from(new Set(trackIds)),
      track_count: trackIds.length,
      cover_url: meta.cover_url,
      saved_at: Math.floor(Date.now() / 1000),
    }
    this.savedPresets = [preset, ...this.savedPresets.filter((p) => p.name !== preset.name)]
    safeLocalSet('omni_saved_room_presets', JSON.stringify(this.savedPresets))
  }

  deleteSavedPreset(presetId: string) {
    this.savedPresets = this.savedPresets.filter((p) => p.id !== presetId)
    safeLocalSet('omni_saved_room_presets', JSON.stringify(this.savedPresets))
  }

  async reopenSavedPreset(preset: SavedRoomPreset): Promise<RoomData> {
    const created = await this.createRoom({
      name: preset.name,
      description: preset.description,
      visibility: preset.visibility,
      playbackMode: preset.playback_mode,
      coverUrl: preset.cover_url,
      repeatMode: preset.repeat_mode,
      requestPolicy: preset.request_policy,
    })
    const joined = await this.joinRoom(created.meta.id)
    if (preset.repeat_mode && preset.repeat_mode !== 'off') {
      await this.setRepeatMode(created.meta.id, preset.repeat_mode).catch(() => {})
    }
    if (preset.track_ids && preset.track_ids.length > 0) {
      await this.queueAddBatch(created.meta.id, preset.track_ids).catch(() => {})
    }
    return joined.room
  }

  constructor() {
    this.loadSavedPresets()
    this.setupSseListeners()
    setRoomPlaybackCoordinator({
      onPersonalPlay: () => {
        this.handlePersonalPlaybackStarted()
      },
      onMediaAction: (action) => this.handleMediaAction(action),
      onVolumeChange: (value) => {
        if (!this.isInRoom || this.playbackSource !== 'room') return false
        if (this.isVolumeSynced && this.canControlPlayback) {
          void this.setVolume(value).catch(() => {})
        } else {
          this.setLocalVolume(value)
        }
        return true
      },
      onMuteChange: (muted) => {
        if (!this.isInRoom || this.playbackSource !== 'room') return false
        this.setRoomAudioMuted(muted)
        return true
      },
      onRepeatModeChange: (mode) => {
        if (!this.isInRoom || this.playbackSource !== 'room') return false
        if (this.canControlPlayback) {
          void this.setRepeatMode(mode).catch(() => {})
        }
        return true
      },
      isRoomMember: () => this.isInRoom,
    })
    optionalExport<(h: (a: 'play' | 'pause' | 'toggle' | 'next' | 'previous') => boolean) => void>(
      deviceSyncMod,
      'setRoomMediaActionHandler',
    )?.((action) => this.handleMediaAction(action))

    if (typeof window !== 'undefined') {
      const leaveBeacon = () => {
        if (!this.currentRoom || isTauri()) return
        const roomId = this.currentRoom.meta.id
        const memberToken = this.getMemberToken(roomId)
        const gapReq = buildGapRequest('room_leave', {
          roomId,
          deviceId: this.effectiveDeviceId(),
          memberToken,
        })
        const url = `${apiBaseUrl()}/graphql?op=room_leave`
        const token = authToken()
        const headers: Record<string, string> = { 'Content-Type': 'application/json' }
        if (token) headers['Authorization'] = `Bearer ${token}`
        if (gapReq.idempotencyKey) headers['Idempotency-Key'] = gapReq.idempotencyKey
        const body = JSON.stringify({
          query: gapReq.query,
          operationName: gapReq.operationName,
          variables: gapReq.variables,
        })
        try {
          fetch(url, { method: 'POST', headers, body, keepalive: true })
        } catch {}
      }

      window.addEventListener('pagehide', leaveBeacon)
      window.addEventListener('beforeunload', leaveBeacon)
      const onOnline = () => this.scheduleRoomResync()
      const onVisibilityChange = () => {
        if (typeof document !== 'undefined' && document.visibilityState === 'visible') {
          this.scheduleRoomResync()
        }
      }
      if (typeof window.addEventListener === 'function') {
        window.addEventListener('online', onOnline)
      }
      if (typeof document !== 'undefined' && typeof document.addEventListener === 'function') {
        document.addEventListener('visibilitychange', onVisibilityChange)
      }
      this.cleanupWindowListeners.push(() => {
        if (typeof window.removeEventListener === 'function') {
          window.removeEventListener('pagehide', leaveBeacon)
          window.removeEventListener('beforeunload', leaveBeacon)
          window.removeEventListener('online', onOnline)
        }
        if (typeof document !== 'undefined' && typeof document.removeEventListener === 'function') {
          document.removeEventListener('visibilitychange', onVisibilityChange)
        }
      })
    }
  }

  private scheduleRoomResync() {
    if (this.resyncDebounceTimer) clearTimeout(this.resyncDebounceTimer)
    this.resyncDebounceTimer = setTimeout(() => {
      this.resyncDebounceTimer = null
      void this.reconcileActiveRoom()
    }, 250)
  }

  async reconcileActiveRoom() {
    if (!this.currentRoom) return
    const roomId = this.currentRoom.meta.id
    const gen = this.roomActionGen
    try {
      const [freshRoom, freshRequests] = await Promise.all([
        this.getRoom(roomId),
        call<RoomRequestEntry[]>('room_request_list', {
          roomId,
          room_id: roomId,
        }).catch(() => null),
      ])
      if (gen !== this.roomActionGen || !this.currentRoom || this.currentRoom.meta.id !== roomId) {
        return
      }
      if (freshRoom && freshRoom.meta) {
        if (Array.isArray(freshRequests)) {
          freshRoom.requests = freshRequests
        } else if (freshRoom.requests === undefined) {
          freshRoom.requests = this.currentRoom.requests
        }
        const selfId = this.effectiveDeviceId()
        const memberEntry = freshRoom.members?.[selfId] || freshRoom.members?.[deviceId()]
        if (
          !memberEntry &&
          freshRoom.meta.owner_device_id !== selfId &&
          freshRoom.meta.owner_device_id !== deviceId()
        ) {
          const rejoined = await this.attemptSilentRejoin(roomId, freshRoom)
          if (!rejoined) {
            this.cleanupRoomLocal()
          }
          return
        }
        this.currentRoom = freshRoom
        if (memberEntry?.role) {
          this.myRole = memberEntry.role
        }
        if (freshRoom.playback) {
          this.lastRoomTickAt = Date.now()
          // Only overwrite localCurrentTime if audio is not actively playing locally
          // (or if drift is large enough to warrant a correction). This prevents the
          // progress bar from jumping to stale server positions on re-focus.
          const isLocallyActive =
            this.audioEngine.isPlayingLocally() &&
            Date.now() - this.lastLocalPosTickAt <= 2000
          if (
            !isLocallyActive ||
            Math.abs(this.localCurrentTime - freshRoom.playback.position_seconds) >
              this.driftTolerance * 3
          ) {
            this.localCurrentTime = freshRoom.playback.position_seconds
          }
          if (
            this.playbackSource === 'room' &&
            !this.localRoomAudioMuted &&
            !isPersonalAudioPlayingLocally()
          ) {
            const shouldSyncVolume = !!freshRoom.meta.sync_volume
            const effectiveVolume = shouldSyncVolume
              ? freshRoom.playback.volume
              : this.localHeadphoneVolume
            await this.audioEngine.syncPlayback(
              freshRoom.playback.track,
              freshRoom.playback.position_seconds,
              freshRoom.playback.is_playing,
              effectiveVolume,
              (id) => this.resolveFilePath(id, freshRoom.playback.track),
            )
            this.syncOsRoomMetadata(freshRoom.playback.track, freshRoom.playback.is_playing)
          }
        }
      }
    } catch (e) {
      const msg = e instanceof Error ? e.message : String(e ?? '')
      if (/room not found|404/i.test(msg)) {
        this.cleanupRoomLocal()
      }
      console.warn('[room-sync] reconcileActiveRoom failed:', e)
    }
  }

  private syncOsRoomMetadata(track: RoomTrack | null, isPlaying: boolean) {
    if (!this.isInRoom || this.playbackSource !== 'room') return
    const effectivelyPlaying = isPlaying && !this.localRoomAudioMuted
    const trackId = track?.id ?? null
    const trackChanged = trackId !== this.lastOsTrackId
    const playChanged = effectivelyPlaying !== this.lastOsPlaying
    this.lastOsTrackId = trackId
    this.lastOsPlaying = effectivelyPlaying

    const resolveCover = optionalExport<(url?: string | null) => string | undefined>(
      audioMod,
      'resolveCoverUrl',
    )
    const resolvedCover = track?.cover_url
      ? typeof resolveCover === 'function'
        ? resolveCover(track.cover_url)
        : track.cover_url
      : undefined

    if (typeof navigator !== 'undefined' && 'mediaSession' in navigator) {
      try {
        if (track && trackChanged) {
          navigator.mediaSession.metadata = new MediaMetadata({
            title: track.title,
            artist: track.artist,
            album: this.currentRoom?.meta.name || 'Omni Room',
            artwork: resolvedCover
              ? [{ src: resolvedCover, sizes: '512x512', type: 'image/jpeg' }]
              : [],
          })
        }
        if (playChanged) {
          navigator.mediaSession.playbackState = effectivelyPlaying ? 'playing' : 'paused'
          if (!isTauri() && typeof navigator.mediaSession.setActionHandler === 'function') {
            navigator.mediaSession.setActionHandler('play', () => {
              this.handleMediaAction('play')
            })
            navigator.mediaSession.setActionHandler('pause', () => {
              this.handleMediaAction('pause')
            })
            navigator.mediaSession.setActionHandler('nexttrack', () => {
              this.handleMediaAction('next')
            })
            navigator.mediaSession.setActionHandler('previoustrack', () => {
              this.handleMediaAction('previous')
            })
          }
        }
      } catch {}
    }

    if (isTauri()) {
      if (track && trackChanged) {
        call('update_os_metadata', {
          title: track.title || 'Unknown',
          artist: track.artist || 'Unknown',
          album: this.currentRoom?.meta.name || 'Omni Room',
          coverUrl: track.cover_url || null,
        }).catch(() => {})
      }
      if (playChanged || trackChanged) {
        call('update_os_playback_state', { playing: effectivelyPlaying }).catch(() => {})
      }
    }
  }

  handleMediaAction(action: 'play' | 'pause' | 'toggle' | 'next' | 'previous'): boolean {
    if (!this.isInRoom || this.playbackSource !== 'room') return false
    if (this.autoplayBlocked && (action === 'play' || action === 'toggle')) {
      void this.unlockRoomAudio()
      return true
    }
    if (this.canControlPlayback) {
      switch (action) {
        case 'play':
          if (this.localRoomAudioMuted) this.setRoomAudioMuted(false)
          if (!this.isPlaying) void this.play()
          return true
        case 'pause':
          if (this.isPlaying) void this.pause()
          return true
        case 'toggle':
          if (this.localRoomAudioMuted && this.isPlaying) {
            this.setRoomAudioMuted(false)
          } else if (this.isPlaying) {
            void this.pause()
          } else {
            void this.play()
          }
          return true
        case 'next':
          void this.skip()
          return true
        case 'previous':
          void this.previous()
          return true
      }
    } else {
      switch (action) {
        case 'play':
          if (this.localRoomAudioMuted) this.setRoomAudioMuted(false)
          return true
        case 'pause':
          if (!this.localRoomAudioMuted) this.setRoomAudioMuted(true)
          return true
        case 'toggle':
          this.toggleLocalMute()
          return true
        case 'next':
        case 'previous':
          return true
      }
    }
    return false
  }

  /**
   * Switch active local playback & PlayerBar source between the joined Room
   * (`'room'`) and local Personal library/queue (`'personal'`) without leaving
   * the Room or disrupting playback for other room members.
   */
  selectPlaybackSource(source: 'room' | 'personal') {
    if (!this.isInRoom || !this.currentRoom) {
      this.playbackSource = 'personal'
      return
    }
    if (source === 'personal') {
      this.playbackSource = 'personal'
      this.localRoomAudioMuted = true
      this.lastAudioError = null
      setRoomSyncActive(false)
      setRoomMembershipFlag(true)
      this.lastOsTrackId = null
      this.lastOsPlaying = null
      // Keep the Room channel/element warm in memory so switching back to Room is instant
      this.audioEngine.suspend()
      ;(audioState as any).restorePersonalContext?.({ autoResume: true })
      return
    }

    // Switching Personal -> Room: suspend personal playback (preserving track + timestamp)
    try {
      if (typeof (audioState as any).suspendForRoom === 'function') {
        ;(audioState as any).suspendForRoom()
      } else if (audioState.isPlaying && typeof (audioState as any).togglePlay === 'function') {
        ;(audioState as any).togglePlay()
      } else {
        audioState.stop()
      }
    } catch (e) {
      console.warn('[room-sync] error suspending personal audio on switch to room:', e)
    }

    this.playbackSource = 'room'
    this.localRoomAudioMuted = false
    setRoomSyncActive(true)
    setRoomMembershipFlag(true)
    this.lastOsTrackId = null
    this.lastOsPlaying = null

    const pb = this.currentRoom.playback
    if (pb) {
      const elapsed =
        pb.is_playing && this.lastRoomTickAt > 0
          ? Math.min(2.0, Math.max(0, (Date.now() - this.lastRoomTickAt) / 1000))
          : 0
      const targetPos = pb.position_seconds + elapsed
      this.localCurrentTime = targetPos
      const shouldSyncVolume = !!this.currentRoom.meta.sync_volume
      const effectiveVolume = shouldSyncVolume ? pb.volume : this.localHeadphoneVolume
      void this.audioEngine.syncPlayback(
        pb.track,
        targetPos,
        pb.is_playing,
        effectiveVolume,
        (id) => this.resolveFilePath(id, pb.track),
      )
      this.syncOsRoomMetadata(pb.track, pb.is_playing)
    }
  }

  async cycleRepeatMode(): Promise<{ ok: boolean }> {
    const cur = this.repeatMode
    const next: RoomRepeatMode = cur === 'off' ? 'all' : cur === 'all' ? 'one' : 'off'
    return this.setRepeatMode(next)
  }

  async handlePersonalPlaybackStarted() {
    if (!this.isInRoom) return
    this.playbackSource = 'personal'
    this.localRoomAudioMuted = true
    setRoomSyncActive(false)
    setRoomMembershipFlag(true)
    this.lastOsTrackId = null
    this.lastOsPlaying = null
    this.audioEngine.suspend()
    const memberCount = Object.keys(this.currentRoom?.members ?? {}).length
    if (this.canControlPlayback && memberCount <= 1) {
      await this.pause().catch((e) => console.warn('[room-sync] pause failed on personal play:', e))
    }
  }

  /**
   * Build a full shareable invite URL that opens Omni Music directly into `roomId`.
   * Automatically embeds the Café `guestToken` ONLY when Guest Access is enabled
   * on the server so invited patrons never hit a token wall, while never exposing
   * the master write token.
   */
  async buildShareUrl(roomId?: string): Promise<string> {
    const targetId = (roomId || this.currentRoom?.meta.id || '').trim()
    if (!targetId) return ''

    let info: {
      baseUrl?: string
      port?: number
      lan?: boolean
      lanIp?: string | null
      guestEnabled?: boolean
      guestToken?: string | null
    } | null = null
    try {
      info = await call('get_room_share_info')
    } catch {}

    let baseOrigin = info?.baseUrl || 'http://127.0.0.1:37711'
    if (
      !isTauri() &&
      typeof window !== 'undefined' &&
      window.location?.origin &&
      /^https?:/i.test(window.location.origin)
    ) {
      const host = window.location.hostname
      const isLoopback = host === '127.0.0.1' || host === 'localhost' || host === '::1'
      if (isLoopback && info?.lan && info?.lanIp && info?.baseUrl) {
        baseOrigin = info.baseUrl
      } else {
        baseOrigin = window.location.origin
      }
    }

    const url = new URL('/', baseOrigin)
    if (info?.guestEnabled && info?.guestToken) {
      url.searchParams.set('token', info.guestToken)
    }
    url.searchParams.set('room', targetId)
    return url.toString()
  }

  setRoomAudioMuted(muted: boolean) {
    if (muted) {
      this.localRoomAudioMuted = true
      this.lastAudioError = null
      setRoomSyncActive(false)
      if (this.isInRoom) {
        setRoomMembershipFlag(true)
      }
      this.audioEngine.suspend()
      this.syncOsRoomMetadata(this.currentRoom?.playback.track ?? null, false)
      return
    }
    try {
      if (typeof (audioState as any).suspendForRoom === 'function') {
        ;(audioState as any).suspendForRoom()
      } else if (audioState.isPlaying && typeof (audioState as any).togglePlay === 'function') {
        ;(audioState as any).togglePlay()
      } else {
        audioState.stop()
      }
    } catch (e) {
      console.warn('[room-sync] error pausing personal audio on room unmute:', e)
    }
    this.playbackSource = 'room'
    this.localRoomAudioMuted = false
    if (this.isInRoom && this.currentRoom) {
      setRoomSyncActive(true)
      setRoomMembershipFlag(true)
      const pb = this.currentRoom.playback
      if (pb) {
        const elapsed =
          pb.is_playing && this.lastRoomTickAt > 0
            ? Math.min(2.0, Math.max(0, (Date.now() - this.lastRoomTickAt) / 1000))
            : 0
        const targetPos = pb.position_seconds + elapsed
        this.localCurrentTime = targetPos
        const shouldSyncVolume = !!this.currentRoom.meta.sync_volume
        const effectiveVolume = shouldSyncVolume ? pb.volume : this.localHeadphoneVolume
        void this.audioEngine.syncPlayback(
          pb.track,
          targetPos,
          pb.is_playing,
          effectiveVolume,
          (id) => this.resolveFilePath(id, pb.track),
        )
        this.syncOsRoomMetadata(pb.track, pb.is_playing)
      }
    }
  }

  toggleLocalMute() {
    this.setRoomAudioMuted(!this.localRoomAudioMuted)
  }

  setupSseListeners() {
    if (this.unlisteners.length > 0) return
    // 1. room-state: updates track, position, playing state, volume, queue with drift correction
    subscribe<RoomPlayback & { room_id: string }>('room-state', async (e) => {
      if (!this.currentRoom || this.currentRoom.meta.id !== e.payload.room_id) return
      const p = e.payload
      const prevTrackId = this.currentRoom.playback?.track?.id ?? null
      const nextTrackId = p.track?.id ?? null
      if (prevTrackId !== nextTrackId) {
        this.lastAudioError = null
      }
      this.currentRoom.playback = {
        track: p.track,
        current_track_note: p.track?.note ?? p.current_track_note ?? null,
        current_track_requester_name:
          p.track?.requester_name ?? p.current_track_requester_name ?? null,
        position_seconds: p.position_seconds,
        is_playing: p.is_playing,
        volume: p.volume,
        queue: p.queue ?? this.currentRoom.playback.queue,
        history: p.history ?? this.currentRoom.playback.history,
      }
      this.lastRoomTickAt = Date.now()
      const hasLiveLocalTicks =
        this.playbackSource === 'room' &&
        !this.localRoomAudioMuted &&
        this.audioEngine.isPlayingLocally() &&
        Date.now() - this.lastLocalPosTickAt <= 2500
      if (
        !hasLiveLocalTicks ||
        Math.abs(this.localCurrentTime - p.position_seconds) > DRIFT_TOLERANCE_SECONDS
      ) {
        this.localCurrentTime = p.position_seconds
      }

      // Mutual exclusion: if room source is inactive, room audio is muted, or personal audio is playing locally, do not start room audio
      if (this.playbackSource !== 'room' || this.localRoomAudioMuted) {
        return
      }
      if (audioState.isPlaying) {
        if (!(audioState as any).isMirroring) {
          return
        }
      }

      const shouldSyncVolume = !!this.currentRoom.meta.sync_volume
      const effectiveVolume = shouldSyncVolume ? p.volume : this.localHeadphoneVolume

      await this.audioEngine.syncPlayback(
        p.track,
        p.position_seconds,
        p.is_playing,
        effectiveVolume,
        (id) => this.resolveFilePath(id, p.track),
      )
      this.syncOsRoomMetadata(p.track, p.is_playing)

      // Pre-fetch next track to reduce transition latency
      const nextEntry = p.queue?.[0]
      if (nextEntry && nextEntry.id !== p.track?.id) {
        void this.resolveFilePath(nextEntry.id, nextEntry).then((resolved) => {
          if (!isTauri()) return
          const nextVid =
            nextEntry.video_id || (resolved?.startsWith('yt:') ? resolved.slice(3) : '')
          if (nextVid && nextVid !== this.lastPrefetchedNextVideoId) {
            this.lastPrefetchedNextVideoId = nextVid
            Promise.resolve(call('prefetch_stream', { videoId: nextVid })).catch(() => {})
          }
        })
      }
    }).then((u) => this.unlisteners.push(u))

    // 2. room-member-joined: member added or role changed
    subscribe<{ room_id: string; device_id: string; device_name: string; role: RoomRole }>('room-member-joined', (e) => {
      if (!this.currentRoom || this.currentRoom.meta.id !== e.payload.room_id) return
      const { device_id, device_name, role } = e.payload
      const existing = this.currentRoom.members[device_id]
      this.currentRoom.members[device_id] = {
        device_id,
        device_name,
        role,
        joined_at: existing?.joined_at ?? (Date.now() / 1000),
        last_seen_at: Date.now() / 1000,
      }
      if (device_id === this.effectiveDeviceId() || device_id === deviceId()) {
        this.myRole = role
      }
    }).then((u) => this.unlisteners.push(u))

    // 3. room-member-left: member left or was kicked
    subscribe<{ room_id: string; device_id: string }>('room-member-left', (e) => {
      if (!this.currentRoom || this.currentRoom.meta.id !== e.payload.room_id) return
      const { device_id } = e.payload
      if (device_id === this.effectiveDeviceId() || device_id === deviceId()) {
        if (this.pendingJoinRoomId && this.pendingJoinRoomId !== e.payload.room_id) {
          this.currentRoom = null
          return
        }
        this.cleanupRoomLocal()
      } else {
        delete this.currentRoom.members[device_id]
      }
    }).then((u) => this.unlisteners.push(u))

    // 4. room-queue-changed: queue update
    subscribe<{ room_id: string; queue: QueueEntry[] }>('room-queue-changed', (e) => {
      if (!this.currentRoom || this.currentRoom.meta.id !== e.payload.room_id) return
      this.currentRoom.playback.queue = e.payload.queue
    }).then((u) => this.unlisteners.push(u))

    // 5. room-deleted: room removed by owner, verified admin dissolution, or idle eviction
    subscribe<{ room_id: string; dissolved_by_admin?: boolean; reason?: string }>('room-deleted', (e) => {
      if (
        this.currentRoom?.meta.id === e.payload.room_id ||
        this.pendingJoinRoomId === e.payload.room_id
      ) {
        const wasDissolvedByAdmin = Boolean(e.payload.dissolved_by_admin)
        const reason = e.payload.reason || i18n.t('rooms.inappropriate_content')
        this.cleanupRoomLocal()
        if (wasDissolvedByAdmin) {
          toasts.error(i18n.t('rooms.dissolved_by_admin_toast', { reason }))
        }
      }
    }).then((u) => this.unlisteners.push(u))

    // 5b. room-reports-changed: moderation reports updated on active room
    subscribe<{ room_id: string; report_count: number; reports: RoomReportEntry[] }>(
      'room-reports-changed',
      (e) => {
        if (!this.currentRoom || this.currentRoom.meta.id !== e.payload.room_id) return
        this.currentRoom.reports = e.payload.reports ?? []
        this.currentRoom.meta.report_count =
          e.payload.report_count ?? (e.payload.reports?.length ?? 0)
        this.currentRoom.meta.reports = e.payload.reports ?? []
      },
    ).then((u) => this.unlisteners.push(u))

    // 6. agent-room-action: AI agent room_manage / sync.clientRoomAction joined/left/switched source for this device
    subscribe<{
      action: 'join' | 'sync_joined' | 'leave' | 'sync_left' | 'switch_source' | string
      room_id?: string
      roomId?: string
      auto_play?: boolean
      autoPlay?: boolean
      playback_source?: 'room' | 'personal' | string
      playbackSource?: 'room' | 'personal' | string
      password?: string | null
      admin_bypass?: boolean
      adminBypass?: boolean
      target_device_id?: string | null
      targetDeviceId?: string | null
    }>('agent-room-action', (e) => {
      void this.handleAgentRoomAction(e.payload)
    }).then((u) => this.unlisteners.push(u))

    // 7. room-requests-changed: song requests queue updated
    subscribe<{ room_id: string; requests: RoomRequestEntry[] }>('room-requests-changed', (e) => {
      if (!this.currentRoom || this.currentRoom.meta.id !== e.payload.room_id) return
      this.currentRoom.requests = e.payload.requests
    }).then((u) => this.unlisteners.push(u))

    // 8. room-owner-changed: ownership transferred or auto-succession triggered
    subscribe<{
      room_id: string
      new_owner_device_id: string
      new_owner_name: string
      reason: string
    }>('room-owner-changed', (e) => {
      if (!this.currentRoom || this.currentRoom.meta.id !== e.payload.room_id) return
      const { new_owner_device_id, new_owner_name } = e.payload
      this.currentRoom.meta.owner_device_id = new_owner_device_id
      this.currentRoom.meta.owner_name = new_owner_name
      if (this.currentRoom.members[new_owner_device_id]) {
        this.currentRoom.members[new_owner_device_id].role = 'owner'
      }
      if (new_owner_device_id === this.effectiveDeviceId() || new_owner_device_id === deviceId()) {
        this.myRole = 'owner'
      } else if (this.myRole === 'owner') {
        this.myRole = 'dj'
      }
    }).then((u) => this.unlisteners.push(u))

    // 9. room-meta-changed: metadata updated (name, description, is_pinned, repeat_mode, sync_volume, request_policy, etc.)
    subscribe<{ room_id: string; meta: RoomMeta }>('room-meta-changed', (e) => {
      if (e.payload?.room_id && e.payload?.meta && Array.isArray(this.rooms)) {
        this.rooms = this.rooms.map((r) => (r.id === e.payload.room_id ? { ...r, ...e.payload.meta } : r))
      }
      if (!this.currentRoom || this.currentRoom.meta.id !== e.payload.room_id) return
      this.currentRoom.meta = e.payload.meta
      if (this.playbackSource === 'room' && !this.localRoomAudioMuted && !isPersonalAudioPlayingLocally()) {
        if (e.payload.meta.sync_volume) {
          this.audioEngine.setVolume(this.currentRoom.playback.volume)
        } else {
          this.audioEngine.setVolume(this.localHeadphoneVolume)
        }
        this.syncOsRoomMetadata(this.currentRoom.playback.track, this.currentRoom.playback.is_playing)
      }
    }).then((u) => this.unlisteners.push(u))

    // 10. sse-resync: reconcile room state and request queue after SSE reconnect or lagged frame
    subscribe('sse-resync', () => {
      this.scheduleRoomResync()
    }).then((u) => this.unlisteners.push(u))

    // 11. library-updated: invalidate cached track file map when new tracks arrive
    subscribe('library-updated', () => {
      this.tracksFetchedOnce = false
    }).then((u) => this.unlisteners.push(u))
  }

  async handleAgentRoomAction(payload: {
    action: string
    room_id?: string
    roomId?: string
    auto_play?: boolean
    autoPlay?: boolean
    playback_source?: 'room' | 'personal' | string
    playbackSource?: 'room' | 'personal' | string
    password?: string | null
    admin_bypass?: boolean
    adminBypass?: boolean
    target_device_id?: string | null
    targetDeviceId?: string | null
  }) {
    if (!payload) return
    const target = payload.target_device_id || payload.targetDeviceId || ''
    const localId = deviceId()
    const isForThisDevice = target === localId || (isTauri() && target === 'desktop')
    if (!isForThisDevice) return

    const roomId = payload.room_id || payload.roomId
    const autoPlay = Boolean(payload.auto_play ?? payload.autoPlay)
    const adminBypass = payload.admin_bypass ?? payload.adminBypass

    if (payload.action === 'join' || payload.action === 'sync_joined') {
      if (!roomId) return
      const gen = ++this.roomActionGen
      this.pendingJoinRoomId = roomId
      this.isConnecting = true
      this.lastError = null
      try {
        try {
          if (typeof (audioState as any).suspendForRoom === 'function') {
            ;(audioState as any).suspendForRoom()
          } else {
            audioState.stop()
          }
        } catch (err) {
          console.warn('Error suspending personal audio playback:', err)
        }
        this.playbackSource = 'room'
        this.localRoomAudioMuted = false
        setRoomSyncActive(true)
        setRoomMembershipFlag(true)

        const room = await this.getRoom(roomId)
        if (gen !== this.roomActionGen) return
        if (!room || !room.meta) {
          throw new Error('Room not found')
        }
        const alreadyMember = Boolean(
          room.members?.[localId] ||
            (isTauri() && target === 'desktop' && room.members?.['desktop']),
        )
        if (!alreadyMember) {
          await this.joinRoom(
            roomId,
            payload.password ?? undefined,
            undefined,
            adminBypass ? true : undefined,
          )
          if (this.currentRoom?.meta.id !== roomId) return
          if (typeof window !== 'undefined') {
            window.dispatchEvent(
              new CustomEvent('omni-navigate-rooms', { detail: { room_id: roomId } }),
            )
          }
          if (
            autoPlay &&
            !this.currentRoom.playback?.is_playing &&
            this.canControlPlayback &&
            (this.currentRoom.playback?.track || (this.currentRoom.playback?.queue?.length ?? 0) > 0)
          ) {
            await this.play(roomId)
          }
          return
        }
        const resolvedSelfId = room.members?.[localId]
          ? localId
          : isTauri() &&
              target === 'desktop' &&
              (room.members?.['desktop'] || room.meta.owner_device_id === 'desktop')
            ? 'desktop'
            : localId
        this.activeMemberDeviceId = resolvedSelfId
        if (!this.getMemberToken(roomId)) {
          const chatSid = safeLocalGet('omni_chat_session_id')
          if (chatSid) {
            try {
              const claim: any = await call('room_heartbeat', {
                roomId,
                room_id: roomId,
                deviceId: resolvedSelfId,
                device_id: resolvedSelfId,
                agentSessionId: chatSid,
                agent_session_id: chatSid,
              })
              if (claim?.member_token) {
                this.setMemberToken(roomId, claim.member_token)
              }
              if (claim?.creator_token) {
                this.setCreatorToken(roomId, claim.creator_token)
              }
            } catch {}
          }
        }
        this.currentRoom = room
        this.pendingJoinRoomId = null

        const memberEntry = room.members?.[resolvedSelfId]
        if (memberEntry?.role) {
          this.myRole = memberEntry.role
        } else if (room.meta.owner_device_id === resolvedSelfId) {
          this.myRole = 'owner'
        } else {
          this.myRole = 'listener'
        }
        this.localCurrentTime = room.playback?.position_seconds ?? 0

        if (room.playback) {
          const shouldSyncVolume = !!room.meta.sync_volume
          const effectiveVolume = shouldSyncVolume ? room.playback.volume : this.localHeadphoneVolume
          await this.audioEngine.syncPlayback(
            room.playback.track,
            room.playback.position_seconds,
            room.playback.is_playing,
            effectiveVolume,
            (id) => this.resolveFilePath(id, room.playback.track),
          )
          if (gen !== this.roomActionGen) {
            this.audioEngine.stop()
            return
          }
        }

        this.startHeartbeat(roomId)

        if (typeof window !== 'undefined') {
          window.dispatchEvent(
            new CustomEvent('omni-navigate-rooms', { detail: { room_id: roomId } }),
          )
        }

        if (
          autoPlay &&
          !this.currentRoom.playback?.is_playing &&
          this.canControlPlayback &&
          (this.currentRoom.playback?.track || (this.currentRoom.playback?.queue?.length ?? 0) > 0)
        ) {
          await this.play(roomId)
        }
      } catch (err: any) {
        if (gen !== this.roomActionGen) return
        this.pendingJoinRoomId = null
        if (!this.currentRoom) {
          setRoomSyncActive(false)
          setRoomMembershipFlag(false)
        }
        this.lastError = String(err?.message || err)
      } finally {
        if (gen === this.roomActionGen) {
          this.isConnecting = false
        }
      }
    } else if (payload.action === 'leave') {
      if (
        !roomId ||
        this.currentRoom?.meta.id === roomId ||
        this.pendingJoinRoomId === roomId
      ) {
        await this.leaveRoom(roomId)
      }
    } else if (payload.action === 'sync_left') {
      if (
        !roomId ||
        this.currentRoom?.meta.id === roomId ||
        this.pendingJoinRoomId === roomId ||
        (!this.currentRoom && !this.pendingJoinRoomId)
      ) {
        this.cleanupRoomLocal()
      }
    } else if (payload.action === 'switch_source') {
      const source = payload.playback_source || payload.playbackSource
      if (source === 'room' || source === 'personal') {
        this.selectPlaybackSource(source)
      }
    }
  }

  cleanupRoomLocal() {
    const wasMuted = this.localRoomAudioMuted || this.playbackSource === 'personal'
    const hadRoom = this.currentRoom !== null || this.pendingJoinRoomId !== null
    this.stopHeartbeat()
    this.disarmGestureAudioUnlock()
    this.autoplayBlocked = false
    this.lastAudioError = null
    this.lastAudioErrorKey = ''
    this.lastAudioErrorToastAt = 0
    this.roomActionGen++
    this.pendingJoinRoomId = null
    this.activeMemberDeviceId = null
    this.isConnecting = false
    this.currentRoom = null
    this.myRole = 'listener'
    this.localCurrentTime = 0
    this.lastLocalPosTickAt = 0
    this.lastRoomTickAt = 0
    this.lastOsTrackId = null
    this.lastOsPlaying = null
    this.lastPrefetchedNextVideoId = null
    this.lastJoinPasswordByRoom.clear()
    this.localHeadphoneVolume = 100
    this.localRoomAudioMuted = false
    this.playbackSource = 'room'
    if (!wasMuted) {
      this.audioEngine.stop()
      ;(audioState as any).restorePersonalContext?.()
    } else {
      this.audioEngine.detachForPersonalPlayback()
    }
    setRoomSyncActive(false)
    setRoomMembershipFlag(false)
    if (hadRoom) {
      try {
        void optionalExport<() => Promise<unknown>>(deviceSyncMod, 'fetchSnapshot')?.()
      } catch {}
      if (typeof window !== 'undefined' && typeof window.dispatchEvent === 'function') {
        window.dispatchEvent(new CustomEvent('omni-refresh-playback-snapshot'))
      }
    }
  }

  async resolveFilePath(
    id: string,
    track?: { file_path?: string; video_id?: string } | null,
  ): Promise<string | null> {
    if (track?.file_path) {
      this.trackPathCache.set(id, track.file_path)
      return track.file_path
    }
    if (track?.video_id) {
      const ytPath = `yt:${track.video_id}`
      this.trackPathCache.set(id, ytPath)
      return ytPath
    }
    if (this.trackPathCache.has(id)) {
      return this.trackPathCache.get(id)!
    }

    const memTracks = (audioState as any)?.tracks
    if (Array.isArray(memTracks) && memTracks.length > 0) {
      for (const t of memTracks) {
        const resolvedPath = t?.file_path || (t?.video_id ? `yt:${t.video_id}` : '')
        if (t?.id && resolvedPath) {
          this.trackPathCache.set(t.id, resolvedPath)
        }
      }
      if (this.trackPathCache.has(id)) {
        return this.trackPathCache.get(id)!
      }
    }

    if (!this.tracksFetchedOnce) {
      if (!this.inflightTracksFetch) {
        this.inflightTracksFetch = (async () => {
          try {
            const tracks = await call<Array<{ id: string; file_path?: string; video_id?: string }>>('get_tracks')
            if (Array.isArray(tracks)) {
              for (const t of tracks) {
                const resolvedPath = t.file_path || (t.video_id ? `yt:${t.video_id}` : '')
                if (t.id && resolvedPath) {
                  this.trackPathCache.set(t.id, resolvedPath)
                }
              }
              this.tracksFetchedOnce = true
            }
          } catch {
            // Leave tracksFetchedOnce = false so transient network error can retry
          } finally {
            this.inflightTracksFetch = null
          }
        })()
      }
      await this.inflightTracksFetch
    }

    return this.trackPathCache.get(id) ?? null
  }

  // ── 20 Room Commands ───────────────────────────────────────────────────

  // 1. room_create
  async createRoom(params: CreateRoomParams): Promise<RoomData> {
    const maxMembers = params.maxMembers ?? params.max_members ?? 0
    const playbackMode = params.playbackMode ?? params.playback_mode ?? 'sync'
    const coverUrl = params.coverUrl ?? params.cover_url
    const requestPolicy = params.requestPolicy ?? params.request_policy ?? 'approval'
    const isPinned = params.isPinned ?? params.is_pinned ?? false
    const syncVolume = params.syncVolume ?? params.sync_volume ?? false
    const autoPlayQueue = params.autoPlayQueue ?? params.auto_play_queue ?? false
    const repeatMode = params.repeatMode ?? params.repeat_mode ?? 'off'
    const selfId = deviceId()
    const res = await call<any>('room_create', {
      name: params.name,
      description: params.description,
      visibility: params.visibility ?? 'public',
      password: params.password,
      maxMembers,
      max_members: maxMembers,
      playbackMode,
      playback_mode: playbackMode,
      requestPolicy,
      request_policy: requestPolicy,
      isPinned,
      is_pinned: isPinned,
      syncVolume,
      sync_volume: syncVolume,
      autoPlayQueue,
      auto_play_queue: autoPlayQueue,
      repeatMode,
      repeat_mode: repeatMode,
      ownerDeviceId: selfId,
      owner_device_id: selfId,
      ownerName: deviceName(),
      owner_name: deviceName(),
      coverUrl,
      cover_url: coverUrl,
    })
    const roomData: RoomData = res?.room || res
    if (res?.member_token && roomData?.meta?.id) {
      this.setMemberToken(roomData.meta.id, res.member_token)
    }
    if (res?.creator_token && roomData?.meta?.id) {
      this.setCreatorToken(roomData.meta.id, res.creator_token)
    }
    return roomData
  }

  /**
   * Hydrate the newly created room directly into `currentRoom` as owner without
   * issuing a redundant `room_join` RPC (which would churn `member_token`).
   */
  async enterCreatedRoom(created: RoomData): Promise<RoomData> {
    const roomId = created?.meta?.id
    if (!roomId) throw new Error('Invalid room metadata')
    const gen = ++this.roomActionGen
    this.pendingJoinRoomId = roomId
    this.isConnecting = true
    this.lastError = null
    try {
      this.suspendPersonalAudioForRoom()
      this.playbackSource = 'room'
      this.localRoomAudioMuted = false
      setRoomSyncActive(true)
      setRoomMembershipFlag(true)

      const hydrated: RoomData =
        created.members && created.playback ? created : await this.getRoom(roomId)
      if (gen !== this.roomActionGen) return hydrated

      const selfId = deviceId()
      this.activeMemberDeviceId = selfId
      this.currentRoom = hydrated
      this.pendingJoinRoomId = null
      this.myRole = 'owner'
      this.localCurrentTime = hydrated.playback?.position_seconds ?? 0
      this.startHeartbeat(roomId)

      if (hydrated.playback) {
        const shouldSyncVolume = !!hydrated.meta.sync_volume
        const effectiveVolume = shouldSyncVolume
          ? hydrated.playback.volume
          : this.localHeadphoneVolume
        await this.audioEngine.syncPlayback(
          hydrated.playback.track,
          hydrated.playback.position_seconds,
          hydrated.playback.is_playing,
          effectiveVolume,
          (id) => this.resolveFilePath(id, hydrated.playback.track),
        )
        if (gen !== this.roomActionGen) {
          this.audioEngine.stop()
          return hydrated
        }
      }
      return hydrated
    } catch (err: any) {
      if (gen === this.roomActionGen) {
        this.pendingJoinRoomId = null
        if (!this.currentRoom) {
          setRoomSyncActive(false)
          setRoomMembershipFlag(false)
        }
        this.lastError = String(err?.message || err)
      }
      throw err
    } finally {
      if (gen === this.roomActionGen) {
        this.isConnecting = false
      }
    }
  }

  // 2. room_update
  async updateRoom(roomId: string, params: UpdateRoomParams): Promise<RoomMeta> {
    const maxMembers = params.maxMembers ?? params.max_members
    const playbackMode = params.playbackMode ?? params.playback_mode
    const coverUrl = params.coverUrl ?? params.cover_url
    const requestPolicy = params.requestPolicy ?? params.request_policy
    const isPinned = params.isPinned ?? params.is_pinned
    const syncVolume = params.syncVolume ?? params.sync_volume
    const autoPlayQueue = params.autoPlayQueue ?? params.auto_play_queue
    const repeatMode = params.repeatMode ?? params.repeat_mode
    const selfId = this.effectiveDeviceId()
    const memberToken = this.getMemberToken(roomId)
    const updatedMeta = await call<RoomMeta>('room_update', {
      roomId,
      room_id: roomId,
      name: params.name,
      description: params.description,
      visibility: params.visibility,
      password: params.password,
      maxMembers,
      max_members: maxMembers,
      playbackMode,
      playback_mode: playbackMode,
      requestPolicy,
      request_policy: requestPolicy,
      isPinned,
      is_pinned: isPinned,
      syncVolume,
      sync_volume: syncVolume,
      autoPlayQueue,
      auto_play_queue: autoPlayQueue,
      repeatMode,
      repeat_mode: repeatMode,
      coverUrl,
      cover_url: coverUrl,
      deviceId: selfId,
      device_id: selfId,
      memberToken,
      member_token: memberToken,
    })
    if (updatedMeta) {
      if (Array.isArray(this.rooms)) {
        this.rooms = this.rooms.map((r) => (r.id === roomId ? { ...r, ...updatedMeta } : r))
      }
      if (this.currentRoom?.meta.id === roomId) {
        this.currentRoom.meta = updatedMeta
        if (this.playbackSource === 'room' && !this.localRoomAudioMuted) {
          this.syncOsRoomMetadata(this.currentRoom.playback.track, this.currentRoom.playback.is_playing)
        }
      }
    }
    return updatedMeta
  }

  // 3. room_delete
  async deleteRoom(roomId: string, reason?: string): Promise<{ ok: boolean }> {
    const selfId = this.effectiveDeviceId()
    const memberToken = this.getMemberToken(roomId)
    const adminBypass = isTauri() || (authState.canWrite && !safeIsGuestMode())
    const res = await call<{ ok: boolean }>('room_delete', {
      roomId,
      room_id: roomId,
      deviceId: selfId,
      device_id: selfId,
      memberToken,
      member_token: memberToken,
      reason: reason || undefined,
      adminBypass,
      admin_bypass: adminBypass,
    })
    if (this.currentRoom?.meta.id === roomId || this.pendingJoinRoomId === roomId) {
      this.cleanupRoomLocal()
    }
    return res
  }

  // 3b. room_report
  async reportRoom(roomId: string, reason: string): Promise<{ ok: boolean; report_count?: number }> {
    const selfId = this.effectiveDeviceId()
    const memberToken = this.getMemberToken(roomId) ?? undefined
    return call('room_report', {
      roomId,
      room_id: roomId,
      reason,
      deviceId: selfId,
      device_id: selfId,
      reporterName: deviceName(),
      reporter_name: deviceName(),
      memberToken,
      member_token: memberToken,
    })
  }

  // 4. room_list
  async listRooms(): Promise<RoomMeta[]> {
    const selfId = this.effectiveDeviceId()
    const res = await call<RoomMeta[]>('room_list', {
      deviceId: selfId,
      device_id: selfId,
    })
    if (Array.isArray(res)) {
      this.rooms = res
    }
    return res
  }

  // 5. room_get
  async getRoom(roomId: string): Promise<RoomData> {
    return call<RoomData>('room_get', {
      roomId,
      room_id: roomId,
    })
  }

  // 6. room_join
  async joinRoom(
    roomId: string,
    password?: string,
    deviceNameParam?: string,
    adminBypassParam?: boolean,
  ): Promise<{ role: RoomRole; room: RoomData }> {
    const gen = ++this.roomActionGen
    this.pendingJoinRoomId = roomId
    this.isConnecting = true
    this.lastError = null
    try {
      // Mutual exclusion: suspend personal audio before joining so switching back keeps context
      this.suspendPersonalAudioForRoom()

      // Silence device sync snapshot publishing
      this.playbackSource = 'room'
      this.localRoomAudioMuted = false
      setRoomSyncActive(true)
      setRoomMembershipFlag(true)

      const selfId = deviceId()
      const creatorToken = this.getCreatorToken(roomId)
      const adminBypass =
        adminBypassParam ?? (isTauri() || (authState.canWrite && !safeIsGuestMode()))
      const res = await call<{ role: RoomRole; room: RoomData; member_token?: string }>('room_join', {
        roomId,
        room_id: roomId,
        password: password || undefined,
        deviceName: deviceNameParam || deviceName(),
        device_name: deviceNameParam || deviceName(),
        deviceId: selfId,
        device_id: selfId,
        creatorToken,
        creator_token: creatorToken,
        adminBypass,
        admin_bypass: adminBypass,
      })

      if (gen !== this.roomActionGen) {
        return res
      }

      if (res.member_token) {
        this.setMemberToken(res.room.meta.id, res.member_token)
      }
      if (password && password.trim()) {
        this.lastJoinPasswordByRoom.set(res.room.meta.id, password)
      }

      // Mutations do not execute cross-branch @join fields; if the room has an
      // active trackId without a hydrated track object, resolve it via room_get.
      if (
        res.room?.playback &&
        !res.room.playback.track &&
        ((res.room.playback as any).trackId || (res.room.playback as any).track_id)
      ) {
        const hydrated = await this.getRoom(roomId).catch(() => null)
        if (gen !== this.roomActionGen) {
          return res
        }
        if (hydrated?.playback?.track) {
          res.room = hydrated
        }
      }

      this.activeMemberDeviceId = selfId
      this.currentRoom = res.room
      this.pendingJoinRoomId = null
      this.myRole = res.role
      this.startHeartbeat(res.room.meta.id)

      if (res.room.playback) {
        this.lastRoomTickAt = Date.now()
        this.localCurrentTime = res.room.playback.position_seconds
        const shouldSyncVolume = !!res.room.meta.sync_volume
        const effectiveVolume = shouldSyncVolume ? res.room.playback.volume : this.localHeadphoneVolume
        const syncStart = Date.now()
        await this.audioEngine.syncPlayback(
          res.room.playback.track,
          res.room.playback.position_seconds,
          res.room.playback.is_playing,
          effectiveVolume,
          (id) => this.resolveFilePath(id, res.room.playback.track),
        )
        if (gen !== this.roomActionGen) {
          this.audioEngine.stop()
          return res
        }
        if (res.room.playback.is_playing && Date.now() - syncStart > 500) {
          const updated = await this.getRoom(roomId).catch(() => null)
          if (
            gen === this.roomActionGen &&
            updated &&
            this.currentRoom?.meta.id === roomId &&
            updated.playback.is_playing &&
            updated.playback.track?.id &&
            updated.playback.track.id === res.room.playback.track?.id
          ) {
            this.currentRoom.playback = updated.playback
            const localPos = this.audioEngine.getPosition()
            const joinDriftThreshold = !isTauri() ? 3.5 : DRIFT_TOLERANCE_SECONDS
            if (Math.abs(updated.playback.position_seconds - localPos) > joinDriftThreshold) {
              this.audioEngine.seek(updated.playback.position_seconds)
              this.localCurrentTime = updated.playback.position_seconds
            }
          }
        }
        this.syncOsRoomMetadata(res.room.playback.track, res.room.playback.is_playing)
      }

      return res
    } catch (err: any) {
      if (gen === this.roomActionGen) {
        this.pendingJoinRoomId = null
        if (!this.currentRoom) {
          setRoomSyncActive(false)
          setRoomMembershipFlag(false)
        }
        this.lastError = String(err?.message || err)
      }
      throw err
    } finally {
      if (gen === this.roomActionGen) {
        this.isConnecting = false
      }
    }
  }

  // 7. room_leave
  async leaveRoom(roomId?: string): Promise<{ ok: boolean }> {
    const id = roomId ?? this.currentRoom?.meta.id ?? this.pendingJoinRoomId ?? undefined
    const selfId = this.effectiveDeviceId()
    const memberToken = this.getMemberToken(id)
    this.stopHeartbeat()
    this.roomActionGen++
    this.pendingJoinRoomId = null
    if (id) {
      this.lastJoinPasswordByRoom.delete(id)
    }
    if (!id) {
      this.cleanupRoomLocal()
      return { ok: true }
    }
    try {
      return await call<{ ok: boolean }>('room_leave', {
        roomId: id,
        room_id: id,
        deviceId: selfId,
        device_id: selfId,
        memberToken,
        member_token: memberToken,
      })
    } finally {
      this.cleanupRoomLocal()
    }
  }

  // 8. room_kick: supports kickMember(roomId, targetDeviceId) or kickMember(targetDeviceId)
  async kickMember(arg1: string, arg2?: string): Promise<{ ok: boolean }> {
    const roomId = arg2 !== undefined ? arg1 : this.currentRoom?.meta.id
    const target = arg2 !== undefined ? arg2 : arg1
    const selfId = this.effectiveDeviceId()
    const memberToken = this.getMemberToken(roomId)
    return call('room_kick', {
      roomId,
      room_id: roomId,
      targetDeviceId: target,
      target_device_id: target,
      deviceId: selfId,
      device_id: selfId,
      memberToken,
      member_token: memberToken,
    })
  }

  // 9. room_set_role: supports setRole(roomId, targetDeviceId, role) or setRole(targetDeviceId, role)
  async setRole(arg1: string, arg2: string, arg3?: RoomRole): Promise<{ ok: boolean }> {
    const roomId = arg3 !== undefined ? arg1 : this.currentRoom?.meta.id
    const target = arg3 !== undefined ? arg2 : arg1
    const role = arg3 !== undefined ? arg3 : (arg2 as RoomRole)
    const selfId = this.effectiveDeviceId()
    const memberToken = this.getMemberToken(roomId)
    return call('room_set_role', {
      roomId,
      room_id: roomId,
      targetDeviceId: target,
      target_device_id: target,
      role,
      deviceId: selfId,
      device_id: selfId,
      memberToken,
      member_token: memberToken,
    })
  }

  // 10. room_play
  async play(roomId?: string): Promise<{ ok: boolean }> {
    this.suspendPersonalAudioForRoom()
    this.playbackSource = 'room'
    if (this.localRoomAudioMuted) {
      this.localRoomAudioMuted = false
    }
    setRoomSyncActive(true)
    if (this.isInRoom) {
      setRoomMembershipFlag(true)
    }
    const id = roomId ?? this.currentRoom?.meta.id
    const selfId = this.effectiveDeviceId()
    const memberToken = this.getMemberToken(id)
    return call('room_play', {
      roomId: id,
      room_id: id,
      deviceId: selfId,
      device_id: selfId,
      memberToken,
      member_token: memberToken,
    })
  }

  // 11. room_pause
  async pause(roomId?: string): Promise<{ ok: boolean }> {
    const id = roomId ?? this.currentRoom?.meta.id
    const selfId = this.effectiveDeviceId()
    const memberToken = this.getMemberToken(id)
    return call('room_pause', {
      roomId: id,
      room_id: id,
      deviceId: selfId,
      device_id: selfId,
      memberToken,
      member_token: memberToken,
    })
  }

  // 12. room_skip
  async skip(roomId?: string): Promise<{ ok: boolean }> {
    const id = roomId ?? this.currentRoom?.meta.id
    const selfId = this.effectiveDeviceId()
    const memberToken = this.getMemberToken(id)
    return call('room_skip', {
      roomId: id,
      room_id: id,
      deviceId: selfId,
      device_id: selfId,
      memberToken,
      member_token: memberToken,
    })
  }

  // 13. room_previous
  async previous(roomId?: string): Promise<{ ok: boolean }> {
    const id = roomId ?? this.currentRoom?.meta.id
    const selfId = this.effectiveDeviceId()
    const memberToken = this.getMemberToken(id)
    return call('room_previous', {
      roomId: id,
      room_id: id,
      deviceId: selfId,
      device_id: selfId,
      memberToken,
      member_token: memberToken,
    })
  }

  // 14. room_seek: supports seek(roomId, seconds) or seek(seconds)
  async seek(arg1: string | number, arg2?: number): Promise<{ ok: boolean }> {
    const roomId = typeof arg1 === 'string' ? arg1 : this.currentRoom?.meta.id
    const seconds = typeof arg1 === 'number' ? arg1 : (arg2 ?? 0)
    const selfId = this.effectiveDeviceId()
    const memberToken = this.getMemberToken(roomId)
    return call('room_seek', {
      roomId,
      room_id: roomId,
      seconds,
      deviceId: selfId,
      device_id: selfId,
      memberToken,
      member_token: memberToken,
    })
  }

  // 15. room_set_volume: supports setVolume(roomId, value) or setVolume(value)
  async setVolume(arg1: string | number, arg2?: number): Promise<{ ok: boolean }> {
    const roomId = typeof arg1 === 'string' ? arg1 : this.currentRoom?.meta.id
    const rawValue = typeof arg1 === 'number' ? arg1 : (arg2 ?? 80)
    const value = Math.max(0, Math.min(100, Number.isFinite(rawValue) ? Math.round(rawValue) : 80))
    if (this.currentRoom && this.currentRoom.meta.id === roomId) {
      this.currentRoom.playback.volume = value
      if (
        this.currentRoom.meta.sync_volume &&
        this.playbackSource === 'room' &&
        !this.localRoomAudioMuted &&
        !isPersonalAudioPlayingLocally()
      ) {
        this.audioEngine.setVolume(value)
      }
    }
    const selfId = this.effectiveDeviceId()
    const memberToken = this.getMemberToken(roomId)
    return call('room_set_volume', {
      roomId,
      room_id: roomId,
      value,
      deviceId: selfId,
      device_id: selfId,
      memberToken,
      member_token: memberToken,
    })
  }

  // 16. room_queue_add: supports addToQueue(roomId, trackId) or addToQueue(trackId)
  async addToQueue(arg1: string, arg2?: string): Promise<{ ok: boolean }> {
    const roomId = arg2 !== undefined ? arg1 : this.currentRoom?.meta.id
    const trackId = arg2 !== undefined ? arg2 : arg1
    const selfId = this.effectiveDeviceId()
    const memberToken = this.getMemberToken(roomId)
    return call('room_queue_add', {
      roomId,
      room_id: roomId,
      trackId,
      track_id: trackId,
      deviceId: selfId,
      device_id: selfId,
      memberToken,
      member_token: memberToken,
    })
  }

  // 17. room_queue_remove: supports removeFromQueue(roomId, position) or removeFromQueue(position)
  async removeFromQueue(arg1: string | number, arg2?: number): Promise<{ ok: boolean }> {
    const roomId = typeof arg1 === 'string' ? arg1 : this.currentRoom?.meta.id
    const position = typeof arg1 === 'number' ? arg1 : (arg2 ?? 0)
    const selfId = this.effectiveDeviceId()
    const memberToken = this.getMemberToken(roomId)
    return call('room_queue_remove', {
      roomId,
      room_id: roomId,
      position,
      deviceId: selfId,
      device_id: selfId,
      memberToken,
      member_token: memberToken,
    })
  }

  // 18. room_queue_reorder: supports reorderQueue(roomId, from, to) or reorderQueue(from, to)
  async reorderQueue(arg1: string | number, arg2: number, arg3?: number): Promise<{ ok: boolean }> {
    const roomId = typeof arg1 === 'string' ? arg1 : this.currentRoom?.meta.id
    const from = typeof arg1 === 'number' ? arg1 : arg2
    const to = typeof arg1 === 'number' ? arg2 : (arg3 ?? 0)
    const selfId = this.effectiveDeviceId()
    const memberToken = this.getMemberToken(roomId)
    return call('room_queue_reorder', {
      roomId,
      room_id: roomId,
      from,
      to,
      deviceId: selfId,
      device_id: selfId,
      memberToken,
      member_token: memberToken,
    })
  }

  // 19. room_queue_clear
  async clearQueue(roomId?: string): Promise<{ ok: boolean }> {
    const id = roomId ?? this.currentRoom?.meta.id
    const selfId = this.effectiveDeviceId()
    const memberToken = this.getMemberToken(id)
    return call('room_queue_clear', {
      roomId: id,
      room_id: id,
      deviceId: selfId,
      device_id: selfId,
      memberToken,
      member_token: memberToken,
    })
  }

  // 20. room_queue_add_playlist: supports addPlaylistToQueue(roomId, playlistId) or addPlaylistToQueue(playlistId)
  async addPlaylistToQueue(arg1: string, arg2?: string): Promise<{ ok: boolean }> {
    const roomId = arg2 !== undefined ? arg1 : this.currentRoom?.meta.id
    const playlistId = arg2 !== undefined ? arg2 : arg1
    const selfId = this.effectiveDeviceId()
    const memberToken = this.getMemberToken(roomId)
    return call('room_queue_add_playlist', {
      roomId,
      room_id: roomId,
      playlistId,
      playlist_id: playlistId,
      deviceId: selfId,
      device_id: selfId,
      memberToken,
      member_token: memberToken,
    })
  }

  // ── Room v2 Commands ───────────────────────────────────────────────────

  async requestSong(trackId: string, note?: string): Promise<{ ok: boolean }> {
    const roomId = this.currentRoom?.meta.id
    const selfId = this.effectiveDeviceId()
    const memberToken = this.getMemberToken(roomId)
    return call('room_request_add', {
      roomId,
      room_id: roomId,
      trackId,
      track_id: trackId,
      note: note || '',
      deviceId: selfId,
      device_id: selfId,
      memberToken,
      member_token: memberToken,
    })
  }

  async voteRequest(requestId: string): Promise<{ ok: boolean }> {
    const roomId = this.currentRoom?.meta.id
    const selfId = this.effectiveDeviceId()
    const memberToken = this.getMemberToken(roomId)
    return call('room_request_vote', {
      roomId,
      room_id: roomId,
      requestId,
      request_id: requestId,
      deviceId: selfId,
      device_id: selfId,
      memberToken,
      member_token: memberToken,
    })
  }

  async approveRequest(requestId: string, mode: 'play_next' | 'add_last' = 'play_next', saveToPlaylistId?: string): Promise<{ ok: boolean }> {
    const roomId = this.currentRoom?.meta.id
    const selfId = this.effectiveDeviceId()
    const memberToken = this.getMemberToken(roomId)
    return call('room_request_approve', {
      roomId,
      room_id: roomId,
      requestId,
      request_id: requestId,
      mode,
      saveToPlaylistId: saveToPlaylistId || null,
      save_to_playlist_id: saveToPlaylistId || null,
      deviceId: selfId,
      device_id: selfId,
      memberToken,
      member_token: memberToken,
    })
  }

  async rejectRequest(requestId: string): Promise<{ ok: boolean }> {
    const roomId = this.currentRoom?.meta.id
    const selfId = this.effectiveDeviceId()
    const memberToken = this.getMemberToken(roomId)
    return call('room_request_reject', {
      roomId,
      room_id: roomId,
      requestId,
      request_id: requestId,
      deviceId: selfId,
      device_id: selfId,
      memberToken,
      member_token: memberToken,
    })
  }

  async removeRequest(requestId: string): Promise<{ ok: boolean }> {
    const roomId = this.currentRoom?.meta.id
    const selfId = this.effectiveDeviceId()
    const memberToken = this.getMemberToken(roomId)
    return call('room_request_remove', {
      roomId,
      room_id: roomId,
      requestId,
      request_id: requestId,
      deviceId: selfId,
      device_id: selfId,
      memberToken,
      member_token: memberToken,
    })
  }

  async transferOwnership(targetDeviceId: string): Promise<{ ok: boolean }> {
    const roomId = this.currentRoom?.meta.id
    const selfId = this.effectiveDeviceId()
    const memberToken = this.getMemberToken(roomId)
    return call('room_transfer_ownership', {
      roomId,
      room_id: roomId,
      targetDeviceId,
      target_device_id: targetDeviceId,
      deviceId: selfId,
      device_id: selfId,
      memberToken,
      member_token: memberToken,
    })
  }

  async setRepeatMode(roomIdOrMode: string, modeParam?: RoomRepeatMode): Promise<{ ok: boolean }> {
    const roomId = modeParam !== undefined ? roomIdOrMode : this.currentRoom?.meta.id
    const repeatMode = modeParam !== undefined ? modeParam : (roomIdOrMode as RoomRepeatMode)
    const selfId = this.effectiveDeviceId()
    const memberToken = this.getMemberToken(roomId)
    const res = await call<{ ok: boolean }>('room_set_repeat', {
      roomId,
      room_id: roomId,
      repeatMode,
      repeat_mode: repeatMode,
      deviceId: selfId,
      device_id: selfId,
      memberToken,
      member_token: memberToken,
    })
    if (roomId && this.currentRoom && this.currentRoom.meta.id === roomId) {
      this.currentRoom.meta.repeat_mode = repeatMode
    }
    return res
  }

  async setPinned(pinned: boolean, roomId?: string): Promise<{ ok: boolean }> {
    const id = roomId || this.currentRoom?.meta.id
    if (!id) return { ok: false }
    return this.updateRoom(id, { isPinned: pinned, is_pinned: pinned }) as any
  }

  async setSyncVolume(syncVolume: boolean, roomId?: string): Promise<{ ok: boolean }> {
    const id = roomId || this.currentRoom?.meta.id
    if (!id) return { ok: false }
    return this.updateRoom(id, { syncVolume, sync_volume: syncVolume }) as any
  }

  async setAutoPlayQueue(autoPlayQueue: boolean, roomId?: string): Promise<{ ok: boolean }> {
    const id = roomId || this.currentRoom?.meta.id
    if (!id) return { ok: false }
    return this.updateRoom(id, { autoPlayQueue, auto_play_queue: autoPlayQueue }) as any
  }

  async queueAddBatch(roomIdOrIds: string | string[], trackIdsParam?: string[]): Promise<{ ok: boolean }> {
    const roomId = Array.isArray(roomIdOrIds) ? this.currentRoom?.meta.id : roomIdOrIds
    const trackIds = Array.isArray(roomIdOrIds) ? roomIdOrIds : (trackIdsParam || [])
    const selfId = this.effectiveDeviceId()
    const memberToken = this.getMemberToken(roomId)
    return call('room_queue_add_batch', {
      roomId,
      room_id: roomId,
      trackIds,
      track_ids: trackIds,
      deviceId: selfId,
      device_id: selfId,
      memberToken,
      member_token: memberToken,
    })
  }

  async saveAsPlaylist(playlistName: string, roomId?: string): Promise<{ ok: boolean }> {
    const id = roomId || this.currentRoom?.meta.id
    const selfId = this.effectiveDeviceId()
    const memberToken = this.getMemberToken(id)
    return call('room_save_as_playlist', {
      roomId: id,
      room_id: id,
      playlistName,
      playlist_name: playlistName,
      deviceId: selfId,
      device_id: selfId,
      memberToken,
      member_token: memberToken,
    })
  }

  destroy() {
    if (this.resyncDebounceTimer) {
      clearTimeout(this.resyncDebounceTimer)
      this.resyncDebounceTimer = null
    }
    this.stopHeartbeat()
    this.cleanupRoomLocal()
    this.audioEngine.destroy()
    this.cleanupWindowListeners.forEach((fn) => {
      try {
        fn()
      } catch {}
    })
    this.cleanupWindowListeners = []
    this.unlisteners.forEach((u) => {
      try {
        u?.()
      } catch {}
    })
    this.unlisteners = []
  }
}

export const roomSync = new RoomSyncService()
