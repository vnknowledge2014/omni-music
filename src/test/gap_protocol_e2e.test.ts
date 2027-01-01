/**
 * End-to-end GAP-QL protocol tests for the frontend transport layer:
 * - Persisted operation coverage across all 144 domain/GAP query & mutation commands
 * - Typed GraphQL selection set verification (zero selectionless Object/List-of-Objects)
 * - Alias binding, NonNull defaults, and falsy zero/false preservation
 * - Idempotency-Key attachment on mutations only (safeRandomUuid LAN HTTP compatible)
 * - Multi-query aliased batch execution (`callBatch`) on both Browser and Tauri IPC
 * - Result normalization parity (`global_search`, `get_library_folders`, `resolve_stream_matches`, `get_cached_track_eq`, `agent_chat`, etc.)
 * - Child-Node Federation desktop-only wrappers (`getFederationStatus`, `setFederationInboundEnabled`, `rotateFederationPeerToken`)
 * - Standard GAP error code -> `BackendError` status + `AUTH_FAILED_EVENT` mapping
 */
import fs from 'node:fs'
import path from 'node:path'
import { describe, it, expect, beforeEach, afterEach, vi } from 'vitest'
import { invoke as tauriInvoke } from '@tauri-apps/api/core'
import { GAP_OPERATIONS } from '../lib/gapOperations'
import {
  GapClient,
  buildGapBatchRequest,
  buildGapRequest,
  computePersistedSha256,
  computePersistedSha256Async,
  parseSseBlock,
  statusFromGapErrorCode,
} from '../lib/gapClient'
import {
  AUTH_FAILED_EVENT,
  BackendError,
  __resetTransport,
  call,
  callBatch,
  getFederationStatus,
  rotateFederationPeerToken,
  setAuthToken,
  setFederationInboundEnabled,
  streamAgUiChat,
} from '../lib/backend'

const g = globalThis as any

