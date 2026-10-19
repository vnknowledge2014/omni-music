/**
 * Backend transport abstraction.
 *
 * The UI must run in two hosts:
 *   1. Inside the Tauri WebView  -> talk to Rust over Tauri IPC.
 *   2. In a normal browser       -> talk to the desktop app's embedded HTTP
 *                                   server over fetch + SSE.
 *
 * Every component calls `call()` / `subscribe()` instead of importing
 * `invoke` / `listen` directly, so the host is decided in exactly one place.
 * Payload shapes are identical on both paths — only the wire differs.
 */
import { invoke as tauriInvoke, convertFileSrc as tauriConvertFileSrc } from '@tauri-apps/api/core'
import { listen as tauriListen } from '@tauri-apps/api/event'

export type UnlistenFn = () => void | Promise<void>
export interface BackendEvent<T> {
  payload: T
}

/**
 * True when running inside the Tauri WebView.
 *
 * Checks `globalThis` rather than `window`: in a browser they are the same
 * object, and this keeps the module usable (and testable) in Node/worker
 * contexts where `window` is undefined.
 */
export function isTauri(): boolean {
  return typeof globalThis !== 'undefined' && '__TAURI_INTERNALS__' in globalThis
}

/**
 * Base URL of the desktop app's HTTP API when running in a browser.
 * Same-origin by default (the app serves the UI itself); overridable so a
 * dev server on :5173 can talk to the desktop app on another port.
 */
export function apiBaseUrl(): string {
  if (typeof localStorage !== 'undefined') {
    const override = localStorage.getItem('omni_server_url')
    if (override) return override.replace(/\/$/, '')
  }
  if (typeof location !== 'undefined') return location.origin
  return 'http://127.0.0.1:37711'
}

/** Bearer token for the HTTP API. Never needed in the Tauri host. */
export function authToken(): string {
  if (typeof localStorage === 'undefined') return ''

  // First load in a browser arrives as `?token=...` (the pattern Jupyter uses).
  // Persist it and strip it from the address bar so it is not left in history
  // or copied along when the user shares the URL.
  if (typeof location !== 'undefined' && location.search) {
    const fromUrl = new URLSearchParams(location.search).get('token')
    if (fromUrl) {
      localStorage.setItem('omni_server_token', fromUrl)
      try {
        const clean = new URL(location.href)
        clean.searchParams.delete('token')
        history.replaceState(null, '', clean.toString())
      } catch {
        /* history API unavailable — the token is stored either way */
      }
      return fromUrl
    }
  }

  return localStorage.getItem('omni_server_token') || ''
}

export function setAuthToken(token: string) {
  localStorage.setItem('omni_server_token', token)
  sseFailures = 0
}

export function clearAuthToken() {
  localStorage.removeItem('omni_server_token')
}

/** True when this host still needs a token before it can reach the API. */
export function needsToken(): boolean {
  return !isTauri() && !authToken()
}

/**
 * Fired when the server rejects our credentials, so the UI can show the token
 * screen instead of an empty library plus a cryptic error.
 */
export const AUTH_FAILED_EVENT = 'omni-auth-failed'

function signalAuthFailure() {
  clearAuthToken()
  closeSse()
  if (typeof window !== 'undefined') {
    window.dispatchEvent(new CustomEvent(AUTH_FAILED_EVENT))
  }
}

/** Raised when the HTTP transport gets a non-2xx response. */
export class BackendError extends Error {
  constructor(
    message: string,
    readonly status?: number,
  ) {
    super(message)
    this.name = 'BackendError'
  }
}

/**
 * Invoke a backend command. Mirrors Tauri's `invoke` signature so call sites
 * are a drop-in replacement.
 */
export async function call<T = unknown>(
  cmd: string,
  args?: Record<string, unknown>,
): Promise<T> {
  if (isTauri()) {
    return tauriInvoke<T>(cmd, args)
  }

  const res = await fetch(`${apiBaseUrl()}/api/command/${encodeURIComponent(cmd)}`, {
    method: 'POST',
    headers: {
      'Content-Type': 'application/json',
      ...(authToken() ? { Authorization: `Bearer ${authToken()}` } : {}),
    },
    body: JSON.stringify(args ?? {}),
  })

  if (!res.ok) {
    // The server returns { error: "..." } to mirror Tauri's Err(String).
    let detail = `HTTP ${res.status}`
    try {
      const body = await res.json()
      if (body && typeof body.error === 'string') detail = body.error
    } catch {
      /* non-JSON error body */
    }
    if (res.status === 401) {
      // A stale or absent token must not surface as "0 tracks" — tell the app.
      signalAuthFailure()
    }
    throw new BackendError(detail, res.status)
  }

  if (res.status === 204) return undefined as T
  return (await res.json()) as T
}

