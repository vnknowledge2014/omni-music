/**
 * Tests for the transport abstraction that lets the same UI run inside the
 * Tauri WebView and in a plain browser.
 */
import { describe, it, expect, beforeEach, afterEach, vi } from 'vitest'
import {
  isTauri,
  apiBaseUrl,
  fileUrl,
  call,
  subscribe,
  setAuthToken,
  AUTH_FAILED_EVENT,
  BackendError,
} from '../lib/backend'
import { invoke as tauriInvoke } from '@tauri-apps/api/core'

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

describe('host detection', () => {
  it('reports browser mode when Tauri internals are absent', () => {
    expect(isTauri()).toBe(false)
  })

  it('reports Tauri mode when the internals object exists', () => {
    withTauri(() => expect(isTauri()).toBe(true))
  })
})

describe('fileUrl', () => {
  it('produces an HTTP url in browser mode', () => {
    const u = fileUrl('/music/a b.mp3')
    expect(u).toContain('/api/file?path=')
    // The path must be encoded so spaces and slashes survive.
    expect(u).toContain(encodeURIComponent('/music/a b.mp3'))
  })

  it('produces an omni:// url inside Tauri', () => {
    withTauri(() => expect(fileUrl('/music/a.mp3')).toContain('omni'))
  })

  it('includes the auth token when one is set', () => {
    setAuthToken('secret-token')
    try {
      expect(fileUrl('/music/a.mp3')).toContain('token=secret-token')
    } finally {
      localStorage.removeItem('omni_server_token')
    }
  })
})

describe('apiBaseUrl', () => {
  afterEach(() => localStorage.removeItem('omni_server_url'))

  it('honours an explicit override', () => {
    localStorage.setItem('omni_server_url', 'http://192.168.1.9:37711/')
    // Trailing slash is trimmed so paths concatenate cleanly.
    expect(apiBaseUrl()).toBe('http://192.168.1.9:37711')
  })
})

describe('call()', () => {
  beforeEach(() => {
    vi.restoreAllMocks()
    localStorage.removeItem('omni_server_token')
  })

  it('routes through Tauri gap_execute IPC when inside the WebView', async () => {
    await withTauri(async () => {
      vi.mocked(tauriInvoke).mockResolvedValueOnce({
        data: { res: [{ id: 'trk-1', title: 'Test' }] },
        errors: [],
      })
      const out = await call<{ id: string }[]>('get_tracks', { id: 'trk-1' })
      expect(out).toEqual([{ id: 'trk-1', title: 'Test' }])
      expect(tauriInvoke).toHaveBeenCalledWith(
        'gap_execute',
        expect.objectContaining({
          operationName: 'get_tracks',
          query: expect.stringContaining('getTracks'),
          variables: { id: 'trk-1' },
        }),
      )
    })
  })

  it('POSTs GAP-QL envelopes to /graphql in browser mode', async () => {
    const fetchMock = vi.fn().mockResolvedValue({
      ok: true,
      status: 200,
      json: async () => ({ data: { res: [{ id: '1' }] }, errors: [] }),
    })
    g.fetch = fetchMock
    const out = await call<{ id: string }[]>('search_tracks', { query: 'x' })
    expect(out).toEqual([{ id: '1' }])
    const [url, init] = fetchMock.mock.calls[0]
    expect(url).toContain('/graphql?op=search_tracks')
    expect(init.method).toBe('POST')
    const parsed = JSON.parse(init.body)
    expect(parsed.operationName).toBe('search_tracks')
    expect(parsed.query).toContain('searchTracks')
    expect(parsed.variables).toEqual({ query: 'x' })
  })

  it('sends the bearer token and Idempotency-Key on mutations when configured', async () => {
    const fetchMock = vi.fn().mockResolvedValue({
      ok: true,
      status: 204,
      json: async () => null,
    })
    g.fetch = fetchMock
    setAuthToken('abc123')
    try {
      await call('audio_stop')
      const headers = fetchMock.mock.calls[0][1].headers
      expect(headers.Authorization).toBe('Bearer abc123')
      expect(typeof headers['Idempotency-Key']).toBe('string')
      expect(headers['Idempotency-Key'].length).toBeGreaterThan(10)
    } finally {
      localStorage.removeItem('omni_server_token')
    }
  })

  it('blocks desktop-only commands client-side in browser mode with BackendError 403', async () => {
    const fetchMock = vi.fn()
    g.fetch = fetchMock
    await expect(call('audio_pause')).rejects.toMatchObject({
      name: 'BackendError',
      status: 403,
    })
    await expect(call('clear_api_key')).rejects.toMatchObject({
      name: 'BackendError',
      status: 403,
    })
    await expect(call('stream_youtube_search')).rejects.toMatchObject({
      name: 'BackendError',
      status: 403,
    })
    expect(fetchMock).not.toHaveBeenCalled()
  })

  it('surfaces the server error message, mirroring Tauri Err(String)', async () => {
    g.fetch = vi.fn().mockResolvedValue({
      ok: false,
      status: 400,
      json: async () => ({ error: 'Track not found' }),
    })
    await expect(call('get_tracks')).rejects.toThrow('Track not found')
  })

  it('attaches the status code to BackendError', async () => {
    g.fetch = vi.fn().mockResolvedValue({
      ok: false,
      status: 401,
      json: async () => ({ error: 'unauthorized' }),
    })
    await expect(call('get_tracks')).rejects.toMatchObject({
      name: 'BackendError',
      status: 401,
    })
  })

  it('treats 204 as an empty result', async () => {
    g.fetch = vi.fn().mockResolvedValue({ ok: true, status: 204, json: async () => null })
    await expect(call('audio_stop')).resolves.toBeUndefined()
  })

  it('still rejects when the error body is not JSON', async () => {
    g.fetch = vi.fn().mockResolvedValue({
      ok: false,
      status: 500,
      json: async () => {
        throw new Error('not json')
      },
    })
    await expect(call('get_tracks')).rejects.toThrow('HTTP 500')
  })

  it('exempts global_search from the 12s default HTTP AbortController timeout', async () => {
    const fetchMock = vi.fn().mockResolvedValue({
      ok: true,
      status: 200,
      json: async () => ({ data: { res: { local_tracks: [], youtube_tracks: [] } }, errors: [] }),
    })
    g.fetch = fetchMock

    await call('global_search', { query: 'chuc be ngu ngon', source: 'youtube', yt_limit: 20 })
    await call('get_tracks')

    const globalSearchInit = fetchMock.mock.calls[0]?.[1]
    const getTracksInit = fetchMock.mock.calls[1]?.[1]
    expect(globalSearchInit.signal).toBeUndefined()
    expect(getTracksInit.signal).toBeDefined()
  })
})

