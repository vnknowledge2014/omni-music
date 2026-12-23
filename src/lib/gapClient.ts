/**
 * Isomorphic Browser/WebView Graph Agent Protocol (GAP v1.4.0) client (`CMP-029`, `GQL-025`).
 *
 * Designed specifically for dual-host WebView + insecure LAN HTTP environments:
 * - Zero `node:*` or `process.*` imports (works cleanly in Safari/WebKit, Chromium, Workers, Node).
 * - Pure-JS FIPS 180-4 `computePersistedSha256` + async WebCrypto `computePersistedSha256Async`.
 * - Full `GapClient` supporting `/graphql`, `/graphql/stream` (`streamOperation`), APQ
 *   (`executePersisted`), `Query.gap.decide` (`DecideInput -> DecisionBatch`), `/mcp`,
 *   and A2A v1.0 (`agentCard`, `sendA2aMessage`, `getA2aTask`, `listA2aTasks`, `cancelA2aTask`).
 * - Preserves `buildGapRequest` and `buildGapBatchRequest` typed operation catalog helpers.
 */

import { getGapOperation, type GapOperationDef, type GapOperationKind } from './gapOperations'
import { safeRandomUuid } from './uuid'

export const GAP_MCP_PROTOCOL_VERSION = '2026-07-28' as const
export const A2A_PROTOCOL_VERSION = '1.0' as const

export type SearchKind = 'operation' | 'type' | 'field' | 'node_category'
export type TaskAction = 'get' | 'list' | 'cancel' | 'decide' | 'submit'
export type TaskDecision = 'approve' | 'deny'
export type TaskState =
  | 'submitted'
  | 'working'
  | 'input_required'
  | 'completed'
  | 'failed'
  | 'canceled'
  | 'rejected'
  | string

export interface GapBudget {
  tokens?: number
  ms?: number
}

export interface GapRequestExtensions {
  deadlineMs?: number
  budget?: GapBudget
  includeTokensEstimate?: boolean
  executionReceipt?: boolean
  persistedQuery?: {
    version: 1
    sha256Hash: string
  }
}

export interface GraphqlErrorLocation {
  line: number
  column: number
}

export interface GapErrorExtension {
  code?: string
  retryable?: boolean
  [key: string]: unknown
}

export interface GapErrorItem {
  message?: string
  locations?: GraphqlErrorLocation[]
  extensions?: GapErrorExtension
  path?: Array<string | number>
}

export interface GapGraphqlEnvelope<T = Record<string, unknown>> {
  data?: T | null
  errors?: GapErrorItem[]
  extensions?: Record<string, unknown>
}

export type GraphqlErrorEntry = GapErrorItem & { message: string }
export type GraphqlResponse<TData = Record<string, unknown>> = GapGraphqlEnvelope<TData>

export interface ExecuteOptions {
  operationName?: string
  budget?: GapBudget
  deadlineMs?: number
  includeTokensEstimate?: boolean
  executionReceipt?: boolean
  headers?: Record<string, string>
  signal?: AbortSignal
  onOpen?: () => void
}

export interface PersistedOperationEntry {
  name?: string
  sha256Hash: string
  document: string
}

export interface McpToolAnnotations {
  readOnlyHint?: boolean
  destructiveHint?: boolean
  idempotentHint?: boolean
  openWorldHint?: boolean
}

export interface McpToolDefinition {
  name: string
  description: string
  annotations?: McpToolAnnotations
  inputSchema: Record<string, unknown>
}

export interface McpToolCallResult<TStructured = Record<string, unknown>> {
  content?: Array<{ type: string; text?: string; [key: string]: unknown }>
  structuredContent?: TStructured
  isError?: boolean
  _meta?: Record<string, unknown>
}

export interface GapSearchOptions {
  kinds?: SearchKind[]
  limit?: number
  budgetTokens?: number
  signal?: AbortSignal
}

export interface GapDescribeTypesOptions {
  depth?: number
  signal?: AbortSignal
}

export interface GapTaskArgs {
  action: TaskAction
  id?: string
  decision?: TaskDecision
  note?: string
  input?: Record<string, unknown>
}

export interface TaskRecord {
  id: string
  state: TaskState
  result?: unknown
  error?: unknown
  [key: string]: unknown
}

export interface SseEventFrame<TData = Record<string, unknown>> {
  event: string
  data?: GraphqlResponse<TData> | null
  rawData?: string
}

export interface GapClientOptions {
  baseUrl: string
  token?: string
  protocolVersion?: string
  defaultHeaders?: Record<string, string>
  fetchImpl?: typeof fetch
}

export type DecisionQuestionKind = 'CHOICE' | 'SCORE' | 'NOUL'
export type DecisionStatus = 'COMPLETED' | 'DEGRADED' | 'UNAVAILABLE' | string

export interface DecisionCriterionInput {
  key: string
  description: string
}

export interface DecisionQuestionInput {
  key: string
  kind: DecisionQuestionKind
  instructions: string
  criteria?: DecisionCriterionInput[]
}

export interface DecideInput {
  state: unknown
  questions: DecisionQuestionInput[]
}

export interface DecisionProbability {
  key: string
  probability: number
}

export interface DecisionAnswer {
  key: string
  kind: DecisionQuestionKind | string
  choice?: string | null
  score?: number | null
  noul?: number | null
  yes?: boolean | null
  confidence: number
  probabilities: DecisionProbability[]
}

export interface DecisionBatch {
  status: DecisionStatus
  model: string
  router: string
  inputTokens: number
  outputTokens: number
  warning?: string | null
  answers: DecisionAnswer[]
}

export interface AgUiChatEvent {
  type: string
  timestamp?: number
  metadata?: Record<string, unknown>
  threadId?: string
  runId?: string
  stepName?: string
  messageId?: string
  role?: string
  delta?: string
  toolCallId?: string
  toolCallName?: string
  content?: string
  result?: unknown
  outcome?: { type?: string; interrupts?: Array<{ id: string; reason: string; payload?: unknown }> }
  message?: string
  code?: string
  name?: string
  value?: unknown
  [key: string]: unknown
}