async function withTauri<T>(fn: () => Promise<T> | T): Promise<T> {
  const had = '__TAURI_INTERNALS__' in g
  g.__TAURI_INTERNALS__ = g.__TAURI_INTERNALS__ ?? {}
  try {
    return await fn()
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

  it('covers all 144 GAP query/mutation commands with valid GraphQL selection sets and balanced braces', () => {
    const cmds = Object.keys(GAP_OPERATIONS)
    expect(cmds.length).toBe(145)

    const SCALAR_RETURN_OPS = new Set([
      'get_genres',
      'update_playlist',
      'delete_playlist',
      'add_track_to_playlist',
      'remove_track_from_playlist',
      'toggle_favorite',
      'increment_play_count',
      'batch_edit_metadata',
      'save_track_lyrics',
      'scan_folder',
      'import_files',
      'delete_track',
      'fix_metadata',
      'remove_library_folder',
      'save_eq_preset',
      'delete_eq_preset',
      'cache_track_eq',
      'audio_stop',
      'audio_pause',
      'audio_resume',
      'audio_seek',
      'audio_set_volume',
      'audio_set_eq_band',
      'audio_switch_source',
      'fingerprint_stream',
      'shazam_stop',
      'has_api_key',
      'get_pending_deep_link',
      'open_web_ui',
      'set_lan_access',
      'set_guest_access',
      'rotate_guest_token',
      'set_system_one_enabled',
      'install_siri_shortcut',
    ])

    for (const cmd of cmds) {
      const def = GAP_OPERATIONS[cmd]
      const built = buildGapRequest(cmd, {})
      expect(built.operationName).toBe(cmd)
      expect(built.query.startsWith('query ') || built.query.startsWith('mutation ')).toBe(true)
      expect(built.query).toContain(`res: ${def.gqlField}`)

      if (SCALAR_RETURN_OPS.has(cmd)) {
        expect(def.selection, `${cmd} returns scalar/list-of-scalar`).toBeUndefined()
      } else {
        expect(
          def.selection?.trim().startsWith('{'),
          `${cmd} returns Object/List-of-Objects and must declare a GraphQL selection set`,
        ).toBe(true)
        expect(built.query).toContain(def.selection!)
      }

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
      youtube_collections: [],
    })

    expect(
      buildGapRequest('global_search').normalizeResult({
        local_tracks: [],
        youtube_tracks: [{ id: 'yt1' }],
        youtube_collections: [{ id: 'PL123456789012', kind: 'playlist', title: 'Test' }],
      }),
    ).toEqual({
      local_tracks: [],
      library_tracks: [],
      youtube_tracks: [{ id: 'yt1' }],
      youtube_collections: [{ id: 'PL123456789012', kind: 'playlist', title: 'Test' }],
    })

    expect(
      buildGapRequest('youtube_playlist', { playlistId: 'PL123456789012', limit: 10 }).query,
    ).toContain('youtubePlaylist')

    expect(
      buildGapRequest('resolve_stream_matches').normalizeResult({
        matches: [
          { video_id: 'yt-a', track_id: 'trk-1' },
          { video_id: 'yt-b', track_id: 'trk-2' },
        ],
      }),
    ).toEqual({ 'yt-a': 'trk-1', 'yt-b': 'trk-2' })

    expect(
      buildGapRequest('get_cached_track_eq').normalizeResult({
        track_id: 'trk-1',
        bands: [1, 0, -1, 0, 2, 0, 0, 1, 2, 3],
      }),
    ).toEqual([1, 0, -1, 0, 2, 0, 0, 1, 2, 3])
    expect(buildGapRequest('get_cached_track_eq').normalizeResult(null)).toBeNull()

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
    expect(
      buildGapRequest('room_join').normalizeResult({
        role: 'owner',
        member_token: 'tok-1',
        room: {
          meta: { id: 'r1' },
          playback: { trackId: 't2', position_seconds: 1, is_playing: false, volume: 80, queue: [] },
        },
      }),
    ).toEqual({
      role: 'owner',
      member_token: 'tok-1',
      room: {
        meta: { id: 'r1' },
        playback: {
          trackId: 't2',
          track_id: 't2',
          position_seconds: 1,
          is_playing: false,
          volume: 80,
          queue: [],
        },
      },
    })
  })

  it('executes desktop-only Child-Node Federation GAP ops via Tauri IPC and blocks browser HTTP callers', async () => {
    await expect(getFederationStatus()).rejects.toMatchObject({
      name: 'BackendError',
      status: 403,
    })
    await expect(setFederationInboundEnabled(true)).rejects.toMatchObject({
      name: 'BackendError',
      status: 403,
    })
    await expect(rotateFederationPeerToken()).rejects.toMatchObject({
      name: 'BackendError',
      status: 403,
    })

    await withTauri(async () => {
      const mockStatus = {
        inbound_enabled: true,
        node_id: 'omni-music',
        max_hops: 4,
        http_path: '/gap/ngc/v1',
        grpc_path: '/gap.ngc.v1.Connector',
        peer_token_configured: true,
        peer_token: 'deadbeef1234',
      }
      vi.mocked(tauriInvoke)
        .mockResolvedValueOnce({ data: { res: mockStatus }, errors: [] })
        .mockResolvedValueOnce({ data: { res: mockStatus }, errors: [] })
        .mockResolvedValueOnce({
          data: { res: { ...mockStatus, peer_token: 'rotated5678' } },
          errors: [],
        })

      expect(await getFederationStatus()).toEqual(mockStatus)
      expect(await setFederationInboundEnabled(true)).toEqual(mockStatus)
      expect(await rotateFederationPeerToken()).toEqual({
        ...mockStatus,
        peer_token: 'rotated5678',
      })

      expect(tauriInvoke).toHaveBeenNthCalledWith(
        1,
        'gap_execute',
        expect.objectContaining({
          operationName: 'get_federation_status',
          query: expect.stringContaining('getFederationStatus { inbound_enabled node_id max_hops http_path grpc_path peer_token_configured peer_token local_ipc_enabled local_ipc_endpoint ngc_peer_uds_enabled ngc_peer_uds_endpoint offline_lan_enabled offline_lan_endpoint offline_lan_node_id offline_lan_fingerprint offline_lan_paired_peers a2a_pqc_signed }'),
        }),
      )
      expect(tauriInvoke).toHaveBeenNthCalledWith(
        2,
        'gap_execute',
        expect.objectContaining({
          operationName: 'set_federation_inbound_enabled',
          variables: { enabled: true },
        }),
      )
      expect(tauriInvoke).toHaveBeenNthCalledWith(
        3,
        'gap_execute',
        expect.objectContaining({
          operationName: 'rotate_federation_peer_token',
        }),
      )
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
    expect(statusFromGapErrorCode('GAP_HOP_LIMIT')).toBe(508)
    expect(statusFromGapErrorCode('GAP_LOOP_DETECTED')).toBe(508)
    expect(statusFromGapErrorCode('GAP_TIMEOUT')).toBe(504)
    expect(statusFromGapErrorCode('GAP_OVERLOADED')).toBe(503)
    expect(statusFromGapErrorCode('GAP_VALIDATION_ERROR')).toBe(400)
    expect(() => buildGapRequest('bad_cmd { __schema { types { name } } }')).toThrow()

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

  it('keeps src/lib/gapClient.ts isomorphic (no node:* imports, pure-JS FIPS 180-4 SHA-256 matches WebCrypto) and purges legacy routes from src/', async () => {
    const repoRoot = path.resolve(process.cwd())
    const gapClientSrc = fs.readFileSync(path.join(repoRoot, 'src/lib/gapClient.ts'), 'utf8')
    expect(gapClientSrc).not.toMatch(/['"]node:/)
    expect(gapClientSrc).not.toMatch(/\bprocess\.(env|argv|cwd|version|versions|platform|exit|nextTick|stdout|stderr)\b/)

    const backendSrc = fs.readFileSync(path.join(repoRoot, 'src/lib/backend.ts'), 'utf8')
    expect(backendSrc).not.toContain('/api/command')
    expect(backendSrc).not.toContain('/api/events')
    expect(backendSrc).not.toContain('/api/ag-ui/chat')
    expect(backendSrc).not.toContain('EventSource')

    // NIST FIPS 180-4 test vectors + multi-block >64B GraphQL document parity against subtle.digest
    expect(computePersistedSha256('')).toBe(
      'e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855',
    )
    expect(computePersistedSha256('abc')).toBe(
      'ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad',
    )
    const longDoc = `subscription SyncEvents { res: playbackStateChanged { event device_id target_device_id payload_json timestamp_ms } } # padding ${'x'.repeat(80)}`
    const syncHash = computePersistedSha256(longDoc)
    const asyncHash = await computePersistedSha256Async(longDoc)
    expect(asyncHash).toBe(syncHash)

    // Verify pure-JS fallback when WebCrypto subtle is absent (e.g. non-secure LAN HTTP origin)
    const origCrypto = globalThis.crypto
    vi.stubGlobal('crypto', { getRandomValues: origCrypto?.getRandomValues?.bind(origCrypto) })
    try {
      expect(await computePersistedSha256Async(longDoc)).toBe(syncHash)
    } finally {
      vi.stubGlobal('crypto', origCrypto)
    }
  })

  it('supports APQ executePersisted, /graphql/stream SSE parsing, GQL-025 decide(), and A2A v1.0 in GapClient', async () => {
    const encoder = new TextEncoder()
    const calls: Array<{ url: string; method?: string; headers?: Record<string, string>; body?: any }> = []
    let apqCalls = 0

    const mockFetch = vi.fn(async function (this: unknown, url: string | URL | Request, init?: RequestInit) {
      if (this && this !== globalThis) {
        throw new TypeError("Failed to execute 'fetch' on 'Window': Illegal invocation")
      }
      const u = String(url)
      const parsedBody = typeof init?.body === 'string' ? JSON.parse(init.body) : undefined
      calls.push({
        url: u,
        method: init?.method,
        headers: init?.headers as Record<string, string>,
        body: parsedBody,
      })

      if (u.endsWith('/graphql') && parsedBody?.extensions?.persistedQuery) {
        apqCalls += 1
        if (apqCalls === 1 && !parsedBody.query) {
          return new Response(
            JSON.stringify({ errors: [{ message: 'PersistedQueryNotFound', extensions: { code: 'PERSISTED_QUERY_NOT_FOUND' } }] }),
            { status: 200, headers: { 'Content-Type': 'application/json' } },
          )
        }
        return new Response(JSON.stringify({ data: { ping: 'pong' } }), {
          status: 200,
          headers: { 'Content-Type': 'application/json' },
        })
      }

      if (u.endsWith('/graphql') && String(parsedBody?.query).includes('decide(input:')) {
        return new Response(
          JSON.stringify({
            data: {
              gap: {
                decide: {
                  status: 'ok',
                  model: 'system-one-v1',
                  router: 'laya',
                  inputTokens: 12,
                  outputTokens: 4,
                  answers: [
                    {
                      key: 'mood',
                      kind: 'CHOICE',
                      choice: 'focus',
                      confidence: 0.91,
                      probabilities: [{ key: 'focus', probability: 0.91 }],
                    },
                  ],
                },
              },
            },
          }),
          { status: 200, headers: { 'Content-Type': 'application/json' } },
        )
      }

      if (u.endsWith('/ag-ui')) {
        const body = new ReadableStream<Uint8Array>({
          start(controller) {
            controller.enqueue(
              encoder.encode(
                'data: {"type":"RUN_STARTED","threadId":"s-1","runId":"r-1"}\n\n' +
                  'data: {"type":"TOOL_CALL_START","toolCallId":"c-1","toolCallName":"gap_query"}\n\n' +
                  'data: {"type":"TOOL_CALL_END","toolCallId":"c-1"}\n\n' +
                  'data: {"type":"TEXT_MESSAGE_CONTENT","messageId":"m-1","delta":"Xin chao"}\n\n' +
                  'data: {"type":"RUN_FINISHED","threadId":"s-1","runId":"r-1","outcome":{"type":"success"}}\n\n',
              ),
            )
            controller.close()
          },
        })
        return new Response(body, {
          status: 200,
          headers: { 'Content-Type': 'text/event-stream' },
        })
      }

      if (u.includes('/graphql/stream')) {
        const body = new ReadableStream<Uint8Array>({
          start(controller) {
            controller.enqueue(
              encoder.encode(
                ': heartbeat\n\nevent: next\r\ndata: {"data":{"res":{"event":"room-state"}}}\r\n\r\nevent: complete\ndata: {}\n\n',
              ),
            )
            controller.close()
          },
        })
        return new Response(body, {
          status: 200,
          headers: { 'Content-Type': 'text/event-stream' },
        })
      }

      if (u.endsWith('/.well-known/agent-card.json')) {
        return new Response(
          JSON.stringify({
            name: 'Omni Music',
            url: 'http://127.0.0.1:37711/a2a',
            version: '1.0.0',
            protocolVersion: '1.0',
            skills: [],
          }),
          { status: 200, headers: { 'Content-Type': 'application/json' } },
        )
      }

      if (u.endsWith('/a2a')) {
        const method = parsedBody?.method
        if (method === 'ListTasks') {
          return new Response(
            JSON.stringify({ jsonrpc: '2.0', id: parsedBody.id, result: { tasks: [] } }),
            { status: 200, headers: { 'Content-Type': 'application/json' } },
          )
        }
        return new Response(
          JSON.stringify({
            jsonrpc: '2.0',
            id: parsedBody?.id,
            result: {
              task: {
                id: 'task-1',
                contextId: 'ctx-1',
                status: { state: method === 'CancelTask' ? 'TASK_STATE_CANCELED' : 'TASK_STATE_COMPLETED' },
                artifacts: [],
                history: [],
                metadata: {},
              },
            },
          }),
          { status: 200, headers: { 'Content-Type': 'application/json' } },
        )
      }

      return new Response('{}', { status: 404 })
    })

    const client = new GapClient({
      baseUrl: 'http://127.0.0.1:37711',
      token: 'sdk-tok',
      fetchImpl: mockFetch as typeof fetch,
    })

    // APQ registration + miss recovery + retry with full document
    const entry = client.registerPersistedOperation('query Ping { ping }', 'Ping')
    const apqRes = await client.executePersisted('Ping')
    expect(apqRes.data).toEqual({ ping: 'pong' })
    expect(calls[0].body.query).toBeUndefined()
    expect(calls[0].body.extensions.persistedQuery.sha256Hash).toBe(entry.sha256Hash)
    expect(calls[1].body.query).toBe('query Ping { ping }')

    // /graphql/stream SSE frame parser + onOpen callback
    expect([...parseSseBlock('event: next\ndata: {"data":{"ok":true}}\n')]).toHaveLength(1)
    let opened = false
    const frames: any[] = []
    for await (const frame of client.streamOperation(
      'subscription RoomEvents { res: roomEvents { event } }',
      undefined,
      { operationName: 'RoomEvents', onOpen: () => { opened = true } },
    )) {
      frames.push(frame)
    }
    expect(opened).toBe(true)
    expect(frames.map((f) => f.event)).toEqual(['next', 'complete'])
    expect(frames[0].data).toEqual({ data: { res: { event: 'room-state' } } })

    // /ag-ui SSE chat stream parsing
    const agUiEvents: string[] = []
    for await (const ev of client.streamAgUi({ sessionId: 's-1', prompt: 'hi' })) {
      agUiEvents.push(ev.type === 'TEXT_MESSAGE_CONTENT' ? `${ev.type}:${ev.delta}` : ev.type)
    }
    expect(agUiEvents).toEqual([
      'RUN_STARTED',
      'TOOL_CALL_START',
      'TOOL_CALL_END',
      'TEXT_MESSAGE_CONTENT:Xin chao',
      'RUN_FINISHED',
    ])

    // GQL-025 decide()
    const decision = await client.decide({
      state: 'track: Ambient Study',
      questions: [
        {
          key: 'mood',
          instructions: 'Classify mood',
          kind: 'CHOICE',
          criteria: [
            { key: 'focus', description: 'Calm instrumental' },
            { key: 'workout', description: 'High tempo' },
          ],
        },
      ],
    })
    expect(decision.answers[0]?.choice).toBe('focus')

    // A2A v1.0 helpers
    const card = await client.agentCard()
    expect(card.protocolVersion).toBe('1.0')
    const sent = await client.sendA2aMessage({
      message: { text: 'hello' },
    })
    expect((sent as any).task?.id).toBe('task-1')
    await expect(client.getA2aTask('task-1')).resolves.toMatchObject({
      task: { id: 'task-1' },
    })
    await expect(client.listA2aTasks()).resolves.toMatchObject({ tasks: [] })
    await expect(client.cancelA2aTask('task-1')).resolves.toMatchObject({
      task: { status: { state: 'TASK_STATE_CANCELED' } },
    })
  })

  it('normalizes [RoomMember] lists -> Record and coerces PlaybackTrackInput / StreamTrackInput', () => {
    const roomReq = buildGapRequest('room_get', { roomId: 'r-1' })
    expect(roomReq.query).toContain('members {')
    expect(roomReq.query).toContain('queue {')
    expect(roomReq.query).toContain('reports {')
    const normalized = roomReq.normalizeResult({
      meta: { id: 'r-1', name: 'Chill' },
      members: [
        { device_id: 'dev-a', device_name: 'Host', role: 'host' },
        { device_id: 'dev-b', device_name: 'Guest', role: 'listener' },
      ],
      queue: [],
      reports: [],
    }) as any
    expect(normalized.members['dev-a'].device_name).toBe('Host')
    expect(normalized.members['dev-b'].role).toBe('listener')

    const pubReq = buildGapRequest('publish_playback_state', {
      state: {
        device_id: 'web-1',
        device_name: 'Web',
        track: { id: 't-1', title: 'Song', duration: 245 },
        queue: [{ id: 't-2', title: 'Next', duration: 180 }],
      },
    })
    expect(pubReq.query).toContain('sync_PlaybackSnapshotInput')
    const st = pubReq.variables.snapshot as any
    expect(st.track.duration).toBe('245')
    expect(st.queue[0].duration).toBe('180')

    const streamReq = buildGapRequest('insert_stream_track', {
      track: {
        video_id: 'yt-123',
        title: 'YT',
        artist: 'Artist',
        duration: 200,
      },
    })
    expect(streamReq.query).toContain('media_StreamTrackInput')
    expect((streamReq.variables.track as any).video_id).toBe('yt-123')
  })

  it('streamAgUiChat emits live deltas and resets pre-tool chatter on multi-turn runs', async () => {
    setAuthToken('stream-test-tok')
    const encoder = new TextEncoder()
    g.fetch = vi.fn().mockResolvedValue(
      new Response(
        new ReadableStream<Uint8Array>({
          start(controller) {
            controller.enqueue(
              encoder.encode(
                'data: {"type":"RUN_STARTED","threadId":"s-2","runId":"r-2"}\n\n' +
                  'data: {"type":"TEXT_MESSAGE_START","messageId":"pre-1","role":"assistant"}\n\n' +
                  'data: {"type":"TEXT_MESSAGE_CONTENT","messageId":"pre-1","delta":"De toi kiem..."}\n\n' +
                  'data: {"type":"TOOL_CALL_START","toolCallId":"tc-1","toolCallName":"gap_query"}\n\n' +
                  'data: {"type":"TOOL_CALL_END","toolCallId":"tc-1"}\n\n' +
                  'data: {"type":"TEXT_MESSAGE_START","messageId":"fin-1","role":"assistant"}\n\n' +
                  'data: {"type":"TEXT_MESSAGE_CONTENT","messageId":"fin-1","delta":"Xong "}\n\n' +
                  'data: {"type":"TEXT_MESSAGE_CONTENT","messageId":"fin-1","delta":"roi!"}\n\n' +
                  'data: {"type":"RUN_FINISHED","threadId":"s-2","runId":"r-2","outcome":{"type":"success"}}\n\n',
              ),
            )
            controller.close()
          },
        }),
        { status: 200, headers: { 'Content-Type': 'text/event-stream' } },
      ),
    )

    let resets = 0
    const chunks: string[] = []
    const res = await streamAgUiChat(
      { sessionId: 's-2', deviceId: 'web-1', prompt: 'Mo phong nghe' },
      {
        onTextReset: () => {
          resets += 1
        },
        onTextDelta: (_d, acc) => {
          chunks.push(acc)
        },
      },
    )
    expect(resets).toBe(1)
    expect(chunks).toEqual(['De toi kiem...', 'Xong ', 'Xong roi!'])
    expect(res.text).toBe('Xong roi!')
  })

  it('set_agent_settings and get_agent_settings support fastAgentModel, gapResponseCacheEnabled, and GAP transports', () => {
    const getReq = buildGapRequest('get_agent_settings')
    expect(getReq.query).toContain('fast_agent_model')
    expect(getReq.query).toContain('gap_response_cache_enabled')
    expect(getReq.query).toContain('gap_local_ipc_enabled')
    expect(getReq.query).toContain('gap_offline_lan_pqc_enabled')
    expect(getReq.query).toContain('gap_offline_lan_port')

    const setReq = buildGapRequest('set_agent_settings', {
      agentModel: 'ollama/gemma4:31b-cloud',
      apiBaseUrl: 'https://ollama.com',
      fastAgentModel: 'ollama/qwen3:1.7b',
      gapResponseCacheEnabled: true,
      gapLocalIpcEnabled: true,
      gapOfflineLanPqcEnabled: true,
      gapOfflineLanPort: 37712,
    })
    expect(setReq.query).toContain('$fastAgentModel: String')
    expect(setReq.query).toContain('$gapResponseCacheEnabled: Boolean')
    expect(setReq.query).toContain('$gapLocalIpcEnabled: Boolean')
    expect(setReq.query).toContain('$gapOfflineLanPqcEnabled: Boolean')
    expect(setReq.query).toContain('$gapOfflineLanPort: Int')
    expect(setReq.variables).toEqual({
      agentModel: 'ollama/gemma4:31b-cloud',
      apiBaseUrl: 'https://ollama.com',
      fastAgentModel: 'ollama/qwen3:1.7b',
      gapResponseCacheEnabled: true,
      gapLocalIpcEnabled: true,
      gapOfflineLanPqcEnabled: true,
      gapOfflineLanPort: 37712,
    })

    const clearReq = buildGapRequest('set_agent_settings', {
      fastAgentModel: '',
      gapResponseCacheEnabled: false,
    })
    expect(clearReq.variables).toEqual({
      fastAgentModel: '',
      gapResponseCacheEnabled: false,
    })
  })
})
