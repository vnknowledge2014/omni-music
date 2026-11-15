/**
 * Browser playback engine.
 *
 * In the Tauri host, audio is decoded and equalised by the Rust engine and
 * played on the desktop machine's speakers. A browser client must play on its
 * OWN device, so it streams the file over `/api/file` and rebuilds the same
 * signal chain with Web Audio.
 *
 * The EQ mirrors `src-tauri/src/eq.rs` exactly — same ten centre frequencies,
 * same filter type per band, same Q — so a track sounds identical in both
 * hosts. That equivalence is what makes "1:1" more than a slogan.
 */
import { fileUrl, streamUrl, youtubeIdFromPath } from './backend'
import * as backendModule from './backend'
import { safeRandomUuid } from './uuid'

function updateSseKeepAlive(sourceId: string, active: boolean) {
  try {
    const fn = (backendModule as { setSseBackgroundKeepAlive?: (id: string, on: boolean) => void })
      .setSseBackgroundKeepAlive
    if (typeof fn === 'function') fn(sourceId, active)
  } catch {
    // Partial Vitest mocks of ./backend may omit optional keepalive helpers.
  }
}

/**
 * Turn a media-element failure into something that names the actual cause.
 *
 * `<audio>` reports every unusable response the same way — "The element has no
 * supported sources" — whether the server said 401, 404, or "this video is
 * unavailable". That one sentence sent us hunting through the player, the
 * bundle and the proxy for a fault that the server had been describing plainly
 * all along. So when playback fails, ask the same URL again and read what it
 * actually says.
 *
 * Best-effort: if the probe itself fails there is nothing more to learn, and
 * the original error is still reported.
 */
/**
 * Whether a media play() rejection is an expected cancellation caused by a
 * newer load or pause request rather than a genuine playback failure.
 */
export function isAbortError(err: unknown): boolean {
  if (!err) return false
  if (
    typeof err === 'object' &&
    'name' in err &&
    (err as { name?: string }).name === 'AbortError'
  ) {
    return true
  }
  const msg = String(err)
  return (
    msg.includes('AbortError') ||
    msg.includes('interrupted by a new load request') ||
    msg.includes('interrupted by a call to pause')
  )
}

/**
 * Whether a media play() or AudioContext failure was caused by browser
 * autoplay policy requiring a user gesture before audio output is permitted.
 */
