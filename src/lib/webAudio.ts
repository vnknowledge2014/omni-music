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
  private el: HTMLAudioElement | null = null
  private ctx: AudioContext | null = null
  private source: MediaElementAudioSourceNode | null = null
  private preGain: GainNode | null = null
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

  constructor(cb: WebAudioCallbacks = {}) {
    this.cb = cb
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
    el.addEventListener('timeupdate', () =>
      this.cb.onPosition?.(el.currentTime, !el.paused && !el.ended),
    )
    el.addEventListener('loadedmetadata', () => {
      if (Number.isFinite(el.duration)) this.cb.onDuration?.(el.duration)
    })
    el.addEventListener('ended', () => this.cb.onEnded?.())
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

      // src -> preGain -> [10 biquads in series] -> destination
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
      node.connect(ctx.destination)
      src.connect(pre)

      this.ctx = ctx
      this.source = src
      this.preGain = pre
    }

    el.volume = this.volume
    return el
  }

  /** `startAt` opens the file at that offset rather than seeking afterwards. */
  async play(filePath: string, startAt = 0) {
    const seq = ++this.playSeq
    const el = this.ensureGraph()
    // A browser suspends the context until a user gesture; resume on play.
    if (this.ctx && this.ctx.state === 'suspended') await this.ctx.resume()
    if (seq !== this.playSeq) return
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
      this.loadedPath = filePath
      el.src = url
    } else if (Number.isFinite(el.duration) && el.duration > 0) {
      // Same file, already loaded: the element will not fire `loadedmetadata`
      // again, so nothing restores the duration the caller just reset to 0 —
      // the progress bar stuck at 0:00 and that zero was published to every
      // other device. Re-announce what the element already knows.
      this.cb.onDuration?.(el.duration)
      // Already loaded, so the fragment in the URL is not re-read; the
      // element accepts a direct assignment instead.
      if (startAt > 0) el.currentTime = startAt
    }
    this.playInFlight = true
    try {
      await el.play()
      if (seq !== this.playSeq) return
      // Every sample goes through the AudioContext graph, so a suspended
      // context means a *silent* success: the element advances, `paused` is
      // false, and nothing comes out of the speakers. The browser suspends it
      // on its own (hidden tab, no audio), so re-check after play() rather than
      // trusting the check above.
      const ctx = this.ctx
      if (ctx && ctx.state !== 'running') {
        console.info('[omni-sync] AudioContext is', ctx.state, '— resuming')
        await ctx.resume().catch(() => {})
        if (seq !== this.playSeq) return
        // Cast away the narrowing from the check above, which would otherwise
        // make TypeScript treat this second comparison as impossible.
        if ((ctx.state as string) !== 'running') {
          this.cb.onError?.(`Trình duyệt đang chặn âm thanh (AudioContext: ${ctx.state})`)
        }
      }
    } catch (e) {
      // When a second play() or pause() interrupts this one, the browser
      // rejects the older play() promise with AbortError. That cancellation is
      // normal and must never overwrite the new track's state or show an error.
      if (seq !== this.playSeq || isAbortError(e)) {
        return
      }
      const friendly = await explainPlaybackFailure(e, url)
      if (seq !== this.playSeq) return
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
    this.el?.pause()
  }

  async resume() {
    if (!this.el) return
    const seq = ++this.playSeq
    if (this.ctx && this.ctx.state === 'suspended') await this.ctx.resume()
    if (seq !== this.playSeq) return
    try {
      await this.el.play()
    } catch (e) {
      if (seq !== this.playSeq || isAbortError(e)) return
      this.cb.onError?.(String(e))
      throw e
    }
  }

  stop() {
    if (!this.el) return
    ++this.playSeq
    this.playInFlight = false
    this.loadedPath = null
    this.el.pause()
    this.el.removeAttribute('src')
    this.el.load()
  }

  seek(seconds: number) {
    if (this.el && Number.isFinite(seconds)) this.el.currentTime = Math.max(0, seconds)
  }

  /** `value` is 0–100, matching the Tauri command's contract. */
  setVolume(value: number) {
    this.volume = Math.max(0, Math.min(100, value)) / 100
    if (this.el) this.el.volume = this.volume
  }

  setEqBand(index: number, gainDb: number) {
    if (index < 0 || index >= EQ_FREQUENCIES.length) return
    this.gains[index] = gainDb
    const band = this.bands[index]
    if (band) band.gain.value = gainDb
    if (this.preGain) this.preGain.gain.value = preGainFor(this.gains)
  }

  get currentTime(): number {
    return this.el?.currentTime ?? 0
  }

  get duration(): number {
    const d = this.el?.duration
    return Number.isFinite(d) ? (d as number) : 0
  }
}
