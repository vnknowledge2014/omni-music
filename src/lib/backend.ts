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
import { isDesktopOnly, getDesktopOnlyMessage } from './hostCapabilities'
import { safeLocalGet, safeLocalRemove, safeLocalSet } from './storage'
import { safeRandomUuid } from './uuid'
import {
  GapClient,
  GapSdkError,
  buildGapBatchRequest,
  buildGapRequest,
  computePersistedSha256,
  extractGapEnvelopeError,
  type AgUiChatEvent,
  type AgUiChatInput,
  type GapBatchCallItem,
  type GapGraphqlEnvelope,
} from './gapClient'
import {
  normalizeClarificationPayload,
  type ChatClarification,
} from './chatClarification'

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
  const override = safeLocalGet('omni_server_url')
  if (override) return override.replace(/\/$/, '')
  if (typeof location !== 'undefined') return location.origin
  return 'http://127.0.0.1:37711'
}

const PENDING_ROOM_KEY = 'omni_pending_room_id'
const FALLBACK_INVITE_TOKEN_KEY = 'omni_fallback_invite_token'
let memPendingRoomId: string | null = null
let memFallbackInviteToken: string | null = null

function readSessionValue(key: string): string | null {
  try {
    if (typeof sessionStorage !== 'undefined') {
      return sessionStorage.getItem(key)
    }
  } catch {}
  if (key === PENDING_ROOM_KEY) return memPendingRoomId
  if (key === FALLBACK_INVITE_TOKEN_KEY) return memFallbackInviteToken
  return null
}

function writeSessionValue(key: string, val: string | null) {
  if (key === PENDING_ROOM_KEY) memPendingRoomId = val
  if (key === FALLBACK_INVITE_TOKEN_KEY) memFallbackInviteToken = val
  try {
    if (typeof sessionStorage !== 'undefined') {
      if (val) sessionStorage.setItem(key, val)
      else sessionStorage.removeItem(key)
    }
  } catch {}
}

/**
 * Capture `?token=` and `?room=` query parameters from the browser address bar
 * on initial load before stripping them from `location.href`.
 *
 * When a room invite URL carries BOTH `?token=<guestToken>&room=<roomId>` and
 * the browser already holds an admin/paired `omni_server_token`, we preserve the
 * existing higher-privilege token and keep `guestToken` only as a one-shot
 * fallback if the existing token 401s.
 */
function captureUrlInviteParams() {
  if (typeof location === 'undefined' || !location.search) return
  const params = new URLSearchParams(location.search)
  const fromToken = params.get('token')?.trim() || ''
  const fromRoom = params.get('room')?.trim() || ''
  if (!fromToken && !fromRoom) return

  if (fromRoom) {
    writeSessionValue(PENDING_ROOM_KEY, fromRoom)
  }

  if (fromToken) {
    const existing = safeLocalGet('omni_server_token')
    if (fromRoom && existing && existing !== fromToken) {
      writeSessionValue(FALLBACK_INVITE_TOKEN_KEY, fromToken)
    } else {
      safeLocalSet('omni_server_token', fromToken)
      writeSessionValue(FALLBACK_INVITE_TOKEN_KEY, null)
    }
  }

  try {
    const clean = new URL(location.href)
    clean.searchParams.delete('token')
    clean.searchParams.delete('room')
    history.replaceState(null, '', clean.toString())
  } catch {
    /* history API unavailable — parameters are captured either way */
  }
}

export function peekPendingRoomId(): string | null {
  captureUrlInviteParams()
  const v = readSessionValue(PENDING_ROOM_KEY)?.trim()
  return v || null
}

export function consumePendingRoomId(): string | null {
  const v = peekPendingRoomId()
  writeSessionValue(PENDING_ROOM_KEY, null)
  return v
}

export function setPendingRoomId(roomId: string | null) {
  const trimmed = roomId?.trim() || null
  writeSessionValue(PENDING_ROOM_KEY, trimmed)
}

/**
 * Extract a room ID from a pasted share URL (`https://.../?room=<id>`,
 * `omnimusic://room/<id>`, `omnimusic://?room=<id>`) or return `null` when the
 * input is not a room link.
 */