export interface AgUiChatInput {
  sessionId?: string
  threadId?: string
  prompt?: string
  message?: string
  contextJson?: string
  roomMemberToken?: string
  agentModel?: string
  deviceId?: string
  messages?: Array<{ role: string; content: string }>
  [key: string]: unknown
}

export interface A2aPart {
  text?: string
  data?: Record<string, unknown>
  mediaType?: string
  metadata?: Record<string, unknown>
  [key: string]: unknown
}

export interface A2aMessage {
  messageId: string
  contextId?: string
  taskId?: string
  role: string
  parts: A2aPart[]
  metadata?: Record<string, unknown>
  extensions?: string[]
  referenceTaskIds?: string[]
}

export interface A2aTaskStatus {
  state: string
  message?: A2aMessage | null
  timestamp?: string | null
}

export interface A2aArtifact {
  artifactId: string
  name?: string | null
  description?: string | null
  parts: A2aPart[]
  metadata?: Record<string, unknown>
  extensions?: string[]
}

export interface A2aTask {
  id: string
  contextId: string
  status: A2aTaskStatus
  artifacts: A2aArtifact[]
  history: A2aMessage[]
  metadata: Record<string, unknown>
}

export interface A2aAgentCard {
  name: string
  description?: string
  version?: string
  supportedInterfaces?: Array<Record<string, unknown>>
  capabilities?: Record<string, unknown>
  skills?: Array<Record<string, unknown>>
  [key: string]: unknown
}

export interface A2aRequestOptions {
  headers?: Record<string, string>
  extensions?: string[]
  version?: string
  signal?: AbortSignal
}

export type A2aTextMessageShortcut = {
  text: string
  messageId?: string
  contextId?: string
  taskId?: string
  role?: string
  metadata?: Record<string, unknown>
}

export type A2aGapqlMessageShortcut = {
  gapql: string
  variables?: Record<string, unknown>
  messageId?: string
  contextId?: string
  taskId?: string
  role?: string
  metadata?: Record<string, unknown>
}

export interface A2aSendMessageParams {
  message: A2aMessage | A2aTextMessageShortcut | A2aGapqlMessageShortcut
  returnImmediately?: boolean
  tenant?: string
  metadata?: Record<string, unknown>
}

export interface A2aSendMessageResult {
  task?: A2aTask
  message?: A2aMessage
  [key: string]: unknown
}

export interface A2aListTasksOptions extends A2aRequestOptions {
  contextId?: string
  pageSize?: number
}

export interface A2aListTasksResult {
  tasks: A2aTask[]
  nextPageToken?: string
  totalSize?: number
}

export class GapSdkError extends Error {
  readonly status?: number
  readonly code?: string
  readonly details?: unknown

  constructor(message: string, opts?: { status?: number; code?: string; details?: unknown }) {
    super(message)
    this.name = 'GapSdkError'
    this.status = opts?.status
    this.code = opts?.code
    this.details = opts?.details
  }
}

const TERMINAL_TASK_STATES = new Set(['completed', 'failed', 'canceled', 'rejected'])

const SHA256_K = new Uint32Array([
  0x428a2f98, 0x71374491, 0xb5c0fbcf, 0xe9b5dba5, 0x3956c25b, 0x59f111f1, 0x923f82a4, 0xab1c5ed5,
  0xd807aa98, 0x12835b01, 0x243185be, 0x550c7dc3, 0x72be5d74, 0x80deb1fe, 0x9bdc06a7, 0xc19bf174,
  0xe49b69c1, 0xefbe4786, 0x0fc19dc6, 0x240ca1cc, 0x2de92c6f, 0x4a7484aa, 0x5cb0a9dc, 0x76f988da,
  0x983e5152, 0xa831c66d, 0xb00327c8, 0xbf597fc7, 0xc6e00bf3, 0xd5a79147, 0x06ca6351, 0x14292967,
  0x27b70a85, 0x2e1b2138, 0x4d2c6dfc, 0x53380d13, 0x650a7354, 0x766a0abb, 0x81c2c92e, 0x92722c85,
  0xa2bfe8a1, 0xa81a664b, 0xc24b8b70, 0xc76c51a3, 0xd192e819, 0xd6990624, 0xf40e3585, 0x106aa070,
  0x19a4c116, 0x1e376c08, 0x2748774c, 0x34b0bcb5, 0x391c0cb3, 0x4ed8aa4a, 0x5b9cca4f, 0x682e6ff3,
  0x748f82ee, 0x78a5636f, 0x84c87814, 0x8cc70208, 0x90befffa, 0xa4506ceb, 0xbef9a3f7, 0xc67178f2,
])

function rotr32(x: number, n: number): number {
  return (x >>> n) | (x << (32 - n))
}

