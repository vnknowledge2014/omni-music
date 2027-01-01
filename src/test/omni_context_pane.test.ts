import { describe, it, expect, beforeEach, vi } from 'vitest'
import { GapClient } from '../lib/gapClient'
import {
  A2A_DEFAULT_SESSION_ID,
  buildAgentContextPayload,
  formatActiveToolStatus,
  shouldPersistExternalSessionId,
} from '../lib/omniContextHelpers'
import { i18n } from '../lib/i18n/index.svelte'

describe('OmniContextPane helpers (Wave 5 G13 & G19)', () => {
  beforeEach(() => {
    localStorage.clear()
  })

  it('includes source_type, file_path, resolved yt: video_id, buffering, and mirroring fields', () => {
    const raw = buildAgentContextPayload({
      currentTrack: {
        id: 'stream_1',
        title: 'Bittersweet',
        artist: 'Madison Beer',
        album: 'YouTube Stream',
        duration: '3:24',
        source_type: 'stream',
        file_path: 'yt:abc123XYZ_-',
      },
      isPlaying: true,
      isBuffering: false,
      bufferProgress: 100,
      isMirroring: true,
      activeDeviceName: 'MacBook Pro',
      currentTime: 51.2,
      volume: 0.8,
      isShuffle: false,
      repeatMode: 'off',
      autoEqEnabled: true,
      activeTab: 'artists',
      playbackMode: 'mix',
      activeCollectionTitle: 'Mix - Madison Beer',
      lastPlaybackError: 'ERROR: [youtube] RDYcpMVsvK8: This video is unavailable',
    })

    const parsed = JSON.parse(raw)
    expect(parsed.id).toBe('stream_1')
    expect(parsed.source_type).toBe('stream')
    expect(parsed.file_path).toBe('yt:abc123XYZ_-')
    expect(parsed.video_id).toBe('abc123XYZ_-')
    expect(parsed.isPlaying).toBe(true)
    expect(parsed.isMirroring).toBe(true)
    expect(parsed.activeDeviceName).toBe('MacBook Pro')
    expect(parsed.autoEqEnabled).toBe(true)
    expect(parsed.activeTab).toBe('artists')
    expect(parsed.playbackMode).toBe('mix')
    expect(parsed.activeCollectionTitle).toBe('Mix - Madison Beer')
    expect(parsed.lastPlaybackError).toContain('RDYcpMVsvK8')
  })

  it('builds a complete idle context payload when no track is loaded', () => {
    const parsed = JSON.parse(
      buildAgentContextPayload({
        currentTrack: null,
        isPlaying: false,
        isBuffering: false,
        bufferProgress: null,
        isMirroring: false,
        activeDeviceName: null,
        currentTime: 0,
        volume: 0.65,
        isShuffle: true,
        repeatMode: 'all',
        autoEqEnabled: false,
      }),
    )

    expect(parsed.id).toBeNull()
    expect(parsed.video_id).toBeNull()
    expect(parsed.source_type).toBeNull()
    expect(parsed.isPlaying).toBe(false)
    expect(parsed.volume).toBe(0.65)
    expect(parsed.isShuffle).toBe(true)
    expect(parsed.repeatMode).toBe('all')
    expect(parsed.activeTab).toBeNull()
  })

  it('formats live tool execution status across all 3 locales', () => {
    for (const locale of ['en', 'vi', 'zh'] as const) {
      i18n.setLocale(locale)
      const thinking = formatActiveToolStatus(null, i18n.t)
      const web = formatActiveToolStatus('web_search', i18n.t)
      const lyrics = formatActiveToolStatus('get_lyric', i18n.t)
      const eq = formatActiveToolStatus('search_headphone_eq', i18n.t)
      const custom = formatActiveToolStatus('fix_metadata', i18n.t)

      expect(thinking).not.toContain('omni_context.')
      expect(web).not.toContain('omni_context.')
      expect(lyrics).not.toContain('omni_context.')
      expect(eq).not.toContain('omni_context.')
      expect(custom).toContain('fix_metadata')
    }
  })

  it('does not permanently persist omni-a2a-default-session into localStorage', () => {
    expect(shouldPersistExternalSessionId(A2A_DEFAULT_SESSION_ID)).toBe(false)
    expect(shouldPersistExternalSessionId('')).toBe(false)
    expect(shouldPersistExternalSessionId('   ')).toBe(false)
    expect(shouldPersistExternalSessionId('user-uuid-1234')).toBe(true)
  })

  it('sends roomMemberToken via X-Omni-Room-Member-Token header and excludes it from JSON body', async () => {
    let capturedHeaders: Record<string, string> = {}
    let capturedBody = ''
    const fetchMock = vi.fn(async (_url: string | URL | Request, init?: RequestInit) => {
      capturedHeaders = Object.fromEntries(new Headers(init?.headers).entries())
      capturedBody = String(init?.body ?? '')
      return new Response('data: {"type":"RUN_FINISHED","timestamp":1}\n\n', {
        status: 200,
        headers: { 'Content-Type': 'text/event-stream' },
      })
    })
    const client = new GapClient({
      baseUrl: 'http://127.0.0.1:37711',
      token: 'tok-test',
      fetchImpl: fetchMock as unknown as typeof fetch,
    })

    for await (const _ev of client.streamAgUi({
      sessionId: 'sess-room',
      deviceId: 'guest-dev-1',
      prompt: 'Suggest Golden',
      contextJson: '{"room":{"id":"r1","role":"listener"}}',
      roomMemberToken: 'secret-room-member-token-123',
    })) {
      // consume SSE
    }

    expect(capturedHeaders['x-omni-room-member-token']).toBe('secret-room-member-token-123')
    expect(capturedBody).not.toContain('secret-room-member-token-123')
    expect(capturedBody).not.toContain('roomMemberToken')
  })
})
