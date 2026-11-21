/**
 * Pure browser/WebView Graph Agent Protocol (GAP 0.1.0-rc.1) client.
 *
 * Designed specifically for dual-host WebView + insecure LAN HTTP environments:
 * - Zero `node:crypto` or Node-only imports (works in Safari/WebKit/LAN HTTP).
 * - Uses `safeRandomUuid()` (`crypto.getRandomValues` fallback) for `Idempotency-Key`.
 * - Supports single persisted operations (`buildGapRequest`) and aliased multi-read
 *   batching (`buildGapBatchRequest`), plus standardized `GAP_*` error mapping.
 */

import { getGapOperation, type GapOperationDef, type GapOperationKind } from './gapOperations'
import { safeRandomUuid } from './uuid'

export interface GapErrorExtension {
  code?: string
  retryable?: boolean
  [key: string]: unknown
}

export interface GapErrorItem {
  message?: string
  extensions?: GapErrorExtension
  path?: Array<string | number>
}

export interface GapGraphqlEnvelope<T = Record<string, unknown>> {
  data?: T | null
  errors?: GapErrorItem[]
  extensions?: Record<string, unknown>
}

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
  GAP_UNSUPPORTED_FEATURE: 400,
  GAP_BRANCH_ERROR: 400,
  GAP_IDEMPOTENCY_CONFLICT: 409,
  GAP_TIMEOUT: 504,
  GAP_BRANCH_TIMEOUT: 504,
  GAP_OVERLOADED: 503,
  GAP_INTERNAL: 500,
}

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

export function buildGapRequest(
  cmd: string,
  args?: Record<string, unknown>,
): GapBuiltRequest {
  const def = getGapOperation(cmd)
  if (!def) {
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
      query: 'query OmniEmptyBatch { res: getAuthInfo }',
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
    selections.push(
      buildFieldCall(def, item.args, `b${index}_`, varDecls, variables, alias),
    )
    normalizers.push(def.normalizeResult ?? ((raw) => raw))
  })

  const headerVars = varDecls.length > 0 ? `(${varDecls.join(', ')})` : ''
  const query = `query OmniBatch${headerVars} { ${selections.join(' ')} }`

  return {
    operationName: 'OmniBatch',
    query,
    variables,
    extractResults: (data) =>
      normalizers.map((norm, index) => norm(data?.[`r${index}`])),
  }
}