function sha256HexBytes(bytes: Uint8Array): string {
  const paddedLen = Math.ceil((bytes.length + 9) / 64) * 64
  const padded = new Uint8Array(paddedLen)
  padded.set(bytes, 0)
  padded[bytes.length] = 0x80
  const view = new DataView(padded.buffer)
  const bitLen = bytes.length * 8
  view.setUint32(paddedLen - 8, Math.floor(bitLen / 0x1_0000_0000), false)
  view.setUint32(paddedLen - 4, bitLen >>> 0, false)

  let h0 = 0x6a09e667
  let h1 = 0xbb67ae85
  let h2 = 0x3c6ef372
  let h3 = 0xa54ff53a
  let h4 = 0x510e527f
  let h5 = 0x9b05688c
  let h6 = 0x1f83d9ab
  let h7 = 0x5be0cd19

  const w = new Uint32Array(64)
  for (let offset = 0; offset < paddedLen; offset += 64) {
    for (let i = 0; i < 16; i += 1) {
      w[i] = view.getUint32(offset + i * 4, false)
    }
    for (let i = 16; i < 64; i += 1) {
      const s0 = rotr32(w[i - 15], 7) ^ rotr32(w[i - 15], 18) ^ (w[i - 15] >>> 3)
      const s1 = rotr32(w[i - 2], 17) ^ rotr32(w[i - 2], 19) ^ (w[i - 2] >>> 10)
      w[i] = (w[i - 16] + s0 + w[i - 7] + s1) | 0
    }

    let a = h0
    let b = h1
    let c = h2
    let d = h3
    let e = h4
    let f = h5
    let g = h6
    let h = h7

    for (let i = 0; i < 64; i += 1) {
      const S1 = rotr32(e, 6) ^ rotr32(e, 11) ^ rotr32(e, 25)
      const ch = (e & f) ^ (~e & g)
      const temp1 = (h + S1 + ch + SHA256_K[i] + w[i]) | 0
      const S0 = rotr32(a, 2) ^ rotr32(a, 13) ^ rotr32(a, 22)
      const maj = (a & b) ^ (a & c) ^ (b & c)
      const temp2 = (S0 + maj) | 0

      h = g
      g = f
      f = e
      e = (d + temp1) | 0
      d = c
      c = b
      b = a
      a = (temp1 + temp2) | 0
    }

    h0 = (h0 + a) | 0
    h1 = (h1 + b) | 0
    h2 = (h2 + c) | 0
    h3 = (h3 + d) | 0
    h4 = (h4 + e) | 0
    h5 = (h5 + f) | 0
    h6 = (h6 + g) | 0
    h7 = (h7 + h) | 0
  }

  return [h0, h1, h2, h3, h4, h5, h6, h7]
    .map((word) => (word >>> 0).toString(16).padStart(8, '0'))
    .join('')
}

const UTF8_ENCODER = new TextEncoder()

/**
 * Computes lowercase hex SHA-256 of a GAP-QL document synchronously using pure JS (`FIPS 180-4`),
 * with zero Node-only runtime imports so the client runs cleanly in browsers, WebViews, Workers, and Node.
 */
export function computePersistedSha256(document: string): string {
  return sha256HexBytes(UTF8_ENCODER.encode(document))
}

/**
 * Computes lowercase hex SHA-256 asynchronously via WebCrypto `SubtleCrypto` when present,
 * falling back to pure-JS FIPS 180-4 SHA-256 when `crypto.subtle` is unavailable (`CMP-029`).
 */
export async function computePersistedSha256Async(document: string): Promise<string> {
  const bytes = UTF8_ENCODER.encode(document)
  const subtle = globalThis.crypto?.subtle
  if (subtle) {
    const digest = await subtle.digest('SHA-256', bytes)
    return Array.from(new Uint8Array(digest), (b) => b.toString(16).padStart(2, '0')).join('')
  }
  return sha256HexBytes(bytes)
}

export function* parseSseBlock<TData = Record<string, unknown>>(
  rawBlock: string,
): Generator<SseEventFrame<TData>, void, void> {
  const trimmed = rawBlock.trim()
  if (!trimmed) return
  let eventName = 'message'
  const dataLines: string[] = []
  for (const line of trimmed.split(/\r?\n/)) {
    if (line.startsWith(':')) continue
    const colon = line.indexOf(':')
    const field = colon === -1 ? line : line.slice(0, colon)
    let value = colon === -1 ? '' : line.slice(colon + 1)
    if (value.startsWith(' ')) value = value.slice(1)
    if (field === 'event') eventName = value
    else if (field === 'data') dataLines.push(value)
  }
  const rawData = dataLines.join('\n')
  if (rawData.length === 0 && eventName === 'message') {
    return
  }
  let parsed: GraphqlResponse<TData> | null | undefined = undefined
  if (rawData.length > 0) {
    try {
      parsed = JSON.parse(rawData) as GraphqlResponse<TData>
    } catch {
      parsed = null
    }
  }
  yield { event: eventName, data: parsed, rawData }
}

export class GapClient {
  readonly baseUrl: string
  private readonly token?: string
  private readonly protocolVersion: string
  private readonly defaultHeaders: Record<string, string>
  private readonly fetchImpl: typeof fetch
  private readonly persistedByHash = new Map<string, PersistedOperationEntry>()
  private readonly persistedByName = new Map<string, PersistedOperationEntry>()
  private rpcCounter = 0

  constructor(options: GapClientOptions) {
    this.baseUrl = options.baseUrl.replace(/\/+$/, '')
    this.token = options.token
    this.protocolVersion = options.protocolVersion ?? GAP_MCP_PROTOCOL_VERSION
    this.defaultHeaders = { ...(options.defaultHeaders ?? {}) }
    const customFetch = options.fetchImpl
    const nativeGlobalFetch =
      !customFetch ||
      customFetch === globalThis.fetch ||
      (typeof window !== 'undefined' && customFetch === window.fetch)
    this.fetchImpl = nativeGlobalFetch
      ? (input, init) => globalThis.fetch(input, init)
      : (input, init) => customFetch(input, init)
  }

  private buildHeaders(extra?: Record<string, string>): Record<string, string> {
    const headers: Record<string, string> = {
      ...this.defaultHeaders,
      ...(extra ?? {}),
    }
    if (this.token && !headers.authorization && !headers.Authorization) {
      headers.Authorization = `Bearer ${this.token}`
    }
    return headers
  }

  private nextRpcId(): number {
    this.rpcCounter += 1
    return this.rpcCounter
  }

  async healthz(signal?: AbortSignal): Promise<{ status: string }> {
    const res = await this.fetchImpl(`${this.baseUrl}/healthz`, {
      headers: this.buildHeaders(),
      signal,
    })
    if (!res.ok) {
      throw new GapSdkError(`healthz returned HTTP ${res.status}`, { status: res.status })
    }
    return (await res.json()) as { status: string }
  }

