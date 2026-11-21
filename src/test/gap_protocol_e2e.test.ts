/**
 * End-to-end GAP-QL protocol tests for the frontend transport layer:
 * - Persisted operation coverage across all 131 domain commands
 * - Alias binding, NonNull defaults, and falsy zero/false preservation
 * - Idempotency-Key attachment on mutations only (safeRandomUuid LAN HTTP compatible)
 * - Multi-query aliased batch execution (`callBatch`) on both Browser and Tauri IPC
 * - Result normalization parity (`global_search`, `get_library_folders`, `agent_chat`, etc.)
 * - Standard GAP error code -> `BackendError` status + `AUTH_FAILED_EVENT` mapping
 */
import { describe, it, expect, beforeEach, afterEach, vi } from 'vitest'
import { invoke as tauriInvoke } from '@tauri-apps/api/core'
import { GAP_OPERATIONS } from '../lib/gapOperations'
import { buildGapBatchRequest, buildGapRequest, statusFromGapErrorCode } from '../lib/gapClient'
import {
  AUTH_FAILED_EVENT,
  BackendError,
  __resetTransport,
  call,
  callBatch,
  setAuthToken,
} from '../lib/backend'

const g = globalThis as any

function withTauri<T>(fn: () => T): T {
  const had = '__TAURI_INTERNALS__' in g
  g.__TAURI_INTERNALS__ = g.__TAURI_INTERNALS__ ?? {}
  try {
    return fn()
  } finally {
    if (!had) delete g.__TAURI_INTERNALS__
  }
}