// ── Events ───────────────────────────────────────────────────────────

/** Shared SSE connection, opened lazily and reused by every subscriber. */
let sse: EventSource | null = null
const handlers = new Map<string, Set<(e: BackendEvent<unknown>) => void>>()

/** Consecutive failed SSE connections; used to stop a reconnect storm. */
let sseFailures = 0
const MAX_SSE_FAILURES = 3

function ensureSse() {
  if (sse) return

  const token = authToken()
  // Without a token /api/events answers 401 — and EventSource retries a failed
  // connection FOREVER, which floods the server with sockets until it stops
  // answering anything. Never open the stream unauthenticated.
  if (!token) return
  if (sseFailures >= MAX_SSE_FAILURES) return

  const url = `${apiBaseUrl()}/api/events?token=${encodeURIComponent(token)}`
  sse = new EventSource(url)

  sse.onopen = () => {
    sseFailures = 0
  }
  sse.onmessage = (ev) => {
    try {
      const { event, payload } = JSON.parse(ev.data)
      const set = handlers.get(event)
      if (set) for (const h of set) h({ payload })
    } catch {
      /* ignore malformed frames */
    }
  }
  sse.onerror = () => {
    sseFailures += 1
    if (sseFailures >= MAX_SSE_FAILURES || !authToken()) {
      // Give up rather than reconnect endlessly; a later successful `call()`
      // (or a fresh token) reopens it via subscribe().
      sse?.close()
      sse = null
    }
  }
}

/** Drop the event stream, e.g. after the server rejected our token. */
function closeSse() {
  sse?.close()
  sse = null
}

/**
 * Subscribe to a backend event. Mirrors Tauri's `listen` signature, including
 * returning a promise of an unlisten function.
 */
export async function subscribe<T = unknown>(
  event: string,
  handler: (e: BackendEvent<T>) => void,
): Promise<UnlistenFn> {
  if (isTauri()) {
    return tauriListen<T>(event, handler as (e: { payload: T }) => void)
  }

  ensureSse()
  const typed = handler as (e: BackendEvent<unknown>) => void
  let set = handlers.get(event)
  if (!set) {
    set = new Set()
    handlers.set(event, set)
  }
  set.add(typed)

  return () => {
    const s = handlers.get(event)
    if (!s) return
    s.delete(typed)
    if (s.size === 0) handlers.delete(event)
    if (handlers.size === 0 && sse) {
      sse.close()
      sse = null
    }
  }
}

/**
 * Turn a local file path into a URL the current host can load.
 * Tauri uses the custom `omni://` protocol; the browser uses an HTTP route
 * backed by the same range-request handler.
 */
export function fileUrl(path: string): string {
  if (isTauri()) return tauriConvertFileSrc(path, 'omni')
  const token = authToken()
  return `${apiBaseUrl()}/api/file?path=${encodeURIComponent(path)}${
    token ? `&token=${encodeURIComponent(token)}` : ''
  }`
}

/**
 * Playable URL for a YouTube track, which has no file behind it.
 *
 * A stream track's path is `yt:<video_id>`, so routing it through `fileUrl`
 * asked the server for a file that does not exist and browser playback failed
 * with a bare 403. `/api/stream` resolves the media with yt-dlp on the desktop
 * side and relays the bytes, range requests included.
 *
 * The token rides in the query because `<audio>` cannot set headers — the same
 * reason `/api/file` accepts it there.
 */
export function streamUrl(videoId: string): string {
  const token = authToken()
  return `${apiBaseUrl()}/api/stream?videoId=${encodeURIComponent(videoId)}${
    token ? `&token=${encodeURIComponent(token)}` : ''
  }`
}

/** The YouTube id behind a track path, or '' when it is a real file. */
export function youtubeIdFromPath(path: string): string {
  return typeof path === 'string' && path.startsWith('yt:') ? path.slice(3) : ''
}

/** Test seam: drop any cached SSE connection. */
export function __resetTransport() {
  closeSse()
  handlers.clear()
  sseFailures = 0
}