  async readyz(signal?: AbortSignal): Promise<{ status: string; generation?: number }> {
    const res = await this.fetchImpl(`${this.baseUrl}/readyz`, {
      headers: this.buildHeaders(),
      signal,
    })
    if (!res.ok) {
      throw new GapSdkError(`readyz returned HTTP ${res.status}`, { status: res.status })
    }
    return (await res.json()) as { status: string; generation?: number }
  }

  async execute<
    TData = Record<string, unknown>,
    TVariables extends Record<string, unknown> = Record<string, unknown>,
  >(
    query: string,
    variables?: TVariables,
    options?: ExecuteOptions,
  ): Promise<GraphqlResponse<TData>> {
    return this.postGraphql<TData>(
      {
        query,
        variables,
        operationName: options?.operationName,
        extensions: this.buildGapExtensions(options),
      },
      options,
    )
  }

  registerPersistedOperation(document: string, name?: string): PersistedOperationEntry {
    const sha256Hash = computePersistedSha256(document)
    const entry: PersistedOperationEntry = { name, sha256Hash, document }
    this.persistedByHash.set(sha256Hash, entry)
    if (name) {
      this.persistedByName.set(name, entry)
    }
    return entry
  }

  getPersistedOperation(nameOrHash: string): PersistedOperationEntry | undefined {
    return this.persistedByHash.get(nameOrHash) ?? this.persistedByName.get(nameOrHash)
  }

  async executePersisted<
    TData = Record<string, unknown>,
    TVariables extends Record<string, unknown> = Record<string, unknown>,
  >(
    nameOrSha256: string,
    variables?: TVariables,
    options?: ExecuteOptions & { includeQueryOnMiss?: boolean },
  ): Promise<GraphqlResponse<TData>> {
    const local = this.getPersistedOperation(nameOrSha256)
    const sha256Hash = local?.sha256Hash ?? nameOrSha256
    const baseExt = this.buildGapExtensions(options) ?? {}
    const ext = {
      ...baseExt,
      persistedQuery: { version: 1 as const, sha256Hash },
    }

    const firstTry = await this.postGraphql<TData>(
      {
        variables,
        operationName: options?.operationName,
        extensions: ext,
      },
      options,
      { allowErrorStatus: Boolean(local && (options?.includeQueryOnMiss ?? true)) },
    )

    if (firstTry.errors?.length && local && (options?.includeQueryOnMiss ?? true)) {
      return this.postGraphql<TData>(
        {
          query: local.document,
          variables,
          operationName: options?.operationName,
          extensions: ext,
        },
        options,
      )
    }
    return firstTry
  }

  async *streamOperation<
    TData = Record<string, unknown>,
    TVariables extends Record<string, unknown> = Record<string, unknown>,
  >(
    query: string,
    variables?: TVariables,
    options?: ExecuteOptions,
  ): AsyncGenerator<SseEventFrame<TData>, void, void> {
    const opTag = options?.operationName ? `?op=${encodeURIComponent(options.operationName)}` : ''
    const res = await this.fetchImpl(`${this.baseUrl}/graphql/stream${opTag}`, {
      method: 'POST',
      headers: this.buildHeaders({
        'Content-Type': 'application/json',
        Accept: 'text/event-stream',
        ...(options?.headers ?? {}),
      }),
      body: JSON.stringify({
        query,
        variables,
        operationName: options?.operationName,
        extensions: this.buildGapExtensions(options),
      }),
      signal: options?.signal,
    })
    if (!res.ok) {
      const body = typeof res.text === 'function' ? await res.text() : ''
      throw new GapSdkError(`streamOperation HTTP ${res.status}: ${body}`, {
        status: res.status,
      })
    }
    yield* this.readSseFrames<TData>(res, options?.onOpen)
  }

  /** Streams AI Librarian / AG-UI v1.0 events over `POST /ag-ui`. */
  async *streamAgUi(
    input: AgUiChatInput,
    options?: ExecuteOptions,
  ): AsyncGenerator<AgUiChatEvent, void, void> {
    const { roomMemberToken, ...bodyPayload } = input
    const trimmedRoomToken =
      typeof roomMemberToken === 'string' && roomMemberToken.trim()
        ? roomMemberToken.trim()
        : undefined
    const res = await this.fetchImpl(`${this.baseUrl}/ag-ui`, {
      method: 'POST',
      headers: this.buildHeaders({
        'Content-Type': 'application/json',
        Accept: 'text/event-stream',
        ...(trimmedRoomToken ? { 'X-Omni-Room-Member-Token': trimmedRoomToken } : {}),
        ...(options?.headers ?? {}),
      }),
      body: JSON.stringify(bodyPayload),
      signal: options?.signal,
    })
    if (!res.ok) {
      const body = typeof res.text === 'function' ? await res.text() : ''
      let msg = `AG-UI request failed with HTTP ${res.status}`
      let code: string | undefined
      let details: unknown
      try {
        const parsed = body ? JSON.parse(body) : null
        details = parsed
        const errObj = parsed?.error ?? parsed
        if (typeof errObj?.message === 'string' && errObj.message.trim()) {
          msg = errObj.message
        } else if (body.trim()) {
          msg = body.trim()
        }
        if (typeof errObj?.code === 'string') {
          code = errObj.code
        }
      } catch {
        if (body.trim()) msg = body.trim()
      }
      throw new GapSdkError(msg, { status: res.status, code, details })
    }
    for await (const frame of this.readSseFrames<Record<string, unknown>>(res, options?.onOpen)) {
      const ev = frame.data as unknown
      if (
        ev &&
        typeof ev === 'object' &&
        'type' in ev &&
        typeof (ev as { type?: unknown }).type === 'string'
      ) {
        yield ev as AgUiChatEvent
      }
    }
  }