describe('GAP Protocol Frontend E2E & Contract Suite', () => {
  const origFetch = g.fetch
  const origWindow = g.window

  beforeEach(() => {
    __resetTransport()
    localStorage.clear()
    vi.restoreAllMocks()
  })

  afterEach(() => {
    __resetTransport()
    g.fetch = origFetch
    if (origWindow !== undefined) g.window = origWindow
    else delete g.window
  })

  it('covers all 131 domain commands with valid GraphQL queries/mutations and balanced braces', () => {
    const cmds = Object.keys(GAP_OPERATIONS)
    expect(cmds.length).toBe(131)

    for (const cmd of cmds) {
      const built = buildGapRequest(cmd, {})
      expect(built.operationName).toBe(cmd)
      expect(built.query.startsWith('query ') || built.query.startsWith('mutation ')).toBe(true)
      expect(built.query).toContain(`res: ${GAP_OPERATIONS[cmd].gqlField}`)

      const opens = (built.query.match(/\{/g) ?? []).length
      const closes = (built.query.match(/\}/g) ?? []).length
      expect(opens).toBe(closes)
      expect(opens).toBeGreaterThanOrEqual(1)

      if (built.kind === 'mutation') {
        expect(typeof built.idempotencyKey).toBe('string')
        expect(built.idempotencyKey!.length).toBeGreaterThan(10)
      } else {
        expect(built.idempotencyKey).toBeUndefined()
      }
    }
  })

  it('preserves falsy 0 / false / empty string values and maps camelCase/snake_case aliases', () => {
    const eqBand = buildGapRequest('audio_set_eq_band', { index: 0, gain: -3.5 })
    expect(eqBand.variables).toEqual({ index: 0, gain: -3.5 })
    expect(eqBand.query).toContain('$index: Int')
    expect(eqBand.query).toContain('audioSetEqBand(index: $index, gain: $gain)')

    const lan = buildGapRequest('set_lan_access', { allow: false })
    expect(lan.variables).toEqual({ enabled: false })

    const roomUpdate = buildGapRequest('room_update', {
      room_id: 'r-1',
      description: '',
      is_pinned: false,
    })
    expect(roomUpdate.variables).toEqual({
      roomId: 'r-1',
      description: '',
      isPinned: false,
    })

    const eqSave = buildGapRequest('save_eq_preset', {
      name: 'Warm',
      bands: [1, 2, 0, 0, 0, 0, 0, 0, 0, 0],
    })
    expect(eqSave.variables).toEqual({
      name: 'Warm',
      gains: [1, 2, 0, 0, 0, 0, 0, 0, 0, 0],
    })
  })

  it('normalizes legacy result shapes consistently across GAP envelopes', () => {
    expect(
      buildGapRequest('get_library_folders').normalizeResult([
        { id: 'f1', path: '/Music' },
        { id: 'f2', path: '/Jazz' },
      ]),
    ).toEqual([
      ['f1', '/Music'],
      ['f2', '/Jazz'],
    ])

    expect(
      buildGapRequest('global_search').normalizeResult({
        local_tracks: [{ id: 't1' }],
        youtube_tracks: [{ id: 'yt1' }],
      }),
    ).toEqual({
      local_tracks: [{ id: 't1' }],
      library_tracks: [{ id: 't1' }],
      youtube_tracks: [{ id: 'yt1' }],
    })

    expect(buildGapRequest('agent_chat').normalizeResult({ reply: 'Xin chào' })).toBe('Xin chào')
    expect(
      buildGapRequest('analyze_track').normalizeResult({
        analysis: { suggestion: 'Chill', vibe: '95 BPM', sentiment: 'Warm' },
      }),
    ).toEqual({ suggestion: 'Chill', vibe: '95 BPM', sentiment: 'Warm' })
    expect(buildGapRequest('download_youtube').normalizeResult({ message: 'Started' })).toBe(
      'Started',
    )
    expect(buildGapRequest('align_lyrics_with_ai').normalizeResult({ lrc: '[00:01.00] Hi' })).toBe(
      '[00:01.00] Hi',
    )
    expect(buildGapRequest('insert_stream_track').normalizeResult({ id: 'yt-123' })).toBe('yt-123')
    expect(
      buildGapRequest('room_get').normalizeResult({
        meta: { id: 'r1' },
        playback: { trackId: 't1', position_seconds: 5, is_playing: true, volume: 80, queue: [] },
      }),
    ).toEqual({
      meta: { id: 'r1' },
      playback: {
        trackId: 't1',
        track_id: 't1',
        position_seconds: 5,
        is_playing: true,
        volume: 80,
        queue: [],
      },
    })
  })

  it('executes aliased multi-query batches via POST /graphql?op=batch and gap_execute', async () => {
    setAuthToken('admin-tok')
    const fetchMock = vi.fn().mockResolvedValue({
      ok: true,
      status: 200,
      json: async () => ({
        data: {
          r0: { permission: 'write', is_guest: false },
          r1: [{ id: 'f1', path: '/Music' }],
          r2: [{ id: 'p1', name: 'Focus' }],
        },
        errors: [],
      }),
    })
    g.fetch = fetchMock

    const [auth, folders, playlists] = await callBatch([
      { cmd: 'get_auth_info' },
      { cmd: 'get_library_folders' },
      { cmd: 'get_playlists' },
    ])
    expect(auth).toEqual({ permission: 'write', is_guest: false })
    expect(folders).toEqual([['f1', '/Music']])
    expect(playlists).toEqual([{ id: 'p1', name: 'Focus' }])
    expect(fetchMock.mock.calls[0][0]).toContain('/graphql?op=batch')
    const body = JSON.parse(fetchMock.mock.calls[0][1].body)
    expect(body.operationName).toBe('OmniBatch')
    expect(body.query).toContain('r0: getAuthInfo')
    expect(body.query).toContain('r1: getLibraryFolders')
    expect(body.query).toContain('r2: getPlaylists')

    await withTauri(async () => {
      vi.mocked(tauriInvoke).mockResolvedValueOnce({
        data: {
          r0: [{ id: 't1', title: 'Track 1' }],
          r1: [{ id: 't2', title: 'Track 2' }],
        },
        errors: [],
      })
      const out = await callBatch([
        { cmd: 'search_tracks', args: { query: 'one' } },
        { cmd: 'search_tracks', args: { query: 'two' } },
      ])
      expect(out).toEqual([[{ id: 't1', title: 'Track 1' }], [{ id: 't2', title: 'Track 2' }]])
      expect(tauriInvoke).toHaveBeenCalledWith(
        'gap_execute',
        expect.objectContaining({
          operationName: 'OmniBatch',
          variables: { b0_query: 'one', b1_query: 'two' },
        }),
      )
    })

    expect(() =>
      buildGapBatchRequest([{ cmd: 'create_playlist', args: { name: 'Bad' } }]),
    ).toThrow(/mutation/)
  })

  it('maps GAP_* error codes accurately on HTTP 200 GraphQL envelopes and Tauri gap_execute', async () => {
    expect(statusFromGapErrorCode('GAP_UNAUTHENTICATED')).toBe(401)
    expect(statusFromGapErrorCode('GAP_FORBIDDEN')).toBe(403)
    expect(statusFromGapErrorCode('GAP_RATE_LIMITED')).toBe(429)
    expect(statusFromGapErrorCode('GAP_TIMEOUT')).toBe(504)
    expect(statusFromGapErrorCode('GAP_OVERLOADED')).toBe(503)
    expect(statusFromGapErrorCode('GAP_VALIDATION_ERROR')).toBe(400)

    const winTarget = new EventTarget() as any
    g.window = winTarget
    let authEvents = 0
    winTarget.addEventListener(AUTH_FAILED_EVENT, () => {
      authEvents++
    })

    setAuthToken('stale-tok')
    g.fetch = vi.fn().mockResolvedValueOnce({
      ok: true,
      status: 200,
      json: async () => ({
        data: null,
        errors: [
          {
            message: 'authentication required',
            extensions: { code: 'GAP_UNAUTHENTICATED', retryable: false },
          },
        ],
      }),
    })

    await expect(call('get_tracks')).rejects.toMatchObject({
      name: 'BackendError',
      status: 401,
      message: 'authentication required',
    })
    expect(authEvents).toBe(1)
    expect(localStorage.getItem('omni_server_token')).toBeNull()

    setAuthToken('guest-tok')
    g.fetch = vi.fn().mockResolvedValueOnce({
      ok: false,
      status: 403,
      json: async () => ({
        data: null,
        errors: [
          {
            message: 'Cedar policy denied createPlaylist',
            extensions: { code: 'GAP_FORBIDDEN', retryable: false },
          },
        ],
      }),
    })
    await expect(call('create_playlist', { name: 'Nope' })).rejects.toMatchObject({
      name: 'BackendError',
      status: 403,
      message: 'Cedar policy denied createPlaylist',
    })

    await withTauri(async () => {
      vi.mocked(tauriInvoke).mockResolvedValueOnce({
        data: null,
        errors: [
          {
            message: 'Rate limit exceeded',
            extensions: { code: 'GAP_RATE_LIMITED', retryable: true },
          },
        ],
      })
      await expect(call('get_tracks')).rejects.toBeInstanceOf(BackendError)
    })
  })
})