describe('authState RBAC pre-load and read-only guest guards', () => {
  it('stays fail-closed in browser mode before get_auth_info loads and for read-only guests', async () => {
    const { authState } = await import('../lib/authState.svelte')
    authState.reset()

    expect(authState.loaded).toBe(false)
    expect(authState.canPlayback).toBe(false)
    expect(authState.canWrite).toBe(false)

    authState.setAuthInfo({ permission: 'read', is_guest: true })
    expect(authState.loaded).toBe(true)
    expect(authState.isGuest).toBe(true)
    expect(authState.canPlayback).toBe(false)
    expect(authState.canWrite).toBe(false)

    authState.setAuthInfo({ permission: 'playback', is_guest: true })
    expect(authState.canPlayback).toBe(true)
    expect(authState.canWrite).toBe(false)

    withTauri(() => {
      expect(authState.canPlayback).toBe(true)
      expect(authState.canWrite).toBe(true)
    })

    authState.reset()
  })
})

describe('BackendError', () => {
  it('is an Error subclass', () => {
    const e = new BackendError('boom', 500)
    expect(e).toBeInstanceOf(Error)
    expect(e.status).toBe(500)
  })
})

describe('GAP subscription stream 401 auth failure', () => {
  it('fires AUTH_FAILED_EVENT when /graphql/stream rejects an expired/rotated token (401)', async () => {
    const origFetch = g.fetch
    const hadWindow = 'window' in g
    const origWindow = g.window
    const mockWindow = origWindow ?? new EventTarget()
    g.window = mockWindow
    const streamUrls: string[] = []

    g.fetch = vi.fn(async (url: string) => {
      streamUrls.push(String(url))
      return { status: 401, ok: false, text: async () => 'Unauthorized' }
    })

    let authFailedFired = false
    const onAuthFailed = () => {
      authFailedFired = true
    }
    mockWindow.addEventListener(AUTH_FAILED_EVENT, onAuthFailed)

    try {
      setAuthToken('stale-guest-token')
      const unlisten = await subscribe('room-state', () => {})
      await new Promise((r) => setTimeout(r, 20))

      expect(streamUrls.some((u) => u.includes('/graphql/stream'))).toBe(true)
      expect(authFailedFired).toBe(true)
      expect(localStorage.getItem('omni_server_token')).toBeNull()
      unlisten()
    } finally {
      mockWindow.removeEventListener(AUTH_FAILED_EVENT, onAuthFailed)
      localStorage.removeItem('omni_server_token')
      g.fetch = origFetch
      if (hadWindow) g.window = origWindow
      else delete g.window
    }
  })

  it('probes get_auth_info when /graphql/stream drops and fires AUTH_FAILED_EVENT on 401', async () => {
    const origFetch = g.fetch
    const hadWindow = 'window' in g
    const origWindow = g.window
    const mockWindow = origWindow ?? new EventTarget()
    g.window = mockWindow

    g.fetch = vi.fn(async (url: string) => {
      if (String(url).includes('/graphql/stream')) {
        return {
          status: 200,
          ok: true,
          body: new ReadableStream({
            start(controller) {
              controller.error(new Error('stream dropped'))
            },
          }),
        }
      }
      return { status: 401, ok: false }
    })

    let authFailedFired = false
    const onAuthFailed = () => {
      authFailedFired = true
    }
    mockWindow.addEventListener(AUTH_FAILED_EVENT, onAuthFailed)

    try {
      setAuthToken('stale-guest-token')
      const unlisten = await subscribe('room-state', () => {})
      await new Promise((r) => setTimeout(r, 30))

      expect(authFailedFired).toBe(true)
      expect(localStorage.getItem('omni_server_token')).toBeNull()
      unlisten()
    } finally {
      mockWindow.removeEventListener(AUTH_FAILED_EVENT, onAuthFailed)
      localStorage.removeItem('omni_server_token')
      g.fetch = origFetch
      if (hadWindow) g.window = origWindow
      else delete g.window
    }
  })
})