  private async *readSseFrames<TData>(
    res: Response,
    onOpen?: () => void,
  ): AsyncGenerator<SseEventFrame<TData>, void, void> {
    if (!res.body) {
      throw new GapSdkError('SSE response body missing')
    }
    onOpen?.()

    const reader = res.body.getReader()
    const decoder = new TextDecoder()
    let buffer = ''

    try {
      while (true) {
        const { value, done } = await reader.read()
        if (done) break
        buffer += decoder.decode(value, { stream: true }).replace(/\r\n/g, '\n')
        let sep = buffer.indexOf('\n\n')
        while (sep !== -1) {
          const block = buffer.slice(0, sep)
          buffer = buffer.slice(sep + 2)
          for (const frame of parseSseBlock<TData>(block)) {
            yield frame
          }
          sep = buffer.indexOf('\n\n')
        }
      }
      buffer += decoder.decode()
      if (buffer.trim()) {
        for (const frame of parseSseBlock<TData>(buffer)) {
          yield frame
        }
      }
    } finally {
      try {
        await reader.cancel()
      } catch {
        /* ignore reader cancellation */
      }
    }
  }

  async listMcpTools(signal?: AbortSignal): Promise<McpToolDefinition[]> {
    const result = await this.postMcp<{ tools: McpToolDefinition[] }>(
      'tools/list',
      {
        _meta: {
          'io.modelcontextprotocol/protocolVersion': this.protocolVersion,
          'io.modelcontextprotocol/clientCapabilities': {},
        },
      },
      undefined,
      signal,
    )
    return result.tools ?? []
  }

  async callMcpTool<TStructured = Record<string, unknown>>(
    name: string,
    args: Record<string, unknown>,
    signal?: AbortSignal,
  ): Promise<McpToolCallResult<TStructured>> {
    return this.postMcp<McpToolCallResult<TStructured>>(
      'tools/call',
      {
        _meta: {
          'io.modelcontextprotocol/protocolVersion': this.protocolVersion,
          'io.modelcontextprotocol/clientCapabilities': {},
        },
        name,
        arguments: args,
      },
      name,
      signal,
    )
  }

  async overview<T = Record<string, unknown>>(signal?: AbortSignal): Promise<T> {
    const res = await this.callMcpTool<T>('gap_describe', { overview: true }, signal)
    return (res.structuredContent ?? res) as T
  }

  async describeTypes<T = Record<string, unknown>>(
    types: string[],
    options?: GapDescribeTypesOptions,
  ): Promise<T> {
    const args: Record<string, unknown> = { types }
    if (options?.depth !== undefined) args.depth = options.depth
    const res = await this.callMcpTool<T>('gap_describe', args, options?.signal)
    return (res.structuredContent ?? res) as T
  }

  async listOperations<T = Record<string, unknown>>(signal?: AbortSignal): Promise<T> {
    const res = await this.callMcpTool<T>('gap_describe', { operations: true }, signal)
    return (res.structuredContent ?? res) as T
  }

  async search<T = Record<string, unknown>>(
    query: string,
    options?: GapSearchOptions,
  ): Promise<T> {
    const args: Record<string, unknown> = { query }
    if (options?.kinds) args.kinds = options.kinds
    if (options?.limit !== undefined) args.limit = options.limit
    if (options?.budgetTokens !== undefined) args.budget_tokens = options.budgetTokens
    const res = await this.callMcpTool<T>('gap_search', args, options?.signal)
    return (res.structuredContent ?? res) as T
  }

  async resolve(
    intent: string,
    options?: { limit?: number; depth?: number; signal?: AbortSignal },
  ): Promise<{ search: Record<string, unknown>; described?: Record<string, unknown> }> {
    const searchRes = await this.search(intent, {
      limit: options?.limit ?? 5,
      signal: options?.signal,
    })
    const hits = extractCandidateTypeNames(searchRes)
    if (hits.length === 0) {
      return { search: searchRes }
    }
    const described = await this.describeTypes(hits.slice(0, options?.limit ?? 5), {
      depth: options?.depth ?? 1,
      signal: options?.signal,
    })
    return { search: searchRes, described }
  }

  async task<T = Record<string, unknown>>(args: GapTaskArgs, signal?: AbortSignal): Promise<T> {
    const res = await this.callMcpTool<T>('gap_task', { ...args }, signal)
    return (res.structuredContent ?? res) as T
  }

  async getTask(id: string, signal?: AbortSignal): Promise<TaskRecord> {
    return this.task<TaskRecord>({ action: 'get', id }, signal)
  }

  async listTasks(signal?: AbortSignal): Promise<Record<string, unknown>> {
    return this.task({ action: 'list' }, signal)
  }

  async cancelTask(id: string, signal?: AbortSignal): Promise<TaskRecord> {
    return this.task<TaskRecord>({ action: 'cancel', id }, signal)
  }

  async decideTask(
    id: string,
    decision: TaskDecision,
    note?: string,
    signal?: AbortSignal,
  ): Promise<TaskRecord> {
    return this.task<TaskRecord>({ action: 'decide', id, decision, note }, signal)
  }

  async pollTask(
    id: string,
    options?: { intervalMs?: number; timeoutMs?: number; signal?: AbortSignal },
  ): Promise<TaskRecord> {
    const intervalMs = options?.intervalMs ?? 200
    const timeoutMs = options?.timeoutMs ?? 30_000
    const started = Date.now()
    while (true) {
      const current = await this.getTask(id, options?.signal)
      const state = extractTaskState(current)
      if (state && TERMINAL_TASK_STATES.has(state.toLowerCase())) {
        return current
      }
      if (Date.now() - started >= timeoutMs) {
        throw new GapSdkError(`Timed out polling task ${id} after ${timeoutMs}ms`, {
          code: 'GAP_TASK_POLL_TIMEOUT',
          details: current,
        })
      }
      await new Promise((resolve) => setTimeout(resolve, intervalMs))
    }
  }