export function parseRoomIdFromInput(raw: string): string | null {
  const trimmed = raw.trim()
  if (!trimmed) return null
  if (/^(https?:\/\/|omnimusic:\/\/)/i.test(trimmed)) {
    try {
      const url = new URL(trimmed)
      const qRoom = url.searchParams.get('room')?.trim()
      if (qRoom) return qRoom
      if (url.protocol.startsWith('omnimusic')) {
        const hostPart = url.hostname?.trim()
        const pathParts = url.pathname.split('/').filter(Boolean)
        if (hostPart === 'room' && pathParts[0]) return decodeURIComponent(pathParts[0])
        if (pathParts[0] === 'room' && pathParts[1]) return decodeURIComponent(pathParts[1])
      } else {
        const pathParts = url.pathname.split('/').filter(Boolean)
        const roomIdx = pathParts.indexOf('room')
        if (roomIdx >= 0 && pathParts[roomIdx + 1]) {
          return decodeURIComponent(pathParts[roomIdx + 1])
        }
      }
      if (url.hash) {
        const hashParams = new URLSearchParams(url.hash.replace(/^#/, ''))
        const hRoom = hashParams.get('room')?.trim()
        if (hRoom) return hRoom
      }
    } catch {
      return null
    }
  }
  return null
}

/** Bearer token for the HTTP API. Never needed in the Tauri host. */
export function authToken(): string {
  captureUrlInviteParams()
  return safeLocalGet('omni_server_token') || ''
}

export function setAuthToken(token: string) {
  const prev = safeLocalGet('omni_server_token') || ''
  safeLocalSet('omni_server_token', token)
  authFailurePending = false
  sseFailures = 0
  if (prev !== token) {
    sseHasOpenedOnce = false
    sseNeedsReconnectResync = false
    resignLeadershipAndClose()
    if (handlers.size > 0 && !isTauri()) {
      ensureSse()
    }
  }
  if (typeof window !== 'undefined') {
    window.dispatchEvent(new CustomEvent(AUTH_TOKEN_CHANGED_EVENT))
  }
}

export function clearAuthToken() {
  safeLocalRemove('omni_server_token')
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
export const AUTH_TOKEN_CHANGED_EVENT = 'omni-auth-token-changed'
let authFailurePending = false

/**
 * Consume an unacknowledged auth failure that fired before `App.svelte` mounted
 * its `AUTH_FAILED_EVENT` listener (e.g. if a sibling startup call hit 401 first).
 */
export function consumePendingAuthFailure(): boolean {
  const pending = authFailurePending
  authFailurePending = false
  return pending
}

function signalAuthFailure(failedToken?: string, broadcastToPeers = true): boolean {
  const current = authToken()
  // If a sibling concurrent request already promoted a newer token while
  // `failedToken` was in flight, keep the newer token and let the caller retry.
  if (failedToken !== undefined && current && current !== failedToken) {
    return true
  }
  const fallbackInvite = readSessionValue(FALLBACK_INVITE_TOKEN_KEY)
  if (fallbackInvite && fallbackInvite !== current) {
    writeSessionValue(FALLBACK_INVITE_TOKEN_KEY, null)
    safeLocalSet('omni_server_token', fallbackInvite)
    authFailurePending = false
    sseFailures = 0
    sseHasOpenedOnce = false
    sseNeedsReconnectResync = false
    closeSse()
    ensureSse()
    if (typeof window !== 'undefined') {
      window.dispatchEvent(new CustomEvent(AUTH_TOKEN_CHANGED_EVENT))
    }
    return true
  }
  clearAuthToken()
  authFailurePending = true
  sseHasOpenedOnce = false
  sseNeedsReconnectResync = false
  closeSse()
  if (broadcastToPeers && current) {
    postSseChannelMessage({ type: 'auth-failed', sender: tabId, token: current })
  }
  if (typeof window !== 'undefined') {
    window.dispatchEvent(new CustomEvent(AUTH_FAILED_EVENT))
  }
  return false
}

/** Raised when the HTTP transport gets a non-2xx response or times out. */
export class BackendError extends Error {
  constructor(
    message: string,
    readonly status?: number,
  ) {
    super(message)
    this.name = 'BackendError'
  }
}

const DEFAULT_HTTP_COMMAND_TIMEOUT_MS = 12_000
const LONG_RUNNING_HTTP_COMMANDS = new Set([
  'agent_chat',
  'align_lyrics_with_ai',
  'analyze_track',
  'analyze_eq',
  'convert_stream_to_download',
  'download_youtube',
  'fetch_lyrics',
  'fix_metadata',
  'global_search',
  'insert_stream_track',
  'process_download_followup',
  'scan_folder',
  'search_youtube',
  'youtube_mix',
  'youtube_playlist',
])

function isRoomMembershipError(msg: string): boolean {
  return /not a member of room|not in room|room member token/i.test(msg)
}

async function executeGapHttp(
  opLabel: string,
  payload: {
    query: string
    operationName: string
    variables: Record<string, unknown>
    idempotencyKey?: string
  },
  timeoutMs: number,
): Promise<unknown> {
  const executeAttempt = async (): Promise<{ usedToken: string; res: Response }> => {
    const usedToken = authToken()
    const controller =
      timeoutMs > 0 && typeof AbortController !== 'undefined' ? new AbortController() : null
    let didTimeout = false
    const timer =
      controller !== null
        ? setTimeout(() => {
            didTimeout = true
            controller.abort()
          }, timeoutMs)
        : null

    try {
      const res = await fetch(`${apiBaseUrl()}/graphql?op=${encodeURIComponent(opLabel)}`, {
        method: 'POST',
        headers: {
          'Content-Type': 'application/json',
          ...(usedToken ? { Authorization: `Bearer ${usedToken}` } : {}),
          ...(payload.idempotencyKey ? { 'Idempotency-Key': payload.idempotencyKey } : {}),
        },
        body: JSON.stringify({
          query: payload.query,
          operationName: payload.operationName,
          variables: payload.variables,
        }),
        ...(controller ? { signal: controller.signal } : {}),
      })
      return { usedToken, res }
    } catch (err: any) {
      if (didTimeout || err?.name === 'AbortError') {
        throw new BackendError(
          `Request timed out after ${Math.round(timeoutMs / 1000)}s waiting for host`,
          408,
        )
      }
      throw err
    } finally {
      if (timer !== null) clearTimeout(timer)
    }
  }

  let { usedToken, res } = await executeAttempt()
  if (res.status === 401) {
    let previewDetail = ''
    try {
      if (typeof res.clone === 'function') {
        const previewBody = await res.clone().json()
        const previewErr = extractGapEnvelopeError(previewBody, res.status)
        previewDetail =
          previewErr?.message ||
          (previewBody && typeof previewBody.error === 'string' ? previewBody.error : '')
      }
    } catch {
      /* non-JSON error body */
    }
    if (!isRoomMembershipError(previewDetail) && signalAuthFailure(usedToken)) {
      // Either a stale local token was swapped for the shared room invite's fallback `?token=`,
      // or a sibling concurrent request already promoted a newer token while in flight.
      ;({ usedToken, res } = await executeAttempt())
    }
  }

  if (!res.ok) {
    let detail = `HTTP ${res.status}`
    let effectiveStatus = res.status
    try {
      const body = await res.json()
      const gapErr = extractGapEnvelopeError(body, res.status)
      if (gapErr) {
        detail = gapErr.message
        effectiveStatus = gapErr.status
      } else if (body && typeof body.error === 'string') {
        detail = body.error
      }
    } catch {
      /* non-JSON error body */
    }
    if (
      (res.status === 401 || effectiveStatus === 401) &&
      !isRoomMembershipError(detail)
    ) {
      // A stale or absent token must not surface as "0 tracks" — tell the app.
      signalAuthFailure(usedToken)
    }
    throw new BackendError(detail, effectiveStatus)
  }

  sseFailures = 0
  if (!isTauri()) {
    ensureSse()
  }

  if (res.status === 204) return undefined

  const body = (await res.json()) as GapGraphqlEnvelope<Record<string, unknown>> | null
  const gapErr = extractGapEnvelopeError(body, 400)
  if (
    gapErr &&
    (!body?.data ||
      (opLabel !== 'batch' && (body.data.res === undefined || body.data.res === null)))
  ) {
    if (gapErr.status === 401 && !isRoomMembershipError(gapErr.message)) {
      signalAuthFailure(usedToken)
    }
    throw new BackendError(gapErr.message, gapErr.status)
  }

  return body
}

/**
 * Invoke a backend command over Graph Agent Protocol (GAP-QL).
 *
 * - Inside Tauri WebView: executes via `gap_execute` IPC.
 * - In Browser/LAN/Tunnel: sends GAP-QL `POST /graphql?op=<cmd>`.
 */
export async function call<T = unknown>(
  cmd: string,
  args?: Record<string, unknown>,
): Promise<T> {
  const gapReq = buildGapRequest(cmd, args)

  if (isTauri()) {
    const envelope = await tauriInvoke<GapGraphqlEnvelope<Record<string, unknown>>>(
      'gap_execute',
      {
        query: gapReq.query,
        operationName: gapReq.operationName,
        variables: gapReq.variables,
        ...(gapReq.idempotencyKey ? { idempotencyKey: gapReq.idempotencyKey } : {}),
      },
    )
    const gapErr = extractGapEnvelopeError(envelope)
    if (gapErr) {
      throw new BackendError(gapErr.message, gapErr.status)
    }
    if (envelope && typeof envelope === 'object' && 'data' in envelope) {
      return gapReq.normalizeResult(envelope.data?.res) as T
    }
    return envelope as T
  }

  if (isDesktopOnly(cmd)) {
    throw new BackendError(getDesktopOnlyMessage(), 403)
  }

  const timeoutMs = LONG_RUNNING_HTTP_COMMANDS.has(cmd) ? 0 : DEFAULT_HTTP_COMMAND_TIMEOUT_MS
  const body = await executeGapHttp(cmd, gapReq, timeoutMs)
  if (body === undefined) return undefined as T
  if (body && typeof body === 'object' && 'data' in (body as Record<string, unknown>)) {
    return gapReq.normalizeResult((body as GapGraphqlEnvelope).data?.res) as T
  }
  return body as T
}

/**
 * Execute multiple read-only commands in a single aliased GAP-QL GraphQL request.
 */
export async function callBatch<T extends unknown[] = unknown[]>(
  calls: readonly GapBatchCallItem[],
): Promise<T> {
  if (calls.length === 0) return [] as unknown as T
  const batchReq = buildGapBatchRequest(calls)

  if (isTauri()) {
    const envelope = await tauriInvoke<GapGraphqlEnvelope<Record<string, unknown>>>(
      'gap_execute',
      {
        query: batchReq.query,
        operationName: batchReq.operationName,
        variables: batchReq.variables,
      },
    )
    const gapErr = extractGapEnvelopeError(envelope)
    if (gapErr) {
      throw new BackendError(gapErr.message, gapErr.status)
    }
    return batchReq.extractResults(envelope?.data) as T
  }

  for (const item of calls) {
    if (isDesktopOnly(item.cmd)) {
      throw new BackendError(getDesktopOnlyMessage(), 403)
    }
  }

  const hasLongRunning = calls.some((item) => LONG_RUNNING_HTTP_COMMANDS.has(item.cmd))
  const timeoutMs = hasLongRunning ? 0 : DEFAULT_HTTP_COMMAND_TIMEOUT_MS
  const body = (await executeGapHttp('batch', batchReq, timeoutMs)) as
    | GapGraphqlEnvelope<Record<string, unknown>>
    | undefined
  return batchReq.extractResults(body?.data) as T
}

export interface FederationStatus {
  inbound_enabled: boolean
  node_id: string
  max_hops: number
  http_path: string
  grpc_path: string
  peer_token_configured: boolean
  peer_token?: string | null
  local_ipc_enabled?: boolean
  local_ipc_endpoint?: string | null
  ngc_peer_uds_enabled?: boolean
  ngc_peer_uds_endpoint?: string | null
  offline_lan_enabled?: boolean
  offline_lan_endpoint?: string | null
  offline_lan_node_id?: string | null
  offline_lan_fingerprint?: string | null
  offline_lan_paired_peers?: number
  a2a_pqc_signed?: boolean
}

/** Query current GAP Child-Node Federation status (desktop host only). */
export function getFederationStatus(): Promise<FederationStatus> {
  return call<FederationStatus>('get_federation_status')
}

/** Toggle inbound GAP Child-Node Federation (`/gap/ngc/v1/*`, `/gap.ngc.v1.Connector/*`). */
export function setFederationInboundEnabled(enabled: boolean): Promise<FederationStatus> {
  return call<FederationStatus>('set_federation_inbound_enabled', { enabled })
}

/** Rotate the inbound GAP Child-Node Federation peer bearer token. */
export function rotateFederationPeerToken(): Promise<FederationStatus> {
  return call<FederationStatus>('rotate_federation_peer_token')
}

// ── Events ───────────────────────────────────────────────────────────

const SSE_CHANNEL_NAME = 'omni_sse_v1'
const SSE_LEADER_KEY = 'omni_sse_leader_v1'
const SSE_LEADER_LEASE_MS = 4_000
const SSE_LEADER_RENEW_MS = 1_500
const SSE_HIDDEN_GRACE_MS = 1_000

interface SseLeaderLease {
  tabId: string
  url: string
  hidden: boolean
  expiresAt: number
}

type SseChannelMessage =
  | { type: 'sse-event'; sender: string; url: string; event: string; payload: unknown }
  | { type: 'want-branches'; sender: string; url: string; branches: GapSubscriptionBranch[] }
  | { type: 'leader-hello'; sender: string; url: string; hidden: boolean }
  | { type: 'leader-bye'; sender: string; url: string }
  | { type: 'auth-failed'; sender: string; token: string }

type GapSubscriptionBranch = 'library' | 'sync' | 'rooms' | 'media'

const LIBRARY_EVENTS = new Set([
  'library-updated',
  'playlists_changed',
  'playlist-updated',
  'favorites-updated',
  'metadata_fixed',
  'audio-library-updated',
  'library-folders-changed',
  'custom_presets_changed',
  'agent-favorite-toggled',
  'apply-lyrics',
  'lyrics-updated',
  'fingerprint-progress',
  'shazam-state',
])

const SYNC_EVENTS = new Set([
  'playback-state',
  'playback-remote-command',
  'agent-audio-eq',
  'agent-playback-control',
  'agent-queue-control',
  'agent-device-control',
  'agent-navigate',
  'agent-sleep-timer',
  'agent-settings',
  'agent-memories-changed',
  'agent-chat-sessions-changed',
  'system-settings-changed',
  'agent-mini-player',
  'agent-tool-status',
  'omni-agent-turn-meta',
  'agent-external-chat-turn',
  'omni-agent-system-response',
  'omni-client-playback',
  'omni-client-queue',
  'omni-client-navigate',
  'omni-client-sleep-timer',
])

const MEDIA_EVENTS = new Set([
  'download_progress',
  'download-progress',
  'download-complete',
  'download-error',
  'agent-download-finished',
  'gap_task_progress',
  'stream-progress',
  'stream-buffered',
  'stream-upgrade-available',
  'agent-download',
  'agent-ai-sync-lyrics',
])

const HOST_LOCAL_EVENTS = new Set([
  'audio-ended',
  'audio-position',
  'audio-duration',
  'audio-error',
  'room-audio-position',
  'room-audio-ended',
  'room-audio-duration',
  'room-audio-error',
  'os-media-play',
  'os-media-pause',
  'os-media-toggle',
  'os-media-next',
  'os-media-prev',
  'fix-metadata-progress',
  'agent-confirm-destructive',
  'agent-chat-delta',
  'shazam-agent-result',
  'shazam-level',
  'sse-resync',
  'sse-lagged',
])

const SUBSCRIPTION_QUERIES: Record<GapSubscriptionBranch, { operationName: string; query: string }> = {
  library: {
    operationName: 'LibraryEvents',
    query:
      'subscription LibraryEvents { res: libraryUpdated { event playlist_id track_id detail timestamp_ms } }',
  },
  sync: {
    operationName: 'SyncEvents',
    query:
      'subscription SyncEvents { res: playbackStateChanged { event device_id target_device_id command action tab minutes value payload_json timestamp_ms } }',
  },
  rooms: {
    operationName: 'RoomEvents',
    query:
      'subscription RoomEvents { res: roomEvents { event roomId room_id device_id role is_playing position_seconds volume report_count payload_json timestamp_ms } }',
  },
  media: {
    operationName: 'MediaEvents',
    query:
      'subscription MediaEvents { res: downloadProgress { event phase percent title error taskId payload_json timestamp_ms } }',
  },
}

function eventBranchFor(eventName: string): GapSubscriptionBranch | null {
  if (HOST_LOCAL_EVENTS.has(eventName) || eventName.startsWith('room-audio-')) {
    return null
  }
  if (eventName.startsWith('room-') || eventName === 'agent-room-action') {
    return 'rooms'
  }
  if (LIBRARY_EVENTS.has(eventName)) return 'library'
  if (SYNC_EVENTS.has(eventName)) return 'sync'
  if (MEDIA_EVENTS.has(eventName)) return 'media'
  return null
}

const peerWantedBranches = new Map<string, Set<GapSubscriptionBranch>>()

function desiredBranches(): GapSubscriptionBranch[] {
  const out = new Set<GapSubscriptionBranch>()
  for (const ev of handlers.keys()) {
    const branch = eventBranchFor(ev)
    if (branch) out.add(branch)
  }
  for (const peerSet of peerWantedBranches.values()) {
    for (const branch of peerSet) out.add(branch)
  }
  return Array.from(out)
}

function parseMaybeJson(raw: unknown): unknown {
  if (typeof raw !== 'string') return raw
  const trimmed = raw.trim()
  if (!trimmed) return raw
  try {
    return JSON.parse(trimmed)
  } catch {
    return raw
  }
}

function extractBranchEvent(
  branch: GapSubscriptionBranch,
  record: Record<string, unknown>,
): { event: string; payload: unknown } | null {
  const evName = typeof record.event === 'string' ? record.event : ''
  if (!evName) return null

  if (typeof record.payload_json === 'string' && record.payload_json.length > 0) {
    return { event: evName, payload: parseMaybeJson(record.payload_json) }
  }

  if (branch === 'library') {
    const detail = typeof record.detail === 'string' ? record.detail : undefined
    const playlistId = typeof record.playlist_id === 'string' ? record.playlist_id : undefined
    const trackId = typeof record.track_id === 'string' ? record.track_id : undefined
    if (detail !== undefined) {
      if (evName === 'shazam-state' || (playlistId !== undefined && detail === playlistId)) {
        return { event: evName, payload: detail }
      }
      if (detail.startsWith('{') || detail.startsWith('[') || detail.startsWith('"')) {
        return { event: evName, payload: parseMaybeJson(detail) }
      }
      return { event: evName, payload: detail }
    }
    if (playlistId !== undefined) return { event: evName, payload: playlistId }
    if (trackId !== undefined) return { event: evName, payload: { track_id: trackId } }
    return { event: evName, payload: null }
  }

  if (branch === 'sync') {
    if (record.snapshot !== undefined && record.snapshot !== null) {
      return { event: evName, payload: record.snapshot }
    }
    const reconstructed: Record<string, unknown> = {}
    for (const k of ['device_id', 'target_device_id', 'command', 'action', 'tab', 'minutes', 'value']) {
      if (record[k] !== undefined && record[k] !== null) {
        reconstructed[k] = record[k]
      }
    }
    return { event: evName, payload: reconstructed }
  }

  if (record.payload !== undefined && record.payload !== null) {
    return { event: evName, payload: record.payload }
  }

  const fallback: Record<string, unknown> = {}
  for (const [k, v] of Object.entries(record)) {
    if (k !== 'event' && k !== 'payload_json' && k !== 'timestamp_ms' && v !== undefined && v !== null) {
      fallback[k] = v
    }
  }
  return { event: evName, payload: Object.keys(fallback).length > 0 ? fallback : null }
}

/** Shared GAP subscription streams, held by at most one elected browser tab per origin. */
let tabId = safeRandomUuid()
const activeStreams = new Map<GapSubscriptionBranch, AbortController>()
let streamEpoch = 0
let sseActiveUrl: string | null = null
let sseChannel: BroadcastChannel | null = null
let sseLeaderTimer: ReturnType<typeof setInterval> | null = null
let sseFollowerElectionTimer: ReturnType<typeof setTimeout> | null = null
let sseTieCheckTimer: ReturnType<typeof setTimeout> | null = null
let sseHideTimer: ReturnType<typeof setTimeout> | null = null
let sseSuspendedWhileHidden = false
const sseKeepAliveSources = new Set<string>()
const handlers = new Map<string, Set<(e: BackendEvent<unknown>) => void>>()

/** Consecutive failed subscription streams; used for exponential backoff. */
let sseFailures = 0
let sseHasOpenedOnce = false
let sseNeedsReconnectResync = false
let sseReconnectTimer: ReturnType<typeof setTimeout> | null = null
let sseRecoveryAttached = false

function isPageHidden(): boolean {
  return typeof document !== 'undefined' && document.visibilityState === 'hidden'
}

function shouldHoldSse(): boolean {
  return !isPageHidden() || sseKeepAliveSources.size > 0
}

function currentSseUrl(): string | null {
  const token = authToken()
  if (!token) return null
  const tokenDigest = computePersistedSha256(token).slice(0, 16)
  return `${apiBaseUrl()}/graphql/stream#t=${tokenDigest}`
}

function emitLocalEvent(event: string, payload: unknown) {
  const set = handlers.get(event)
  if (set) {
    for (const h of set) h({ payload })
  }
  if (event === 'sse-lagged') {
    const resyncSet = handlers.get('sse-resync')
    if (resyncSet) {
      for (const h of resyncSet) h({ payload: payload ?? { reason: 'lagged' } })
    }
  }
}

function readLeaderLease(): SseLeaderLease | null {
  const raw = safeLocalGet(SSE_LEADER_KEY)
  if (!raw) return null
  try {
    const parsed = JSON.parse(raw) as Partial<SseLeaderLease>
    if (
      typeof parsed.tabId === 'string' &&
      typeof parsed.url === 'string' &&
      typeof parsed.expiresAt === 'number'
    ) {
      return {
        tabId: parsed.tabId,
        url: parsed.url,
        hidden: Boolean(parsed.hidden),
        expiresAt: parsed.expiresAt,
      }
    }
  } catch {
    /* ignore malformed lease */
  }
  return null
}

function writeLeaderLease(url: string) {
  const lease: SseLeaderLease = {
    tabId,
    url,
    hidden: isPageHidden(),
    expiresAt: Date.now() + SSE_LEADER_LEASE_MS,
  }
  safeLocalSet(SSE_LEADER_KEY, JSON.stringify(lease))
}

function clearOwnLeaderLease() {
  const lease = readLeaderLease()
  if (lease && lease.tabId === tabId) {
    safeLocalRemove(SSE_LEADER_KEY)
  }
}

function isForeignActiveLeader(lease: SseLeaderLease | null, url: string, now = Date.now()): boolean {
  if (!lease || lease.tabId === tabId || lease.url !== url || lease.expiresAt <= now) {
    return false
  }
  // An active visible tab always supersedes a hidden background-playing leader so
  // the user's foreground tab holds the canonical SSE socket.
  if (lease.hidden && !isPageHidden()) {
    return false
  }
  return true
}

function clearSseTimers() {
  if (sseReconnectTimer) {
    clearTimeout(sseReconnectTimer)
    sseReconnectTimer = null
  }
  if (sseFollowerElectionTimer) {
    clearTimeout(sseFollowerElectionTimer)
    sseFollowerElectionTimer = null
  }
  if (sseTieCheckTimer) {
    clearTimeout(sseTieCheckTimer)
    sseTieCheckTimer = null
  }
  if (sseLeaderTimer) {
    clearInterval(sseLeaderTimer)
    sseLeaderTimer = null
  }
}

function closeLocalSseOnly() {
  if (sseTieCheckTimer) {
    clearTimeout(sseTieCheckTimer)
    sseTieCheckTimer = null
  }
  streamEpoch += 1
  for (const ctrl of activeStreams.values()) {
    try {
      ctrl.abort()
    } catch {
      /* ignore abort errors */
    }
  }
  activeStreams.clear()
  sseActiveUrl = null
}

function postSseChannelMessage(msg: SseChannelMessage) {
  const ch = sseChannel
  if (!ch) return
  try {
    ch.postMessage(msg)
  } catch {
    /* channel already closed or non-cloneable payload */
  }
}

function closeSseChannel() {
  if (!sseChannel) return
  try {
    sseChannel.close()
  } catch {
    /* ignore */
  }
  sseChannel = null
}

function scheduleJitteredFollowerElection() {
  if (sseFollowerElectionTimer || activeStreams.size > 0 || !shouldHoldSse()) return
  const delay = 15 + Math.floor(Math.random() * 35)
  sseFollowerElectionTimer = setTimeout(() => {
    sseFollowerElectionTimer = null
    if (activeStreams.size === 0 && shouldHoldSse()) {
      ensureSse()
    }
  }, delay)
}

function ensureSseChannel() {
  if (sseChannel || isTauri() || typeof BroadcastChannel === 'undefined') return
  try {
    const ch = new BroadcastChannel(SSE_CHANNEL_NAME)
    ch.onmessage = (ev: MessageEvent<SseChannelMessage>) => {
      const msg = ev.data
      if (!msg || typeof msg !== 'object' || msg.sender === tabId) return
      const url = currentSseUrl()
      if (msg.type === 'sse-event') {
        if (url && msg.url === url) {
          sseHasOpenedOnce = true
          emitLocalEvent(msg.event, msg.payload)
        }
      } else if (msg.type === 'want-branches') {
        if (url && msg.url === url && Array.isArray(msg.branches)) {
          if (msg.branches.length === 0) {
            peerWantedBranches.delete(msg.sender)
          } else {
            peerWantedBranches.set(msg.sender, new Set(msg.branches))
          }
          if (activeStreams.size > 0) {
            ensureSse()
          }
        }
      } else if (msg.type === 'leader-hello') {
        if (
          activeStreams.size > 0 &&
          url &&
          msg.url === url &&
          isForeignActiveLeader(readLeaderLease(), url)
        ) {
          closeLocalSseOnly()
        }
      } else if (msg.type === 'leader-bye') {
        if (
          url &&
          msg.url === url &&
          activeStreams.size === 0 &&
          shouldHoldSse() &&
          (handlers.size > 0 || sseHasOpenedOnce)
        ) {
          scheduleJitteredFollowerElection()
        }
      } else if (msg.type === 'auth-failed') {
        if (msg.token && msg.token === authToken()) {
          signalAuthFailure(msg.token, false)
        }
      }
    }
    sseChannel = ch
  } catch {
    /* BroadcastChannel blocked or unavailable */
  }
}

function startLeaderTimer(url: string) {
  if (sseLeaderTimer) return
  // Only run lease maintenance when tab coordination storage/channel exists and we
  // actually have active listeners or an open stream.
  if (typeof localStorage === 'undefined' && typeof BroadcastChannel === 'undefined') return
  sseLeaderTimer = setInterval(() => {
    const activeUrl = currentSseUrl()
    if (!activeUrl || activeUrl !== url || (activeStreams.size === 0 && desiredBranches().length === 0)) {
      clearSseTimers()
      return
    }
    if (activeStreams.size > 0) {
      if (!shouldHoldSse()) {
        suspendSseForBackground(true)
        return
      }
      const lease = readLeaderLease()
      if (isForeignActiveLeader(lease, activeUrl)) {
        closeLocalSseOnly()
        return
      }
      writeLeaderLease(activeUrl)
    } else if (shouldHoldSse() && desiredBranches().length > 0) {
      const lease = readLeaderLease()
      if (!isForeignActiveLeader(lease, activeUrl)) {
        ensureSse()
      }
    }
  }, SSE_LEADER_RENEW_MS)
}

function resignLeadershipAndClose() {
  const prevUrl = sseActiveUrl ?? currentSseUrl()
  clearSseTimers()
  closeLocalSseOnly()
  const hadLease = readLeaderLease()?.tabId === tabId
  clearOwnLeaderLease()
  if (hadLease && prevUrl) {
    postSseChannelMessage({ type: 'leader-bye', sender: tabId, url: prevUrl })
  }
}

function suspendSseForBackground(force = false) {
  if (sseHideTimer) {
    clearTimeout(sseHideTimer)
    sseHideTimer = null
  }
  if (!force && (sseKeepAliveSources.size > 0 || !isPageHidden())) {
    return
  }
  if (activeStreams.size > 0 || sseLeaderTimer || readLeaderLease()?.tabId === tabId) {
    sseSuspendedWhileHidden = true
    resignLeadershipAndClose()
  }
}

function handleWakeFromBackgroundOrOffline() {
  if (isPageHidden() && sseKeepAliveSources.size === 0) return
  if (sseHideTimer) {
    clearTimeout(sseHideTimer)
    sseHideTimer = null
  }
  const wasSuspended = sseSuspendedWhileHidden
  sseSuspendedWhileHidden = false
  reconnectSseNow()
  if (wasSuspended && handlers.size > 0 && authToken()) {
    emitLocalEvent('sse-resync', { reason: 'visible' })
  }
}

function handleVisibilityChange() {
  if (isPageHidden()) {
    if (sseKeepAliveSources.size > 0) return
    if (sseHideTimer) clearTimeout(sseHideTimer)
    sseHideTimer = setTimeout(() => {
      sseHideTimer = null
      suspendSseForBackground(false)
    }, SSE_HIDDEN_GRACE_MS)
  } else {
    handleWakeFromBackgroundOrOffline()
  }
}

function handleFreeze() {
  sseSuspendedWhileHidden = true
  resignLeadershipAndClose()
}

function handlePageHide(ev?: Event) {
  sseSuspendedWhileHidden = true
  resignLeadershipAndClose()
  const persisted = Boolean((ev as PageTransitionEvent | undefined)?.persisted)
  if (!persisted) {
    closeSseChannel()
  }
}

function handleStorageLeaseChange(ev: StorageEvent) {
  if (ev.key !== SSE_LEADER_KEY) return
  const url = currentSseUrl()
  if (!url) return
  if (activeStreams.size > 0 && isForeignActiveLeader(readLeaderLease(), url)) {
    closeLocalSseOnly()
  } else if (
    !ev.newValue &&
    activeStreams.size === 0 &&
    shouldHoldSse() &&
    (desiredBranches().length > 0 || sseHasOpenedOnce)
  ) {
    scheduleJitteredFollowerElection()
  }
}

export function reconnectSseNow() {
  if (isTauri() || !authToken()) return
  if (sseReconnectTimer) {
    clearTimeout(sseReconnectTimer)
    sseReconnectTimer = null
  }
  sseFailures = 0
  if (activeStreams.size === 0 && (desiredBranches().length > 0 || sseSuspendedWhileHidden)) {
    ensureSse()
  }
}

/** Keep GAP subscriptions alive while the tab is hidden (used during active background playback). */
export function setSseBackgroundKeepAlive(sourceId: string, active: boolean) {
  if (active) {
    sseKeepAliveSources.add(sourceId)
    if (sseHideTimer) {
      clearTimeout(sseHideTimer)
      sseHideTimer = null
    }
    if (
      !isTauri() &&
      (sseSuspendedWhileHidden || (activeStreams.size === 0 && desiredBranches().length > 0))
    ) {
      sseSuspendedWhileHidden = false
      ensureSse()
    }
  } else {
    sseKeepAliveSources.delete(sourceId)
    if (isPageHidden() && sseKeepAliveSources.size === 0) {
      if (sseHideTimer) clearTimeout(sseHideTimer)
      sseHideTimer = setTimeout(() => {
        sseHideTimer = null
        suspendSseForBackground(false)
      }, SSE_HIDDEN_GRACE_MS)
    }
  }
}

/** Diagnostic/test helper: true when this tab currently holds an active GAP subscription stream. */
export function hasActiveSseConnection(): boolean {
  return activeStreams.size > 0
}

function attachSseRecoveryListeners() {
  if (sseRecoveryAttached || isTauri()) return
  sseRecoveryAttached = true
  if (typeof window !== 'undefined' && typeof window.addEventListener === 'function') {
    window.addEventListener('online', handleWakeFromBackgroundOrOffline)
    window.addEventListener('pageshow', handleWakeFromBackgroundOrOffline)
    window.addEventListener('focus', handleWakeFromBackgroundOrOffline)
    window.addEventListener('pagehide', handlePageHide)
    window.addEventListener('beforeunload', handlePageHide)
    window.addEventListener('storage', handleStorageLeaseChange)
  }
  if (typeof document !== 'undefined' && typeof document.addEventListener === 'function') {
    document.addEventListener('visibilitychange', handleVisibilityChange)
    document.addEventListener('freeze', handleFreeze)
    document.addEventListener('resume', handleWakeFromBackgroundOrOffline)
  }
}

function detachSseRecoveryListeners() {
  if (!sseRecoveryAttached) return
  sseRecoveryAttached = false
  if (typeof window !== 'undefined' && typeof window.removeEventListener === 'function') {
    window.removeEventListener('online', handleWakeFromBackgroundOrOffline)
    window.removeEventListener('pageshow', handleWakeFromBackgroundOrOffline)
    window.removeEventListener('focus', handleWakeFromBackgroundOrOffline)
    window.removeEventListener('pagehide', handlePageHide)
    window.removeEventListener('beforeunload', handlePageHide)
    window.removeEventListener('storage', handleStorageLeaseChange)
  }
  if (typeof document !== 'undefined' && typeof document.removeEventListener === 'function') {
    document.removeEventListener('visibilitychange', handleVisibilityChange)
    document.removeEventListener('freeze', handleFreeze)
    document.removeEventListener('resume', handleWakeFromBackgroundOrOffline)
  }
}

function handleStreamFailure(
  branch: GapSubscriptionBranch,
  ctrl: AbortController,
  epoch: number,
  token: string,
  err?: unknown,
  markResyncOnRecover = true,
) {
  if (ctrl.signal.aborted || streamEpoch !== epoch || activeStreams.get(branch) !== ctrl) {
    return
  }
  sseFailures += 1
  if (markResyncOnRecover) {
    sseNeedsReconnectResync = true
  }
  closeLocalSseOnly()
  const hadLease = readLeaderLease()?.tabId === tabId
  clearOwnLeaderLease()
  const url = currentSseUrl()
  if (hadLease && url) {
    postSseChannelMessage({ type: 'leader-bye', sender: tabId, url })
  }

  if (err instanceof GapSdkError && err.status === 401) {
    signalAuthFailure(token)
    return
  }

  const currentTok = authToken()
  if (!currentTok) return
  if (shouldHoldSse() && desiredBranches().length > 0) {
    const delay = Math.min(1000 * Math.pow(2, sseFailures - 1), 30000)
    if (sseReconnectTimer) clearTimeout(sseReconnectTimer)
    sseReconnectTimer = setTimeout(() => {
      sseReconnectTimer = null
      ensureSse()
    }, delay)
  }

  if (typeof fetch === 'function') {
    const gapReq = buildGapRequest('get_auth_info')
    void Promise.resolve(
      fetch(`${apiBaseUrl()}/graphql?op=get_auth_info`, {
        method: 'POST',
        headers: {
          'Content-Type': 'application/json',
          Authorization: `Bearer ${currentTok}`,
        },
        body: JSON.stringify({
          query: gapReq.query,
          operationName: gapReq.operationName,
          variables: gapReq.variables,
        }),
      }),
    )
      .then((res) => {
        if (res && res.status === 401) {
          signalAuthFailure(currentTok)
        }
      })
      .catch(() => {})
  }
}

async function runBranchSubscription(
  branch: GapSubscriptionBranch,
  url: string,
  token: string,
  ctrl: AbortController,
  epoch: number,
) {
  const client = new GapClient({ baseUrl: apiBaseUrl(), token })
  const spec = SUBSCRIPTION_QUERIES[branch]
  let openedAt = 0
  let receivedEvent = false
  try {
    for await (const frame of client.streamOperation<Record<string, unknown>>(
      spec.query,
      undefined,
      {
        operationName: spec.operationName,
        signal: ctrl.signal,
        onOpen: () => {
          if (ctrl.signal.aborted || streamEpoch !== epoch || activeStreams.get(branch) !== ctrl) {
            return
          }
          if (isForeignActiveLeader(readLeaderLease(), url)) {
            closeLocalSseOnly()
            return
          }
          openedAt = Date.now()
          writeLeaderLease(url)
          const shouldEmitResync = sseNeedsReconnectResync
          sseHasOpenedOnce = true
          sseNeedsReconnectResync = false
          if (shouldEmitResync) {
            sseFailures = 0
            emitLocalEvent('sse-resync', { reason: 'reconnect' })
          }
        },
      },
    )) {
      if (ctrl.signal.aborted || streamEpoch !== epoch || activeStreams.get(branch) !== ctrl) {
        return
      }
      if (frame.event === 'complete') {
        break
      }
      if (frame.event === 'error') {
        throw new GapSdkError(frame.rawData || 'GraphQL subscription stream error')
      }
      const resObj = frame.data?.data?.res
      if (!resObj || typeof resObj !== 'object') {
        if (frame.data?.errors?.length) {
          throw new GapSdkError(
            frame.data.errors[0]?.message || 'GraphQL subscription error',
          )
        }
        continue
      }
      const extracted = extractBranchEvent(branch, resObj as Record<string, unknown>)
      if (!extracted) continue
      receivedEvent = true
      sseFailures = 0
      if (branch === 'media' && extracted.event === 'metadata_fixed' && activeStreams.has('library')) {
        continue
      }
      emitLocalEvent(extracted.event, extracted.payload)
      postSseChannelMessage({
        type: 'sse-event',
        sender: tabId,
        url,
        event: extracted.event,
        payload: extracted.payload,
      })
    }
    const stableStream = receivedEvent || (openedAt > 0 && Date.now() - openedAt >= 2000)
    if (stableStream) {
      sseFailures = 0
    }
    handleStreamFailure(branch, ctrl, epoch, token, undefined, stableStream)
  } catch (err) {
    handleStreamFailure(branch, ctrl, epoch, token, err, true)
  }
}

function ensureSse() {
  if (isTauri() || typeof fetch !== 'function') return

  const token = authToken()
  if (!token) return
  const needed = desiredBranches()
  if (needed.length === 0) return

  attachSseRecoveryListeners()

  if (!shouldHoldSse()) {
    sseSuspendedWhileHidden = true
    return
  }

  if (sseReconnectTimer && sseFailures === 0) {
    clearTimeout(sseReconnectTimer)
    sseReconnectTimer = null
  }

  ensureSseChannel()
  const url = currentSseUrl()
  if (!url) return

  if (sseActiveUrl && sseActiveUrl !== url && activeStreams.size > 0) {
    resignLeadershipAndClose()
  }

  // Shared-stream leader election across same-origin tabs/Spaces: if another active
  // tab holds a valid lease for this host+token, stay as a BroadcastChannel follower
  // instead of opening duplicate HTTP/1.1 subscription streams.
  if (typeof localStorage !== 'undefined') {
    const existing = readLeaderLease()
    if (isForeignActiveLeader(existing, url)) {
      postSseChannelMessage({ type: 'want-branches', sender: tabId, url, branches: needed })
      startLeaderTimer(url)
      return
    }
    writeLeaderLease(url)
    postSseChannelMessage({ type: 'leader-hello', sender: tabId, url, hidden: isPageHidden() })
  }

  const neededSet = new Set<GapSubscriptionBranch>(needed)
  for (const [branch, ctrl] of activeStreams.entries()) {
    if (!neededSet.has(branch)) {
      try {
        ctrl.abort()
      } catch {
        /* ignore */
      }
      activeStreams.delete(branch)
    }
  }

  sseActiveUrl = url
  const epoch = streamEpoch
  for (const branch of needed) {
    if (activeStreams.has(branch)) continue
    if (typeof AbortController === 'undefined') return
    const ctrl = new AbortController()
    activeStreams.set(branch, ctrl)
    void runBranchSubscription(branch, url, token, ctrl, epoch)
  }

  startLeaderTimer(url)
  if (sseChannel || typeof localStorage !== 'undefined') {
    if (sseTieCheckTimer) clearTimeout(sseTieCheckTimer)
    sseTieCheckTimer = setTimeout(() => {
      sseTieCheckTimer = null
      if (activeStreams.size > 0 && isForeignActiveLeader(readLeaderLease(), url)) {
        closeLocalSseOnly()
      }
    }, 45)
  }
}

/** Drop the event streams, e.g. after the server rejected our token. */
function closeSse() {
  resignLeadershipAndClose()
}

export interface AgUiStreamCallbacks {
  onToolStart?: (toolName: string) => void
  onToolDone?: () => void
  onTextReset?: () => void
  onTextDelta?: (delta: string, accumulated: string) => void
  onMetaSource?: (source: 'llm' | 'system_one') => void
  onClarification?: (clarification: ChatClarification) => void
}

function normalizeChatSource(raw: unknown): 'llm' | 'system_one' | undefined {
  return raw === 'system_one' ? 'system_one' : raw === 'llm' ? 'llm' : undefined
}

/**
 * Stream an AI Librarian turn in Browser/LAN mode over `POST /ag-ui` SSE.
 * Handles `401` token rotation/fallback identically to `call()`.
 */
export async function streamAgUiChat(
  input: AgUiChatInput,
  callbacks: AgUiStreamCallbacks = {},
  signal?: AbortSignal,
): Promise<{ text: string; source: 'llm' | 'system_one'; clarification?: ChatClarification }> {
  const attempt = async (
    retryOnRecoveredToken: boolean,
  ): Promise<{ text: string; source: 'llm' | 'system_one'; clarification?: ChatClarification }> => {
    const token = authToken()
    const client = new GapClient({ baseUrl: apiBaseUrl(), token })
    let text = ''
    let source: 'llm' | 'system_one' = 'llm'
    let clarification: ChatClarification | undefined
    let runError: string | null = null
    let sawToolSinceText = false

    try {
      for await (const ev of client.streamAgUi(input, { signal })) {
        const metaSrc = normalizeChatSource(
          (ev.metadata as Record<string, unknown> | undefined)?.source,
        )
        if (metaSrc) {
          source = metaSrc
          callbacks.onMetaSource?.(metaSrc)
        }
        switch (ev.type) {
          case 'TOOL_CALL_START':
            if (text.length > 0) {
              sawToolSinceText = true
            }
            if (typeof ev.toolCallName === 'string' && ev.toolCallName) {
              callbacks.onToolStart?.(ev.toolCallName)
            }
            break
          case 'TOOL_CALL_END':
          case 'TOOL_CALL_RESULT':
            callbacks.onToolDone?.()
            break
          case 'TEXT_MESSAGE_START':
            if (sawToolSinceText || text.length > 0) {
              text = ''
              sawToolSinceText = false
              callbacks.onTextReset?.()
            }
            break
          case 'TEXT_MESSAGE_CONTENT':
            if (sawToolSinceText) {
              text = ''
              sawToolSinceText = false
              callbacks.onTextReset?.()
            }
            if (typeof ev.delta === 'string' && ev.delta.length > 0) {
              text += ev.delta
              callbacks.onTextDelta?.(ev.delta, text)
            }
            break
          case 'RUN_ERROR':
            if (typeof ev.message === 'string' && ev.message.trim()) {
              runError = ev.message
            } else {
              runError = 'Agent run failed'
            }
            break
          case 'RUN_FINISHED': {
            const res = ev.result as Record<string, unknown> | string | undefined
            const resSrc =
              typeof res === 'object' && res ? normalizeChatSource(res.source) : undefined
            if (resSrc) {
              source = resSrc
              callbacks.onMetaSource?.(resSrc)
            }
            if (typeof res === 'object' && res) {
              const metaObj = res.metadata as Record<string, unknown> | undefined
              const clar = normalizeClarificationPayload(metaObj?.clarification ?? res.clarification)
              if (clar && !clarification) {
                clarification = clar
                callbacks.onClarification?.(clar)
              }
            }
            if (!text && !runError) {
              if (typeof res === 'string' && res) {
                text = res
              } else if (res && typeof res === 'object' && typeof res.reply === 'string') {
                text = res.reply
              }
            }
            break
          }
          case 'CUSTOM':
            if (ev.name === 'agent-turn-meta' && ev.value && typeof ev.value === 'object') {
              const customSrc = normalizeChatSource((ev.value as Record<string, unknown>).source)
              if (customSrc) {
                source = customSrc
                callbacks.onMetaSource?.(customSrc)
              }
            } else if (ev.name === 'clarification_required' && ev.value && typeof ev.value === 'object') {
              const clar = normalizeClarificationPayload(ev.value)
              if (clar) {
                clarification = clar
                callbacks.onClarification?.(clar)
              }
            }
            break
        }
      }
    } catch (err) {
      if (err instanceof GapSdkError && err.status === 401) {
        if (retryOnRecoveredToken && signalAuthFailure(token)) {
          return attempt(false)
        }
        throw new Error('Unauthorized')
      }
      throw err
    }

    if (runError && (!text || sawToolSinceText)) {
      throw new Error(runError)
    }
    return clarification ? { text, source, clarification } : { text, source }
  }

  return attempt(true)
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

  const typed = handler as (e: BackendEvent<unknown>) => void
  let set = handlers.get(event)
  if (!set) {
    set = new Set()
    handlers.set(event, set)
  }
  set.add(typed)
  ensureSse()

  return () => {
    const s = handlers.get(event)
    if (!s) return
    s.delete(typed)
    if (s.size === 0) handlers.delete(event)
    const remaining = desiredBranches()
    if (handlers.size === 0 || remaining.length === 0) {
      resignLeadershipAndClose()
    } else {
      const remainingSet = new Set(remaining)
      for (const [branch, ctrl] of activeStreams.entries()) {
        if (!remainingSet.has(branch)) {
          try {
            ctrl.abort()
          } catch {
            /* ignore */
          }
          activeStreams.delete(branch)
        }
      }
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

export interface DecideAndResumeGapApprovalParams {
  taskId: string
  approvalId: string
  idempotencyKey?: string
  approve: boolean
  mutationQuery?: string
  mutationVariables?: Record<string, unknown>
  note?: string
}

/**
 * Decides a paused Desktop GAP `ApprovalGate` / Rule-of-Two task via `gap.decideApproval`,
 * and when approved with `mutationQuery`, immediately replays the original mutation with the
 * signed `approvalProof` and preserved `idempotencyKey` through `gap_execute`.
 */
export async function decideAndResumeGapApproval(
  params: DecideAndResumeGapApprovalParams,
): Promise<{ approved: boolean; envelope: GapGraphqlEnvelope<Record<string, unknown>> }> {
  if (!isTauri()) {
    throw new BackendError('Desktop only', 403)
  }
  const decideEnv = await tauriInvoke<GapGraphqlEnvelope<Record<string, unknown>>>(
    'gap_execute',
    {
      query:
        'mutation DecideGapApproval($taskId: ID!, $approvalId: ID!, $decision: ApprovalDecision!, $note: String) { gap { decideApproval(taskId: $taskId, approvalId: $approvalId, decision: $decision, note: $note) { id state } } }',
      operationName: 'DecideGapApproval',
      variables: {
        taskId: params.taskId,
        approvalId: params.approvalId,
        decision: params.approve ? 'APPROVE' : 'DENY',
        ...(params.note ? { note: params.note } : {}),
      },
    },
  )
  const decideErr = extractGapEnvelopeError(decideEnv)
  if (decideErr) {
    throw new BackendError(decideErr.message, decideErr.status)
  }
  if (!params.approve || !params.mutationQuery) {
    return { approved: false, envelope: decideEnv }
  }
  const gapExt = (decideEnv?.extensions as { gap?: Record<string, unknown> } | undefined)?.gap
  const approvalProof = gapExt?.approvalProof
  const resumeEnv = await tauriInvoke<GapGraphqlEnvelope<Record<string, unknown>>>(
    'gap_execute',
    {
      query: params.mutationQuery,
      variables: params.mutationVariables ?? {},
      extensions: {
        gap: {
          ...(approvalProof ? { approvalProof } : {}),
          ...(params.idempotencyKey ? { idempotencyKey: params.idempotencyKey } : {}),
        },
      },
      ...(params.idempotencyKey ? { idempotencyKey: params.idempotencyKey } : {}),
    },
  )
  const resumeErr = extractGapEnvelopeError(resumeEnv)
  if (resumeErr) {
    throw new BackendError(resumeErr.message, resumeErr.status)
  }
  return { approved: true, envelope: resumeEnv }
}

/** Test seam: drop any cached SSE connection and cross-tab lease state. */
export function __resetTransport() {
  if (sseHideTimer) {
    clearTimeout(sseHideTimer)
    sseHideTimer = null
  }
  closeSse()
  closeSseChannel()
  detachSseRecoveryListeners()
  handlers.clear()
  peerWantedBranches.clear()
  sseKeepAliveSources.clear()
  sseFailures = 0
  sseHasOpenedOnce = false
  sseNeedsReconnectResync = false
  sseSuspendedWhileHidden = false
  authFailurePending = false
  memPendingRoomId = null
  memFallbackInviteToken = null
  tabId = safeRandomUuid()
}
