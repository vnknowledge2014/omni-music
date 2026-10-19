/**
 * Tests for the transport abstraction that lets the same UI run inside the
 * Tauri WebView and in a plain browser.
 */
import { describe, it, expect, beforeEach, afterEach, vi } from 'vitest'
import { isTauri, apiBaseUrl, fileUrl, call, setAuthToken, BackendError } from '../lib/backend'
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

  it('routes through Tauri IPC when inside the WebView', async () => {
    await withTauri(async () => {
      await call('get_tracks', { a: 1 })
      expect(tauriInvoke).toHaveBeenCalledWith('get_tracks', { a: 1 })
    })
  })

  it('POSTs to the HTTP API in browser mode', async () => {
    const fetchMock = vi.fn().mockResolvedValue({
      ok: true,
      status: 200,
      json: async () => [{ id: '1' }],
    })
    g.fetch = fetchMock
    const out = await call<{ id: string }[]>('get_tracks', { q: 'x' })
    expect(out).toEqual([{ id: '1' }])
    const [url, init] = fetchMock.mock.calls[0]
    expect(url).toContain('/api/command/get_tracks')
    expect(init.method).toBe('POST')
    expect(JSON.parse(init.body)).toEqual({ q: 'x' })
  })

  it('sends the bearer token when configured', async () => {
    const fetchMock = vi.fn().mockResolvedValue({ ok: true, status: 204, json: async () => null })
    g.fetch = fetchMock
    setAuthToken('abc123')
    try {
      await call('audio_pause')
      expect(fetchMock.mock.calls[0][1].headers.Authorization).toBe('Bearer abc123')
    } finally {
      localStorage.removeItem('omni_server_token')
    }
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
    await expect(call('audio_pause')).resolves.toBeUndefined()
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
})

describe('BackendError', () => {
  it('is an Error subclass', () => {
    const e = new BackendError('boom', 500)
    expect(e).toBeInstanceOf(Error)
    expect(e.status).toBe(500)
  })
})