  private buildGapExtensions(options?: ExecuteOptions): Record<string, unknown> | undefined {
    const gap: Record<string, unknown> = {}
    if (options?.deadlineMs !== undefined) gap.deadlineMs = options.deadlineMs
    if (options?.budget !== undefined) gap.budget = options.budget
    if (options?.includeTokensEstimate !== undefined) {
      gap.includeTokensEstimate = options.includeTokensEstimate
    }
    if (options?.executionReceipt !== undefined) {
      gap.executionReceipt = options.executionReceipt
    }
    if (Object.keys(gap).length === 0) return undefined
    return { gap }
  }

  private async postGraphql<TData>(
    payload: Record<string, unknown>,
    options?: ExecuteOptions,
    opts?: { allowErrorStatus?: boolean },
  ): Promise<GraphqlResponse<TData>> {
    const res = await this.fetchImpl(`${this.baseUrl}/graphql`, {
      method: 'POST',
      headers: this.buildHeaders({
        'Content-Type': 'application/json',
        Accept: 'application/graphql-response+json, application/json',
        ...(options?.headers ?? {}),
      }),
      body: JSON.stringify(payload),
      signal: options?.signal,
    })
    const text = typeof res.text === 'function' ? await res.text() : ''
    let parsed: GraphqlResponse<TData>
    try {
      parsed = JSON.parse(text) as GraphqlResponse<TData>
    } catch {
      throw new GapSdkError(`Invalid GraphQL JSON response (HTTP ${res.status}): ${text}`, {
        status: res.status,
      })
    }
    if (!res.ok && !opts?.allowErrorStatus && !parsed.errors?.length) {
      throw new GapSdkError(`GraphQL request failed with HTTP ${res.status}`, {
        status: res.status,
        details: parsed,
      })
    }
    return parsed
  }

  private async postMcp<TResult>(
    method: string,
    params: Record<string, unknown>,
    toolName?: string,
    signal?: AbortSignal,
  ): Promise<TResult> {
    const headers: Record<string, string> = {
      'Content-Type': 'application/json',
      Accept: 'application/json, text/event-stream',
      'MCP-Protocol-Version': this.protocolVersion,
      'Mcp-Method': method,
    }
    if (toolName) headers['Mcp-Name'] = toolName

    const res = await this.fetchImpl(`${this.baseUrl}/mcp`, {
      method: 'POST',
      headers: this.buildHeaders(headers),
      body: JSON.stringify({
        jsonrpc: '2.0',
        id: this.nextRpcId(),
        method,
        params,
      }),
      signal,
    })
    const text = await res.text()
    let envelope: { result?: TResult; error?: { code?: number; message?: string; data?: unknown } }
    try {
      envelope = JSON.parse(text)
    } catch {
      throw new GapSdkError(`Invalid MCP JSON response (HTTP ${res.status}): ${text}`, {
        status: res.status,
      })
    }
    if (!res.ok || envelope.error) {
      throw new GapSdkError(
        envelope.error?.message ?? `MCP call ${method} failed with HTTP ${res.status}`,
        {
          status: res.status,
          code: envelope.error?.code !== undefined ? String(envelope.error.code) : undefined,
          details: envelope.error ?? envelope,
        },
      )
    }
    if (envelope.result === undefined) {
      throw new GapSdkError(`MCP response missing result for ${method}`, { status: res.status })
    }
    return envelope.result
  }

  /**
   * Evaluates a bounded non-generative System-1 decision batch via `Query.gap.decide`
   * (`GQL-025`, `CMP-029`).
   */
  async decide(input: DecideInput, options?: ExecuteOptions): Promise<DecisionBatch> {
    const query = `query GapDecide($input: DecideInput!) {
  gap {
    decide(input: $input) {
      status
      model
      router
      inputTokens
      outputTokens
      warning
      answers {
        key
        kind
        choice
        score
        noul
        yes
        confidence
        probabilities { key probability }
      }
    }
  }
}`
    const res = await this.execute<{ gap?: { decide?: DecisionBatch } }>(
      query,
      { input },
      options,
    )
    if (res.errors?.length) {
      const first = res.errors[0]
      throw new GapSdkError(first.message || 'Query.gap.decide returned GraphQL errors', {
        code: typeof first.extensions?.code === 'string' ? first.extensions.code : undefined,
        details: res.errors,
      })
    }
    const batch = res.data?.gap?.decide
    if (!batch) {
      throw new GapSdkError('Query.gap.decide response missing data.gap.decide')
    }
    return batch
  }

  /** Fetches the gateway's A2A v1.0 `AgentCard` (`/.well-known/agent-card.json`, `CMP-024`, `CMP-029`). */
  async agentCard(signal?: AbortSignal): Promise<A2aAgentCard> {
    const res = await this.fetchImpl(`${this.baseUrl}/.well-known/agent-card.json`, {
      headers: this.buildHeaders({ Accept: 'application/json' }),
      signal,
    })
    const text = await res.text()
    let parsed: A2aAgentCard
    try {
      parsed = JSON.parse(text) as A2aAgentCard
    } catch {
      throw new GapSdkError(`Invalid AgentCard JSON (HTTP ${res.status}): ${text}`, {
        status: res.status,
      })
    }
    if (!res.ok) {
      throw new GapSdkError(`AgentCard returned HTTP ${res.status}`, {
        status: res.status,
        details: parsed,
      })
    }
    return parsed
  }