export function isAutoplayBlockedError(err: unknown): boolean {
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

export async function explainPlaybackFailure(err: unknown, url: string): Promise<string> {
  try {
    // One byte is enough to get the status line and any error body.
    const res = await fetch(url, { headers: { Range: 'bytes=0-0' } })
    if (res.ok || res.status === 206) {
      const raw = String(err)
      if (raw.includes('NotSupportedError') || raw.includes('no supported sources')) {
        return 'Không phát được luồng âm thanh này (định dạng không được trình duyệt hỗ trợ hoặc phiên phát đã hết hạn).'
      }
      return raw
    }

    let detail = ''
    try {
      const body = await res.json()
      detail = typeof body?.error === 'string' ? body.error : ''
    } catch {
      /* not JSON — the status alone is the whole story */
    }
    if (res.status === 401) {
      return 'Phiên đã hết hạn — mở lại liên kết kèm token từ Cài đặt.'
    }
    return detail
      ? `Không phát được: ${detail}`
      : `Không phát được (máy chủ trả ${res.status}).`
  } catch {
    return String(err)
  }
}

/** Must stay in sync with EQ_FREQUENCIES in src-tauri/src/eq.rs. */
export const EQ_FREQUENCIES = [32, 64, 125, 250, 500, 1000, 2000, 4000, 8000, 16000] as const

/** Q used for the peaking bands; matches eq.rs. */
const PEAKING_Q = 1.41

export interface WebAudioCallbacks {
  onPosition?: (seconds: number, playing: boolean) => void
  onDuration?: (seconds: number) => void
  onEnded?: () => void
  onError?: (message: string) => void
  onAutoplayBlocked?: (message: string) => void
}

/**
 * Pick the filter type for a band.
 * eq.rs: <=64 Hz low-shelf, >=8000 Hz high-shelf, otherwise peaking.
 */
export function filterTypeForFrequency(freq: number): BiquadFilterType {
  if (freq <= 64) return 'lowshelf'
  if (freq >= 8000) return 'highshelf'
  return 'peaking'
}

/**
 * Pre-gain that keeps a boosted EQ from clipping.
 * Mirrors SharedAudioState::recalc_pre_gain in audio_engine.rs.
 */
export function preGainFor(gains: readonly number[]): number {
  const maxBoost = gains.reduce((m, g) => Math.max(m, g), 0)
  return maxBoost > 0 ? Math.pow(10, -maxBoost / 20) : 1
}

export class WebAudioPlayer {
  private readonly keepAliveId = `web-audio-${safeRandomUuid()}`
  private el: HTMLAudioElement | null = null
  private ctx: AudioContext | null = null
  private source: MediaElementAudioSourceNode | null = null
  private preGain: GainNode | null = null
  private limiter: DynamicsCompressorNode | null = null
  private bands: BiquadFilterNode[] = []
  private gains: number[] = new Array(10).fill(0)
  /**
   * Path currently loaded into the element.
   *
   * Compared instead of `el.src`: the browser re-serialises what we assign
   * (an apostrophe in a filename comes back as `%27`, which
   * `encodeURIComponent` leaves alone), so a URL comparison reported "different
   * file" for the very same track and reloaded the media on every play.
   */
  private loadedPath: string | null = null
  private volume = 0.8
  private cb: WebAudioCallbacks = {}
  /** Monotonic sequence counter so superseded play() calls cannot report stale errors. */
  private playSeq = 0
  /** True while play() is awaiting el.play(), so the element error event does not pre-empt explainPlaybackFailure. */
  private playInFlight = false
  /** True while the `<audio>` element has stalled mid-stream (`waiting` fired). */
  private waitingForData = false
  /** Prevents overlapping async resume attempts when `AudioContext` unexpectedly suspends. */
  private recoveringContext = false
  private onCtxStateChange: (() => void) | null = null
  /** Deferred seek offset applied when `loadedmetadata` fires on browsers (Safari/iOS) that ignore `currentTime` while `readyState < 1`. */
  private pendingSeekSeconds: number | null = null

  constructor(cb: WebAudioCallbacks = {}) {
    this.cb = cb
  }

  private applyPendingSeek(el: HTMLAudioElement): void {
    if (this.pendingSeekSeconds === null || !Number.isFinite(this.pendingSeekSeconds)) {
      return
    }
    if (typeof el.readyState === 'number' && el.readyState < 1) {
      return
    }
    if ((el as { seeking?: boolean }).seeking) {
      return
    }
    const target = Math.max(0, this.pendingSeekSeconds)
    const clamped =
      Number.isFinite(el.duration) && el.duration > 0
        ? Math.min(target, Math.max(0, el.duration - 0.05))
        : target
    // If playback has already moved ahead of the target seek position, cancel the
    // pending seek completely so subsequent media events never yank audio backwards.
    if ((el.currentTime ?? 0) > clamped + 0.1) {
      this.pendingSeekSeconds = null
      return
    }
    // If `#t=` fragment or an earlier metadata seek already placed `currentTime`
    // at `clamped`, do NOT re-assign `el.currentTime` (which flushes decoded PCM
    // and causes audible clicks). Clear `pendingSeekSeconds` once `readyState >= 2`;
    // while `readyState < 2`, retain it in case WebKit resets `currentTime` to 0 before `canplay`.
    if (Math.abs((el.currentTime ?? 0) - clamped) <= 0.25) {
      if (typeof el.readyState !== 'number' || el.readyState >= 2) {
        this.pendingSeekSeconds = null
      }
      return
    }
    try {
      el.currentTime = clamped
    } catch {
      return
    }
    if (
      (typeof el.readyState !== 'number' || el.readyState >= 2) &&
      Math.abs((el.currentTime ?? 0) - clamped) <= 1.0
    ) {
      this.pendingSeekSeconds = null
    }
  }

  private syncCrossOrigin(el: HTMLAudioElement, mediaUrl: string): void {
    try {
      if (typeof location !== 'undefined' && /^https?:$/i.test(location.protocol || '')) {
        const resolved = new URL(mediaUrl, location.origin)
        if (resolved.origin !== location.origin) {
          el.crossOrigin = 'anonymous'
        } else {
          if (typeof el.removeAttribute === 'function') {
            el.removeAttribute('crossorigin')
          }
          el.crossOrigin = null
        }
      }
    } catch {
      // Relative or non-standard URL in headless test context
    }
  }

  private async handleUnexpectedSuspendedContext(): Promise<void> {
    const el = this.el
    const ctx = this.ctx
    if (
      !el ||
      !ctx ||
      this.playInFlight ||
      el.paused ||
      el.ended ||
      (ctx.state as string) === 'running' ||
      (ctx.state as string) === 'closed' ||
      this.recoveringContext
    ) {
      return
    }
    this.recoveringContext = true
    try {
      const ok = await this.tryResumeContext(250)
      if (
        !ok &&
        this.el === el &&
        !el.paused &&
        !el.ended &&
        !this.playInFlight &&
        this.ctx === ctx &&
        (ctx.state as string) !== 'running' &&
        (ctx.state as string) !== 'closed'
      ) {
        try {
          el.pause()
        } catch {}
        const msg = `Trình duyệt đang tạm dừng đầu ra âm thanh (AudioContext: ${ctx.state})`
        this.cb.onAutoplayBlocked?.(msg)
      }
    } finally {
      this.recoveringContext = false
    }
  }

  private hasUserActivation(): boolean {
    const ua = (
      globalThis as {
        navigator?: { userActivation?: { isActive?: boolean; hasBeenActive?: boolean } }
      }
    )?.navigator?.userActivation
    return Boolean(ua?.isActive || ua?.hasBeenActive)
  }

  private async ensureContextRunningAfterPlay(
    seq: number,
    el: HTMLAudioElement,
    startedWhileSuspended: boolean,
    expectedStartPos: number,
  ): Promise<boolean> {
    const ctx = this.ctx
    if (ctx && (ctx.state as string) !== 'running') {
      console.info('[omni-sync] AudioContext is', ctx.state, '— attempting bounded resume')
      const running = await this.tryResumeContext(this.hasUserActivation() ? 1500 : 250)
      if (seq !== this.playSeq) return false
      if (!running || (ctx.state as string) !== 'running') {
        el.pause()
        const blockedMsg = `Trình duyệt đang chặn tự phát âm thanh (AudioContext suspended: ${ctx.state})`
        throw Object.assign(new Error(blockedMsg), { name: 'NotAllowedError' })
      }
    }
    if (startedWhileSuspended && this.pendingSeekSeconds === null) {
      const drift = (el.currentTime ?? 0) - expectedStartPos
      if (drift > 0.08 && drift < 5.0) {
        this.seek(expectedStartPos)
      }
    }
    return true
  }

  private ensureGraph(): HTMLAudioElement {
    if (this.el) return this.el

    const el = new Audio()
    // Same-origin with the API server, so no crossOrigin attribute: setting it
    // makes the request a CORS request and taints the MediaElementSource.
    el.preload = 'metadata'
    // Attach (hidden) rather than leaving it detached: a detached element is
    // invisible to devtools and to MediaSession, and cannot be inspected.
    el.setAttribute('data-omni-player', '')
    el.style.display = 'none'
    if (typeof document !== 'undefined') document.body.appendChild(el)
    el.addEventListener('timeupdate', () => {
      if (
        this.ctx &&
        (this.ctx.state as string) !== 'running' &&
        (this.ctx.state as string) !== 'closed' &&
        !el.paused &&
        !el.ended &&
        !this.playInFlight
      ) {
        void this.handleUnexpectedSuspendedContext()
        this.cb.onPosition?.(el.currentTime, false)
        return
      }
      this.cb.onPosition?.(el.currentTime, !el.paused && !el.ended)
    })
    el.addEventListener('playing', () => {
      this.waitingForData = false
      updateSseKeepAlive(this.keepAliveId, true)
      this.applyPendingSeek(el)
      this.cb.onPosition?.(el.currentTime, !el.paused && !el.ended)
    })
    el.addEventListener('pause', () => {
      this.waitingForData = false
      updateSseKeepAlive(this.keepAliveId, false)
      this.cb.onPosition?.(el.currentTime, false)
    })
    el.addEventListener('waiting', () => {
      this.waitingForData = true
    })
    el.addEventListener('emptied', () => {
      this.waitingForData = false
    })
    el.addEventListener('seeked', () => {
      this.waitingForData = false
      if (this.pendingSeekSeconds !== null && Number.isFinite(this.pendingSeekSeconds)) {
        const target = Math.max(0, this.pendingSeekSeconds)
        const clamped =
          Number.isFinite(el.duration) && el.duration > 0
            ? Math.min(target, Math.max(0, el.duration - 0.05))
            : target
        if (Math.abs((el.currentTime ?? 0) - clamped) <= 1.0) {
          this.pendingSeekSeconds = null
        }
      }
    })
    el.addEventListener('loadedmetadata', () => {
      if (Number.isFinite(el.duration) && el.duration > 0) this.cb.onDuration?.(el.duration)
      this.applyPendingSeek(el)
    })
    el.addEventListener('loadeddata', () => this.applyPendingSeek(el))
    el.addEventListener('canplay', () => {
      this.waitingForData = false
      this.applyPendingSeek(el)
    })
    el.addEventListener('canplaythrough', () => {
      this.waitingForData = false
    })
    el.addEventListener('durationchange', () => {
      if (Number.isFinite(el.duration) && el.duration > 0) this.cb.onDuration?.(el.duration)
    })
    el.addEventListener('ended', () => {
      this.waitingForData = false
      updateSseKeepAlive(this.keepAliveId, false)
      this.cb.onEnded?.()
    })
    el.addEventListener('error', () => {
      if (this.playInFlight) return
      this.cb.onError?.(el.error ? `Audio error ${el.error.code}` : 'Audio error')
    })
    this.el = el

    const Ctor: typeof AudioContext =
      (globalThis as any).AudioContext ?? (globalThis as any).webkitAudioContext
    if (Ctor) {
      const ctx = new Ctor()
      const src = ctx.createMediaElementSource(el)
      const pre = ctx.createGain()
      pre.gain.value = preGainFor(this.gains)

      // src -> preGain -> [10 biquads in series] -> [ceiling limiter] -> destination
      let node: AudioNode = pre
      this.bands = EQ_FREQUENCIES.map((freq, i) => {
        const f = ctx.createBiquadFilter()
        f.type = filterTypeForFrequency(freq)
        f.frequency.value = freq
        f.Q.value = PEAKING_Q
        f.gain.value = this.gains[i]
        node.connect(f)
        node = f
        return f
      })

      if (typeof (ctx as any).createDynamicsCompressor === 'function') {
        const lim = (ctx as any).createDynamicsCompressor() as DynamicsCompressorNode
        if (lim?.threshold) lim.threshold.value = -0.6
        if (lim?.knee) lim.knee.value = 3.0
        if (lim?.ratio) lim.ratio.value = 20.0
        if (lim?.attack) lim.attack.value = 0.002
        if (lim?.release) lim.release.value = 0.08
        node.connect(lim)
        lim.connect(ctx.destination)
        this.limiter = lim
      } else {
        node.connect(ctx.destination)
      }
      src.connect(pre)

      const onStateChange = () => {
        void this.handleUnexpectedSuspendedContext()
      }
      if (typeof (ctx as any).addEventListener === 'function') {
        ;(ctx as any).addEventListener('statechange', onStateChange)
        this.onCtxStateChange = onStateChange
      }

      this.ctx = ctx
      this.source = src
      this.preGain = pre
    }

    el.volume = this.volume
    return el
  }

  /**
   * True when there is no Web Audio graph or the `AudioContext` is actively running.
   * Because `<audio>` is routed through `MediaElementAudioSourceNode`, a suspended
   * context produces complete silence even when `el.paused === false`.
   */
  isAudioContextRunning(): boolean {
    return !this.ctx || (this.ctx.state as string) === 'running'
  }

  /**
   * Synchronously initiate `AudioContext.resume()` inside a trusted user gesture
   * (click / pointerup / touchend / keydown) BEFORE any `await` boundary so
   * Safari, iOS WebKit, and Chromium capture transient user activation.
   */
  unlockSync(): void {
    if (typeof Audio === 'undefined') return
    this.ensureGraph()
    if (this.ctx && (this.ctx.state as string) !== 'running' && typeof this.ctx.resume === 'function') {
      try {
        void Promise.resolve(this.ctx.resume()).catch(() => {})
      } catch {}
    }
  }

  /**
   * Bound `AudioContext.resume()` with a short timeout.
   *
   * Per the Web Audio spec, calling `ctx.resume()` without sticky user activation
   * (such as auto-joining a shared `?token=...&room=...` URL on `onMount`) returns
   * a Promise that stays PENDING forever until a future user gesture. Unbounded
   * `await this.ctx.resume()` therefore hung `play()`, `syncPlayback()`, and
   * `joinRoom()` indefinitely on client browsers.
   */
  private async tryResumeContext(timeoutMs = 150): Promise<boolean> {
    const ctx = this.ctx
    if (!ctx) return true
    if ((ctx.state as string) === 'running') return true
    if (typeof ctx.resume !== 'function') return (ctx.state as string) === 'running'
    let timer: ReturnType<typeof setTimeout> | null = null
    try {
      const settled = await Promise.race([
        Promise.resolve(ctx.resume())
          .then(() => true)
          .catch(() => false),
        new Promise<boolean>((resolve) => {
          timer = setTimeout(() => resolve(false), timeoutMs)
        }),
      ])
      if (!settled) return (ctx.state as string) === 'running'
      return (ctx.state as string) === 'running'
    } finally {
      if (timer) clearTimeout(timer)
    }
  }

  /**
   * `startAt` opens the file at that offset rather than seeking afterwards.
   * Returns `true` when this call actually started audible playback, or `false`
   * when superseded/aborted by a newer playback transition.
   */
  async play(filePath: string, startAt = 0): Promise<boolean> {
    const seq = ++this.playSeq
    const el = this.ensureGraph()
    el.preload = 'auto'
    // A media fragment makes the element start there itself. Assigning
    // `currentTime` only works once metadata has loaded, so the old
    // play-then-seek let the first moments of the intro through on every
    // resume and every device hand-off.
    // A YouTube track has no file behind it, only the pseudo-path
    // `yt:<video_id>`; asking /api/file for that answered 403 and killed
    // playback with no usable message. /api/stream relays the real media.
    const videoId = youtubeIdFromPath(filePath)
    const src = videoId ? streamUrl(videoId) : fileUrl(filePath)
    const url = src + (startAt > 0 ? `#t=${startAt.toFixed(3)}` : '')
    const sameSrc = this.loadedPath === filePath && !!el.src
    if (!sameSrc) {
      this.setPlaybackRate(1.0)
      this.loadedPath = filePath
      this.pendingSeekSeconds = startAt > 0 ? startAt : null
      this.syncCrossOrigin(el, url)
      el.src = url
    } else {
      // Same file, already loaded: the element will not fire `loadedmetadata`
      // again, so nothing restores the duration the caller just reset to 0 —
      // the progress bar stuck at 0:00 and that zero was published to every
      // other device. Re-announce what the element already knows.
      if (Number.isFinite(el.duration) && el.duration > 0) {
        this.cb.onDuration?.(el.duration)
      }
      // Already loaded, so the fragment in the URL is not re-read; the
      // element accepts a direct assignment instead (including `0` for
      // repeat-one / replay from the beginning).
      this.seek(startAt)
    }

    // Kick off AudioContext resume synchronously (without awaiting!) so user
    // gesture activation is captured immediately while non-gesture auto-join
    // calls never hang before reaching `el.play()`.
    const startedWhileSuspended = Boolean(this.ctx && (this.ctx.state as string) !== 'running')
    const expectedStartPos = startAt > 0 && Number.isFinite(startAt) ? startAt : 0
    this.unlockSync()

    this.playInFlight = true
    try {
      await el.play()
      if (seq !== this.playSeq) return false
      return await this.ensureContextRunningAfterPlay(
        seq,
        el,
        startedWhileSuspended,
        expectedStartPos,
      )
    } catch (e) {
      // When a second play() or pause() interrupts this one, the browser
      // rejects the older play() promise with AbortError. That cancellation is
      // normal and must never overwrite the new track's state or show an error.
      if (seq !== this.playSeq || isAbortError(e)) {
        return false
      }
      if (isAutoplayBlockedError(e)) {
        try {
          el.pause()
        } catch {}
        const msg = String((e as { message?: string })?.message || e)
        this.cb.onAutoplayBlocked?.(msg)
        if (!this.cb.onAutoplayBlocked) {
          this.cb.onError?.(msg)
        }
        throw e
      }
      const friendly = await explainPlaybackFailure(e, url)
      if (seq !== this.playSeq) return false
      this.cb.onError?.(friendly)
      throw new Error(friendly)
    } finally {
      if (seq === this.playSeq) {
        this.playInFlight = false
      }
    }
  }

  pause() {
    ++this.playSeq
    this.playInFlight = false
    this.waitingForData = false
    this.setPlaybackRate(1.0)
    this.el?.pause()
  }

  /** Preload media source at `startAt` without starting playback (used when joining a paused room). */
  preload(filePath: string, startAt = 0) {
    const el = this.ensureGraph()
    el.preload = 'auto'
    const videoId = youtubeIdFromPath(filePath)
    const src = videoId ? streamUrl(videoId) : fileUrl(filePath)
    const url = src + (startAt > 0 ? `#t=${startAt.toFixed(3)}` : '')
    const sameSrc = this.loadedPath === filePath && !!el.src
    if (!sameSrc) {
      this.setPlaybackRate(1.0)
      this.loadedPath = filePath
      this.pendingSeekSeconds = startAt > 0 ? startAt : null
      this.syncCrossOrigin(el, url)
      el.src = url
    } else if (startAt >= 0 && Number.isFinite(startAt)) {
      this.seek(startAt)
    }
    el.pause()
  }

  hasLoadedSource(): boolean {
    return Boolean(this.el && this.loadedPath && this.el.src)
  }

  async resume(startAt?: number): Promise<boolean> {
    if (!this.el || !this.loadedPath || !this.el.src) return false
    const seq = ++this.playSeq
    if (startAt !== undefined && Number.isFinite(startAt)) {
      this.seek(startAt)
    }
    const startedWhileSuspended = Boolean(this.ctx && (this.ctx.state as string) !== 'running')
    const expectedStartPos =
      startAt !== undefined && Number.isFinite(startAt)
        ? Math.max(0, startAt)
        : (this.el.currentTime ?? 0)
    this.unlockSync()
    this.playInFlight = true
    try {
      await this.el.play()
      if (seq !== this.playSeq) return false
      return await this.ensureContextRunningAfterPlay(
        seq,
        this.el,
        startedWhileSuspended,
        expectedStartPos,
      )
    } catch (e) {
      if (seq !== this.playSeq || isAbortError(e)) return false
      if (isAutoplayBlockedError(e)) {
        try {
          this.el.pause()
        } catch {}
        const msg = String((e as { message?: string })?.message || e)
        this.cb.onAutoplayBlocked?.(msg)
        if (!this.cb.onAutoplayBlocked) {
          this.cb.onError?.(msg)
        }
        throw e
      }
      this.cb.onError?.(String(e))
      throw e
    } finally {
      if (seq === this.playSeq) {
        this.playInFlight = false
      }
    }
  }

  stop() {
    updateSseKeepAlive(this.keepAliveId, false)
    if (!this.el) return
    ++this.playSeq
    this.playInFlight = false
    this.waitingForData = false
    this.loadedPath = null
    this.pendingSeekSeconds = null
    this.setPlaybackRate(1.0)
    this.el.pause()
    this.el.removeAttribute('src')
    this.el.load()
  }

  destroy() {
    this.stop()
    if (this.source) {
      try {
        this.source.disconnect()
      } catch {}
      this.source = null
    }
    if (this.preGain) {
      try {
        this.preGain.disconnect()
      } catch {}
      this.preGain = null
    }
    if (this.limiter) {
      try {
        this.limiter.disconnect()
      } catch {}
      this.limiter = null
    }
    for (const b of this.bands) {
      try {
        b.disconnect()
      } catch {}
    }
    this.bands = []
    if (this.ctx) {
      if (this.onCtxStateChange && typeof (this.ctx as any).removeEventListener === 'function') {
        try {
          ;(this.ctx as any).removeEventListener('statechange', this.onCtxStateChange)
        } catch {}
      }
      this.onCtxStateChange = null
      try {
        this.ctx.close()
      } catch {}
      this.ctx = null
    }
    if (this.el) {
      try {
        this.el.remove()
      } catch {}
      this.el = null
    }
  }

  isBufferingOrSeeking(): boolean {
    return Boolean(this.el && ((this.el as { seeking?: boolean }).seeking || this.waitingForData))
  }

  setPlaybackRate(rate: number): void {
    const el = this.el
    if (!el) return
    const clamped = Number.isFinite(rate) ? Math.max(0.94, Math.min(1.06, rate)) : 1.0
    try {
      ;(el as any).preservesPitch = true
      ;(el as any).webkitPreservesPitch = true
      if (Math.abs((el.playbackRate ?? 1.0) - clamped) >= 0.002) {
        el.playbackRate = clamped
      }
    } catch {}
  }

  seek(seconds: number) {
    if (!this.el || !Number.isFinite(seconds)) return
    const target = Math.max(0, seconds)
    this.setPlaybackRate(1.0)
    const el = this.el
    if (typeof el.readyState !== 'number' || el.readyState >= 2) {
      this.pendingSeekSeconds = null
      const clamped =
        Number.isFinite(el.duration) && el.duration > 0
          ? Math.min(target, Math.max(0, el.duration - 0.05))
          : target
      try {
        el.currentTime = clamped
        return
      } catch {
        // Fall through to deferred pendingSeekSeconds if assignment threw
      }
    }
    this.pendingSeekSeconds = target
    this.applyPendingSeek(el)
  }

  /** `value` is 0–100, matching the Tauri command's contract. */
  setVolume(value: number) {
    this.volume = Math.max(0, Math.min(100, value)) / 100
    if (this.el) this.el.volume = this.volume
  }

  private setAudioParamSmooth(param: AudioParam | undefined, value: number) {
    if (!param) return
    if (
      this.ctx &&
      (this.ctx.state as string) === 'running' &&
      typeof param.setTargetAtTime === 'function'
    ) {
      param.setTargetAtTime(value, this.ctx.currentTime ?? 0, 0.015)
    } else {
      param.value = value
    }
  }

  setEqBand(index: number, gainDb: number) {
    if (index < 0 || index >= EQ_FREQUENCIES.length || !Number.isFinite(gainDb)) return
    const clampedGain = Math.max(-12, Math.min(12, gainDb))
    this.gains[index] = clampedGain
    const band = this.bands[index]
    if (band) this.setAudioParamSmooth(band.gain, clampedGain)
    if (this.preGain) this.setAudioParamSmooth(this.preGain.gain, preGainFor(this.gains))
  }

  get currentTime(): number {
    if (
      this.pendingSeekSeconds !== null &&
      this.el &&
      typeof this.el.readyState === 'number' &&
      this.el.readyState < 2 &&
      (this.el.currentTime ?? 0) === 0
    ) {
      return this.pendingSeekSeconds
    }
    return this.el?.currentTime ?? 0
  }

  get duration(): number {
    const d = this.el?.duration
    return Number.isFinite(d) ? (d as number) : 0
  }
}