  /** Sends an A2A v1.0 `SendMessage` request (`POST /a2a`, `CMP-021`, `CMP-029`). */
  async sendA2aMessage(
    params: A2aSendMessageParams,
    options?: A2aRequestOptions,
  ): Promise<A2aSendMessageResult> {
    const msgInput = params.message
    let normalizedMessage: A2aMessage
    if ('parts' in msgInput) {
      normalizedMessage = msgInput
    } else if ('gapql' in msgInput) {
      normalizedMessage = {
        messageId: msgInput.messageId ?? `msg-${this.nextRpcId()}`,
        contextId: msgInput.contextId,
        taskId: msgInput.taskId,
        role: msgInput.role ?? 'ROLE_USER',
        parts: [
          {
            data: {
              gapql: msgInput.gapql,
              ...(msgInput.variables ? { variables: msgInput.variables } : {}),
            },
            mediaType: 'application/json',
          },
        ],
        ...(msgInput.metadata ? { metadata: msgInput.metadata } : {}),
      }
    } else {
      normalizedMessage = {
        messageId: msgInput.messageId ?? `msg-${this.nextRpcId()}`,
        contextId: msgInput.contextId,
        taskId: msgInput.taskId,
        role: msgInput.role ?? 'ROLE_USER',
        parts: [{ text: msgInput.text }],
        ...(msgInput.metadata ? { metadata: msgInput.metadata } : {}),
      }
    }

    const rpcParams: Record<string, unknown> = {
      message: normalizedMessage,
    }
    if (params.returnImmediately !== undefined) {
      rpcParams.configuration = { returnImmediately: params.returnImmediately }
    }
    if (params.tenant !== undefined) rpcParams.tenant = params.tenant
    if (params.metadata !== undefined) rpcParams.metadata = params.metadata

    return this.postA2a<A2aSendMessageResult>('SendMessage', rpcParams, options)
  }

  /** Retrieves an A2A task by `id` via `GetTask` (`POST /a2a`, `CMP-029`). */
  async getA2aTask(
    taskId: string,
    opts?: { historyLength?: number } & A2aRequestOptions,
  ): Promise<A2aTask> {
    const params: Record<string, unknown> = { id: taskId }
    if (opts?.historyLength !== undefined) params.historyLength = opts.historyLength
    return this.postA2a<A2aTask>('GetTask', params, opts)
  }

  /** Lists A2A tasks via `ListTasks` (`POST /a2a`, `CMP-029`). */
  async listA2aTasks(opts?: A2aListTasksOptions): Promise<A2aListTasksResult> {
    const params: Record<string, unknown> = {}
    if (opts?.contextId !== undefined) params.contextId = opts.contextId
    if (opts?.pageSize !== undefined) params.pageSize = opts.pageSize
    return this.postA2a<A2aListTasksResult>('ListTasks', params, opts)
  }

  /** Requests idempotent cancellation of an A2A task via `CancelTask` (`POST /a2a`, `CMP-029`). */
  async cancelA2aTask(taskId: string, options?: A2aRequestOptions): Promise<A2aTask> {
    return this.postA2a<A2aTask>('CancelTask', { id: taskId }, options)
  }

  private async postA2a<TResult>(
    method: string,
    params: Record<string, unknown>,
    options?: A2aRequestOptions,
  ): Promise<TResult> {
    const headers: Record<string, string> = {
      'Content-Type': 'application/json',
      Accept: 'application/json',
      'A2A-Version': options?.version ?? A2A_PROTOCOL_VERSION,
      ...(options?.headers ?? {}),
    }
    if (options?.extensions?.length) {
      headers['A2A-Extensions'] = options.extensions.join(', ')
    }
    const res = await this.fetchImpl(`${this.baseUrl}/a2a`, {
      method: 'POST',
      headers: this.buildHeaders(headers),
      body: JSON.stringify({
        jsonrpc: '2.0',
        id: this.nextRpcId(),
        method,
        params,
      }),
      signal: options?.signal,
    })
    const text = await res.text()
    let envelope: { result?: TResult; error?: { code?: number; message?: string; data?: unknown } }
    try {
      envelope = JSON.parse(text)
    } catch {
      throw new GapSdkError(`Invalid A2A JSON response (HTTP ${res.status}): ${text}`, {
        status: res.status,
      })
    }
    if (!res.ok || envelope.error) {
      const errData = envelope.error?.data as Record<string, unknown> | undefined
      const gapCode =
        typeof errData?.code === 'string'
          ? errData.code
          : envelope.error?.code !== undefined
            ? String(envelope.error.code)
            : undefined
      throw new GapSdkError(
        envelope.error?.message ?? `A2A call ${method} failed with HTTP ${res.status}`,
        {
          status: res.status,
          code: gapCode,
          details: envelope.error ?? envelope,
        },
      )
    }
    if (envelope.result === undefined) {
      throw new GapSdkError(`A2A response missing result for ${method}`, { status: res.status })
    }
    return envelope.result
  }
}

function extractTaskState(record: Record<string, unknown>): string | undefined {
  if (typeof record.state === 'string') return record.state
  const data = record.data as Record<string, unknown> | undefined
  if (data && typeof data.state === 'string') return data.state
  const task = data?.task as Record<string, unknown> | undefined
  if (task && typeof task.state === 'string') return task.state
  return undefined
}

function extractCandidateTypeNames(searchPayload: Record<string, unknown>): string[] {
  const names = new Set<string>()
  const data = (searchPayload.data ?? searchPayload) as Record<string, unknown>
  const candidates = (data.hits ?? data.results ?? []) as Array<Record<string, unknown>>
  if (!Array.isArray(candidates)) return []
  for (const hit of candidates) {
    if (typeof hit.typeName === 'string') names.add(hit.typeName)
    if (typeof hit.type === 'string' && hit.type !== 'Query' && hit.type !== 'Mutation') {
      names.add(hit.type)
    }
  }
  return [...names]
}

// ── Operation catalog request builders ───────────────────────────────────

export interface GapBuiltRequest {
  cmd: string
  kind: GapOperationKind
  operationName: string
  query: string
  variables: Record<string, unknown>
  idempotencyKey?: string
  normalizeResult: (raw: unknown) => unknown
}

export interface GapBatchCallItem {
  cmd: string
  args?: Record<string, unknown>
}

export interface GapBuiltBatchRequest {
  operationName: string
  query: string
  variables: Record<string, unknown>
  extractResults: (data: Record<string, unknown> | null | undefined) => unknown[]
}

const GAP_CODE_TO_HTTP_STATUS: Record<string, number> = {
  GAP_UNAUTHENTICATED: 401,
  GAP_FORBIDDEN: 403,
  GAP_APPROVAL_REQUIRED: 403,
  GAP_RATE_LIMITED: 429,
  GAP_VALIDATION_ERROR: 400,
  GAP_PARSE_ERROR: 400,
  GAP_UNKNOWN_FIELD: 400,
  GAP_UNSUPPORTED_FEATURE: 400,
  GAP_BRANCH_ERROR: 400,
  GAP_IDEMPOTENCY_CONFLICT: 409,
  GAP_HOP_LIMIT: 508,
  GAP_LOOP_DETECTED: 508,
  GAP_TIMEOUT: 504,
  GAP_BRANCH_TIMEOUT: 504,
  GAP_OVERLOADED: 503,
  GAP_INTERNAL: 500,
}

const VALID_GRAPHQL_IDENT_RE = /^[A-Za-z_][A-Za-z0-9_]*$/

export function statusFromGapErrorCode(code?: string, fallbackStatus = 400): number {
  if (!code) return fallbackStatus
  return GAP_CODE_TO_HTTP_STATUS[code] ?? fallbackStatus
}

export function extractGapEnvelopeError(
  envelope: GapGraphqlEnvelope<Record<string, unknown>> | null | undefined,
  httpStatus?: number,
): { message: string; status: number; code?: string } | null {
  const errors = envelope?.errors
  if (!Array.isArray(errors) || errors.length === 0) return null
  const first = errors[0] ?? {}
  const code = typeof first.extensions?.code === 'string' ? first.extensions.code : undefined
  const fallback = httpStatus && httpStatus >= 400 ? httpStatus : 400
  const status = statusFromGapErrorCode(code, fallback)
  const message =
    typeof first.message === 'string' && first.message.trim().length > 0
      ? first.message
      : `HTTP ${status}`
  return { message, status, code }
}

function snakeToCamel(input: string): string {
  return input.replace(/_([a-z])/g, (_, ch: string) => ch.toUpperCase())
}

function buildFieldCall(
  def: GapOperationDef,
  args: Record<string, unknown> | undefined,
  varPrefix: string,
  varDecls: string[],
  variables: Record<string, unknown>,
  alias: string,
): string {
  const callArgs: string[] = []

  for (const spec of def.args) {
    let resolved: unknown
    if (args) {
      for (const key of spec.aliases) {
        const candidate = args[key]
        if (candidate !== undefined && candidate !== null) {
          resolved = candidate
          break
        }
      }
    }
    if (resolved === undefined && spec.requiredDefault !== undefined) {
      resolved = spec.requiredDefault
    }
    if (resolved !== undefined && resolved !== null && spec.coerce) {
      resolved = spec.coerce(resolved)
    }
    if (resolved !== undefined && resolved !== null) {
      const vName = `${varPrefix}${spec.name}`
      varDecls.push(`$${vName}: ${spec.gqlType}`)
      callArgs.push(`${spec.name}: $${vName}`)
      variables[vName] = resolved
    }
  }

  const argList = callArgs.length > 0 ? `(${callArgs.join(', ')})` : ''
  const sel = def.selection ? ` ${def.selection}` : ''
  return `${alias}: ${def.gqlField}${argList}${sel}`
}

export function buildGapRequest(cmd: string, args?: Record<string, unknown>): GapBuiltRequest {
  const def = getGapOperation(cmd)
  if (!def) {
    if (!VALID_GRAPHQL_IDENT_RE.test(cmd)) {
      throw new Error(`Invalid GAP operation name: ${cmd}`)
    }
    const fallbackField = snakeToCamel(cmd)
    return {
      cmd,
      kind: 'query',
      operationName: cmd,
      query: `query ${cmd} { res: ${fallbackField} }`,
      variables: args ? { ...args } : {},
      normalizeResult: (raw) => raw,
    }
  }

  const varDecls: string[] = []
  const variables: Record<string, unknown> = {}
  const fieldCall = buildFieldCall(def, args, '', varDecls, variables, 'res')
  const headerVars = varDecls.length > 0 ? `(${varDecls.join(', ')})` : ''
  const query = `${def.kind} ${def.cmd}${headerVars} { ${fieldCall} }`

  return {
    cmd: def.cmd,
    kind: def.kind,
    operationName: def.cmd,
    query,
    variables,
    ...(def.kind === 'mutation' ? { idempotencyKey: safeRandomUuid() } : {}),
    normalizeResult: def.normalizeResult ?? ((raw) => raw),
  }
}

export function buildGapBatchRequest(calls: readonly GapBatchCallItem[]): GapBuiltBatchRequest {
  if (calls.length === 0) {
    return {
      operationName: 'OmniEmptyBatch',
      query: 'query OmniEmptyBatch { res: getAuthInfo { permission is_guest } }',
      variables: {},
      extractResults: () => [],
    }
  }

  const varDecls: string[] = []
  const variables: Record<string, unknown> = {}
  const selections: string[] = []
  const normalizers: Array<(raw: unknown) => unknown> = []

  calls.forEach((item, index) => {
    const def = getGapOperation(item.cmd)
    if (!def) {
      throw new Error(`Unknown GAP operation in batch: ${item.cmd}`)
    }
    if (def.kind !== 'query') {
      throw new Error(`Batch execution only supports read queries; got mutation '${item.cmd}'`)
    }
    const alias = `r${index}`
    selections.push(buildFieldCall(def, item.args, `b${index}_`, varDecls, variables, alias))
    normalizers.push(def.normalizeResult ?? ((raw) => raw))
  })

  const headerVars = varDecls.length > 0 ? `(${varDecls.join(', ')})` : ''
  const query = `query OmniBatch${headerVars} { ${selections.join(' ')} }`

  return {
    operationName: 'OmniBatch',
    query,
    variables,
    extractResults: (data) => normalizers.map((norm, index) => norm(data?.[`r${index}`])),
  }
}
