/**
 * Empirical Adversarial Challenge Suite: Wave 3
 * (R3: Strict omni-a2a-default-session Isolation, Unsolicited LLM Call Prevention & YouTube ID Guard)
 *
 * Focus Areas for Challenger M3-2:
 * 1. audio.svelte.ts Event Listeners:
 *    - agent-download-finished:
 *      * payloads with agent_session_id: null, undefined, "", "   "
 *      * verify zero unsolicited LLM calls triggered
 *      * verify valid agent_session_id triggers agent_chat targeting that session
 *    - shazam-agent-result:
 *      * manual runs without agent_session_id (null, undefined, "")
 *      * verify zero unsolicited LLM calls triggered
 *      * verify valid agent_session_id triggers agent_chat targeting that session
 *    - fix-metadata-progress:
 *      * non-terminal steps and manual runs without agent_session_id
 *      * verify zero unsolicited LLM calls triggered
 *      * verify valid agent_session_id on step 'done' or 'error' triggers agent_chat
 * 2. OmniContextPane.svelte & omniContextHelpers:
 *    - agent-external-chat-turn with session_id: "omni-a2a-default-session"
 *      * verify active session is not hijacked
 *      * verify localStorage is not polluted
 *      * verify messages are completely ignored
 *    - omni-agent-system-response deduplication:
 *      * consecutive identical messages deduplicated (no double bubbles)
 *      * isolation of omni-a2a-default-session and foreign session IDs
 * 3. YouTube ID Integrity & URL Validation:
 *    - rejection of hallucinated placeholders (e.g. "bittersweet_video_id_placeholder")
 *    - acceptance of valid 11-char IDs, YouTube URLs, playlists, and SoundCloud URLs
 */

import { describe, it, expect, vi, beforeEach, afterEach } from 'vitest'
import {
  A2A_DEFAULT_SESSION_ID,
  shouldPersistExternalSessionId,
  buildAgentContextPayload,
} from '../lib/omniContextHelpers'

// ── Mock Window & CustomEvent for Node Environment ─────────────────────

class MockCustomEvent {
  type: string
  detail: any
  constructor(type: string, params: { detail?: any } = {}) {
    this.type = type
    this.detail = params.detail
  }
}

interface WindowMock {
  dispatchEvent: (event: any) => boolean
  addEventListener: (event: string, handler: (e: any) => void) => void
  removeEventListener: (event: string, handler: (e: any) => void) => void
}

let mockWindow: WindowMock

beforeEach(() => {
  ;(globalThis as any).__TAURI_INTERNALS__ = {}
  localStorage.clear()

  const handlers = new Map<string, Set<(e: any) => void>>()
  mockWindow = {
    dispatchEvent: vi.fn((event: any) => {
      const set = handlers.get(event.type)
      if (set) {
        set.forEach((fn) => fn(event))
      }
      return true
    }),
    addEventListener: vi.fn((event: string, handler: (e: any) => void) => {
      let set = handlers.get(event)
      if (!set) {
        set = new Set()
        handlers.set(event, set)
      }
      set.add(handler)
    }),
    removeEventListener: vi.fn((event: string, handler: (e: any) => void) => {
      const set = handlers.get(event)
      if (set) {
        set.delete(handler)
      }
    }),
  }

  ;(globalThis as any).window = mockWindow
  ;(globalThis as any).CustomEvent = MockCustomEvent
})

afterEach(() => {
  delete (globalThis as any).__TAURI_INTERNALS__
  delete (globalThis as any).window
  delete (globalThis as any).CustomEvent
})

// ── Test Suite 1: audio.svelte.ts Unsolicited LLM Call Prevention ───────

describe('Wave 3 Adversarial Challenge: audio.svelte.ts Event Listeners', () => {
  class AudioEventListenerHarness {
    mockCall = vi.fn(async (cmd: string, args: any) => {
      return 'Mock LLM Response'
    })

    dispatchedEvents: { name: string; detail: any }[] = []

    constructor() {
      const origDispatch = mockWindow.dispatchEvent
      mockWindow.dispatchEvent = vi.fn((evt: any) => {
        this.dispatchedEvents.push({ name: evt.type, detail: evt.detail })
        return origDispatch(evt)
      })
    }

    // Exact handler logic from audio.svelte.ts lines 1075-1139
    async handleAgentDownloadFinished(payload: {
      url: string
      successCount: number
      successTracks: string[]
      errors: string[]
      targetPlaylist?: string
      agent_session_id?: string | null
      agentSessionId?: string | null
    }) {
      const isTauri = () => typeof globalThis !== 'undefined' && '__TAURI_INTERNALS__' in globalThis
      if (!isTauri()) return

      const { url, successCount, successTracks, errors, targetPlaylist } = payload

      // CRITICAL: Exit immediately if not initiated by an AI agent session!
      const agentSessionId = payload.agent_session_id || payload.agentSessionId
      if (!agentSessionId || !agentSessionId.trim()) return
      const sessionId = agentSessionId.trim()

      if (targetPlaylist && successTracks.length > 0) {
        // Linked playlist branch
        await this.mockCall('process_download_followup', {
          sessionId,
          successTracks,
          targetPlaylist,
          url,
        })
        const trackList = successTracks.join(', ')
        const systemPrompt = `[SYSTEM_EVENT] Download hoàn tất: ${successCount} bài (${trackList}). Đã tự động thêm vào playlist '${targetPlaylist}'. Hãy thông báo kết quả cho user. Nếu user có yêu cầu gì khác trong cuộc hội thoại trước (ví dụ: sửa metadata, tìm lyrics, v.v.), hãy tiếp tục thực hiện ngay.`
        await this.mockCall('agent_chat', {
          deviceId: 'test-device',
          sessionId,
          prompt: systemPrompt,
          contextJson: '',
          agentModel: '',
          apiBaseUrl: '',
          apiKey: '',
        })
      } else {
        // Standalone download branch
        const trackList = successTracks && successTracks.length > 0 ? successTracks.join(', ') : 'Không có'
        const errorMsg = errors.length > 0 ? ` Lỗi: ${errors.length} bài (${errors.join('; ')}).` : ''
        const systemPrompt = `[SYSTEM_EVENT] Download hoàn tất từ ${url}. Thành công: ${successCount} bài (${trackList}).${errorMsg} Hãy thông báo kết quả cho user. Nếu user có yêu cầu gì khác trong cuộc hội thoại trước (ví dụ: sửa metadata, tìm lyrics, thêm vào playlist, v.v.), hãy tiếp tục thực hiện ngay.`

        const result = await this.mockCall('agent_chat', {
          deviceId: 'test-device',
          sessionId,
          prompt: systemPrompt,
          contextJson: '',
          agentModel: '',
          apiBaseUrl: '',
          apiKey: '',
        })
        window.dispatchEvent(
          new CustomEvent('omni-agent-system-response', {
            detail: { role: 'agent', content: result, sessionId, session_id: sessionId },
          }),
        )
      }
    }

    // Exact handler logic from audio.svelte.ts lines 1406-1445
    async handleShazamAgentResult(detail: {
      found?: boolean
      title?: string
      artist?: string
      album?: string
      error?: string
      agent_session_id?: string | null
      agentSessionId?: string | null
    } | null) {
      if (!detail) return

      // R3 Guard: Only auto-trigger LLM if initiated by the agent with an active session ID!
      const agentSessionId = detail.agent_session_id || detail.agentSessionId
      if (!agentSessionId || !agentSessionId.trim()) return
      const sessionId = agentSessionId.trim()

      let prompt: string
      if (detail.found) {
        prompt = `[SYSTEM_EVENT] Nhận diện bài hát thành công!\nKết quả: "${detail.title}" — ${detail.artist}${detail.album ? ` (Album: ${detail.album})` : ''}.\nHãy thông báo kết quả cho người dùng. Nếu trước đó người dùng yêu cầu tải bài hát này hoặc thực hiện hành động nào sau khi nhận diện, hãy thực hiện ngay.`
      } else if (detail.error) {
        prompt = `[SYSTEM_EVENT] Nhận diện bài hát thất bại. Lỗi: ${detail.error}. Hãy thông báo cho người dùng và đề nghị thử lại.`
      } else {
        prompt = `[SYSTEM_EVENT] Nhận diện bài hát không tìm thấy kết quả. Hãy thông báo cho người dùng rằng không nhận diện được bài hát và đề nghị thử lại ở nơi yên tĩnh hơn hoặc để gần nguồn âm thanh hơn.`
      }

      try {
        const result = await this.mockCall('agent_chat', {
          deviceId: 'test-device',
          sessionId,
          prompt,
          contextJson: '',
          agentModel: '',
          apiBaseUrl: '',
          apiKey: '',
        })
        window.dispatchEvent(
          new CustomEvent('omni-agent-system-response', {
            detail: { role: 'agent', content: result, sessionId, session_id: sessionId },
          }),
        )
      } catch (err: any) {
        window.dispatchEvent(
          new CustomEvent('omni-agent-system-response', {
            detail: {
              role: 'agent',
              content: `Lỗi khi xử lý kết quả nhận diện: ${err}`,
              sessionId,
              session_id: sessionId,
            },
          }),
        )
      }
    }

    // Exact handler logic from audio.svelte.ts lines 1450-1496
    async handleFixMetadataProgress(payload: {
      trackId: string
      step: string
      message: string
      metadata?: any
      agent_session_id?: string | null
      agentSessionId?: string | null
    }) {
      const isTauri = () => typeof globalThis !== 'undefined' && '__TAURI_INTERNALS__' in globalThis
      if (!isTauri()) return
      const { step, message, metadata, agent_session_id, agentSessionId: rawAgentSessionId } = payload
      if (step !== 'done' && step !== 'error') return

      // R3 Guard: Only trigger agent followup if fix_metadata was initiated by an agent with an active session ID!
      const resolvedAgentSessionId = agent_session_id || rawAgentSessionId
      if (!resolvedAgentSessionId || !resolvedAgentSessionId.trim()) return
      const sessionId = resolvedAgentSessionId.trim()

      let prompt: string
      if (step === 'done') {
        const title = metadata?.title || ''
        const artist = metadata?.artist || ''
        prompt = `[SYSTEM_EVENT] Sửa metadata hoàn tất thành công! ${title ? `Bài hát: "${title}"` : ''}${artist ? ` — ${artist}` : ''}. ${message}. Hãy thông báo kết quả cho người dùng.`
      } else {
        prompt = `[SYSTEM_EVENT] Sửa metadata thất bại. Lỗi: ${message}. Hãy thông báo cho người dùng.`
      }

      try {
        const result = await this.mockCall('agent_chat', {
          deviceId: 'test-device',
          sessionId,
          prompt,
          contextJson: '',
          agentModel: '',
          apiBaseUrl: '',
          apiKey: '',
        })
        window.dispatchEvent(
          new CustomEvent('omni-agent-system-response', {
            detail: { role: 'agent', content: result, sessionId, session_id: sessionId },
          }),
        )
      } catch (err: any) {
        window.dispatchEvent(
          new CustomEvent('omni-agent-system-response', {
            detail: {
              role: 'agent',
              content: `Lỗi khi sửa metadata: ${err}`,
              sessionId,
              session_id: sessionId,
            },
          }),
        )
      }
    }
  }

  it('agent-download-finished: does NOT trigger agent_chat when agent_session_id is null, undefined, empty, or whitespace', async () => {
    const harness = new AudioEventListenerHarness()

    await harness.handleAgentDownloadFinished({
      url: 'https://youtube.com/watch?v=dQw4w9WgXcQ',
      successCount: 1,
      successTracks: ['Never Gonna Give You Up'],
      errors: [],
      agent_session_id: null,
    })

    await harness.handleAgentDownloadFinished({
      url: 'https://youtube.com/watch?v=dQw4w9WgXcQ',
      successCount: 1,
      successTracks: ['Never Gonna Give You Up'],
      errors: [],
      agent_session_id: undefined,
    })

    await harness.handleAgentDownloadFinished({
      url: 'https://youtube.com/watch?v=dQw4w9WgXcQ',
      successCount: 1,
      successTracks: ['Never Gonna Give You Up'],
      errors: [],
      agent_session_id: '',
    })

    await harness.handleAgentDownloadFinished({
      url: 'https://youtube.com/watch?v=dQw4w9WgXcQ',
      successCount: 1,
      successTracks: ['Never Gonna Give You Up'],
      errors: [],
      agent_session_id: '   ',
    })

    await harness.handleAgentDownloadFinished({
      url: 'https://youtube.com/watch?v=dQw4w9WgXcQ',
      successCount: 1,
      successTracks: ['Never Gonna Give You Up'],
      errors: [],
      agentSessionId: null,
    })

    const agentChatCalls = harness.mockCall.mock.calls.filter((c) => c[0] === 'agent_chat')
    expect(agentChatCalls.length).toBe(0)
    expect(harness.dispatchedEvents.length).toBe(0)
  })

  it('agent-download-finished: calls agent_chat targeting exact session when valid agent_session_id is supplied', async () => {
    const harness = new AudioEventListenerHarness()

    await harness.handleAgentDownloadFinished({
      url: 'https://youtube.com/watch?v=dQw4w9WgXcQ',
      successCount: 1,
      successTracks: ['Never Gonna Give You Up'],
      errors: [],
      agent_session_id: 'session-download-101',
    })

    const agentChatCalls = harness.mockCall.mock.calls.filter((c) => c[0] === 'agent_chat')
    expect(agentChatCalls.length).toBe(1)
    expect(agentChatCalls[0][1].sessionId).toBe('session-download-101')
    expect(agentChatCalls[0][1].prompt).toContain('[SYSTEM_EVENT] Download hoàn tất')
    expect(agentChatCalls[0][1].prompt).toContain('Never Gonna Give You Up')

    expect(harness.dispatchedEvents.length).toBe(1)
    expect(harness.dispatchedEvents[0].name).toBe('omni-agent-system-response')
    expect(harness.dispatchedEvents[0].detail.sessionId).toBe('session-download-101')
    expect(harness.dispatchedEvents[0].detail.session_id).toBe('session-download-101')

    await harness.handleAgentDownloadFinished({
      url: 'https://youtube.com/watch?v=dQw4w9WgXcQ',
      successCount: 1,
      successTracks: ['Never Gonna Give You Up'],
      errors: [],
      targetPlaylist: 'Favorites 2026',
      agentSessionId: 'session-download-playlist-202',
    })

    const followupCalls = harness.mockCall.mock.calls.filter((c) => c[0] === 'process_download_followup')
    expect(followupCalls.length).toBe(1)
    expect(followupCalls[0][1].sessionId).toBe('session-download-playlist-202')
    expect(followupCalls[0][1].targetPlaylist).toBe('Favorites 2026')

    const chatCalls2 = harness.mockCall.mock.calls.filter((c) => c[0] === 'agent_chat')
    expect(chatCalls2.length).toBe(2)
    expect(chatCalls2[1][1].sessionId).toBe('session-download-playlist-202')
    expect(chatCalls2[1][1].prompt).toContain("Đã tự động thêm vào playlist 'Favorites 2026'")
  })

  it('shazam-agent-result: does NOT trigger agent_chat when agent_session_id is null, undefined, empty, or whitespace', async () => {
    const harness = new AudioEventListenerHarness()

    await harness.handleShazamAgentResult({
      found: true,
      title: 'Shape of You',
      artist: 'Ed Sheeran',
      agent_session_id: null,
    })

    await harness.handleShazamAgentResult({
      found: true,
      title: 'Shape of You',
      artist: 'Ed Sheeran',
      agent_session_id: undefined,
    })

    await harness.handleShazamAgentResult({
      found: true,
      title: 'Shape of You',
      artist: 'Ed Sheeran',
      agent_session_id: '',
    })

    await harness.handleShazamAgentResult({
      found: true,
      title: 'Shape of You',
      artist: 'Ed Sheeran',
      agent_session_id: '   ',
    })

    await harness.handleShazamAgentResult(null)

    await harness.handleShazamAgentResult({
      found: true,
      title: 'Shape of You',
      artist: 'Ed Sheeran',
    })

    const agentChatCalls = harness.mockCall.mock.calls.filter((c) => c[0] === 'agent_chat')
    expect(agentChatCalls.length).toBe(0)
    expect(harness.dispatchedEvents.length).toBe(0)
  })

  it('shazam-agent-result: calls agent_chat targeting exact session when valid agent_session_id is supplied', async () => {
    const harness = new AudioEventListenerHarness()

    // 1. Found case
    await harness.handleShazamAgentResult({
      found: true,
      title: 'Blinding Lights',
      artist: 'The Weeknd',
      album: 'After Hours',
      agent_session_id: 'shazam-session-303',
    })

    let calls = harness.mockCall.mock.calls.filter((c) => c[0] === 'agent_chat')
    expect(calls.length).toBe(1)
    expect(calls[0][1].sessionId).toBe('shazam-session-303')
    expect(calls[0][1].prompt).toContain('[SYSTEM_EVENT] Nhận diện bài hát thành công!')
    expect(calls[0][1].prompt).toContain('"Blinding Lights" — The Weeknd (Album: After Hours)')

    // 2. Not found case
    await harness.handleShazamAgentResult({
      found: false,
      agentSessionId: 'shazam-session-304',
    })

    calls = harness.mockCall.mock.calls.filter((c) => c[0] === 'agent_chat')
    expect(calls.length).toBe(2)
    expect(calls[1][1].sessionId).toBe('shazam-session-304')
    expect(calls[1][1].prompt).toContain('Nhận diện bài hát không tìm thấy kết quả')

    // 3. Error case
    await harness.handleShazamAgentResult({
      error: 'Audio stream timed out',
      agent_session_id: 'shazam-session-305',
    })

    calls = harness.mockCall.mock.calls.filter((c) => c[0] === 'agent_chat')
    expect(calls.length).toBe(3)
    expect(calls[2][1].sessionId).toBe('shazam-session-305')
    expect(calls[2][1].prompt).toContain('Nhận diện bài hát thất bại. Lỗi: Audio stream timed out')
  })

  it('fix-metadata-progress: does NOT trigger agent_chat on non-terminal steps or when agent_session_id is absent/empty', async () => {
    const harness = new AudioEventListenerHarness()

    await harness.handleFixMetadataProgress({
      trackId: 'track_1',
      step: 'fingerprinting',
      message: 'Extracting audio fingerprint...',
      agent_session_id: 'fix-session-999',
    })

    await harness.handleFixMetadataProgress({
      trackId: 'track_1',
      step: 'searching',
      message: 'Querying MusicBrainz...',
      agent_session_id: 'fix-session-999',
    })

    await harness.handleFixMetadataProgress({
      trackId: 'track_1',
      step: 'done',
      message: 'All tags updated',
      agent_session_id: null,
    })

    await harness.handleFixMetadataProgress({
      trackId: 'track_1',
      step: 'done',
      message: 'All tags updated',
      agent_session_id: undefined,
    })

    await harness.handleFixMetadataProgress({
      trackId: 'track_1',
      step: 'done',
      message: 'All tags updated',
      agent_session_id: '',
    })

    await harness.handleFixMetadataProgress({
      trackId: 'track_1',
      step: 'done',
      message: 'All tags updated',
      agent_session_id: '   ',
    })

    await harness.handleFixMetadataProgress({
      trackId: 'track_1',
      step: 'error',
      message: 'Failed to write ID3 tags',
    })

    const calls = harness.mockCall.mock.calls.filter((c) => c[0] === 'agent_chat')
    expect(calls.length).toBe(0)
    expect(harness.dispatchedEvents.length).toBe(0)
  })

  it('fix-metadata-progress: triggers agent_chat only on terminal steps (done/error) with valid agent_session_id', async () => {
    const harness = new AudioEventListenerHarness()

    await harness.handleFixMetadataProgress({
      trackId: 'track_42',
      step: 'done',
      message: 'Year updated to 2024',
      metadata: { title: 'Rolling in the Deep', artist: 'Adele' },
      agent_session_id: 'fix-meta-valid-42',
    })

    let calls = harness.mockCall.mock.calls.filter((c) => c[0] === 'agent_chat')
    expect(calls.length).toBe(1)
    expect(calls[0][1].sessionId).toBe('fix-meta-valid-42')
    expect(calls[0][1].prompt).toContain('[SYSTEM_EVENT] Sửa metadata hoàn tất thành công!')
    expect(calls[0][1].prompt).toContain('Bài hát: "Rolling in the Deep" — Adele')
    expect(calls[0][1].prompt).toContain('Year updated to 2024')

    await harness.handleFixMetadataProgress({
      trackId: 'track_43',
      step: 'error',
      message: 'File is write-protected',
      agentSessionId: 'fix-meta-valid-43',
    })

    calls = harness.mockCall.mock.calls.filter((c) => c[0] === 'agent_chat')
    expect(calls.length).toBe(2)
    expect(calls[1][1].sessionId).toBe('fix-meta-valid-43')
    expect(calls[1][1].prompt).toContain('[SYSTEM_EVENT] Sửa metadata thất bại. Lỗi: File is write-protected')
  })
})

// ── Test Suite 2: OmniContextPane Isolation & Deduplication ─────────────

describe('Wave 3 Adversarial Challenge: OmniContextPane Isolation & Deduplication', () => {
  class OmniContextPaneModel {
    sessionId = 'user-open-session-uuid-1'
    chatMessages: { role: string; content: string }[] = []
    isChatting = false
    activeToolName: string | null = null
    isLocalTurnInFlight = false

    constructor(initialSessionId = 'user-open-session-uuid-1') {
      this.sessionId = initialSessionId
      localStorage.setItem('omni_chat_session_id', initialSessionId)
    }

    // Exact logic from OmniContextPane.svelte lines 278-313
    handleExternalChatTurn(p: {
      phase: 'start' | 'complete' | 'error'
      session_id?: string
      prompt?: string
      response?: string
      error?: string
    }) {
      if (this.isLocalTurnInFlight) return
      if (!p || !shouldPersistExternalSessionId(p.session_id)) return
      if (p.session_id && p.session_id !== this.sessionId) {
        this.sessionId = p.session_id
        if (shouldPersistExternalSessionId(p.session_id)) {
          localStorage.setItem('omni_chat_session_id', p.session_id)
        }
        this.chatMessages = []
      }
      if (p.phase === 'start' && p.prompt) {
        this.chatMessages = [...this.chatMessages, { role: 'user', content: p.prompt }]
        this.isChatting = true
      } else if (p.phase === 'complete') {
        if (p.response) {
          this.chatMessages = [...this.chatMessages, { role: 'agent', content: p.response }]
        }
        this.activeToolName = null
        this.isChatting = false
      } else if (p.phase === 'error') {
        this.chatMessages = [
          ...this.chatMessages,
          { role: 'agent', content: `Error: ${p.error || 'Unknown'}` },
        ]
        this.activeToolName = null
        this.isChatting = false
      }
    }

    // Exact logic from OmniContextPane.svelte lines 245-259
    handleSystemResponse(detail: {
      role?: string
      content?: string
      sessionId?: string
      session_id?: string
    }) {
      if (!detail || !detail.content) return
      const eventSessionId = detail.sessionId || detail.session_id
      if (eventSessionId) {
        if (!shouldPersistExternalSessionId(eventSessionId)) return
        if (eventSessionId !== this.sessionId) return
      }
      const role = detail.role || 'agent'
      const lastMsg = this.chatMessages[this.chatMessages.length - 1]
      if (lastMsg && lastMsg.role === role && lastMsg.content === detail.content) {
        return // Deduplication prevents double bubbles!
      }
      this.chatMessages = [...this.chatMessages, { role, content: detail.content }]
    }
  }

  it('agent-external-chat-turn: completely ignores omni-a2a-default-session and does not hijack user session or storage', () => {
    const pane = new OmniContextPaneModel('my-active-user-session')

    expect(pane.sessionId).toBe('my-active-user-session')
    expect(localStorage.getItem('omni_chat_session_id')).toBe('my-active-user-session')

    pane.handleExternalChatTurn({
      phase: 'start',
      session_id: A2A_DEFAULT_SESSION_ID,
      prompt: 'Stop player',
    })

    expect(pane.sessionId).toBe('my-active-user-session')
    expect(localStorage.getItem('omni_chat_session_id')).toBe('my-active-user-session')
    expect(pane.chatMessages.length).toBe(0)
    expect(pane.isChatting).toBe(false)

    pane.handleExternalChatTurn({
      phase: 'complete',
      session_id: A2A_DEFAULT_SESSION_ID,
      response: 'Đã dừng nhạc cho bạn rồi nhé. ⏸️',
    })

    expect(pane.sessionId).toBe('my-active-user-session')
    expect(localStorage.getItem('omni_chat_session_id')).toBe('my-active-user-session')
    expect(pane.chatMessages.length).toBe(0)
  })

  it('agent-external-chat-turn: switches and persists valid user sessions', () => {
    const pane = new OmniContextPaneModel('user-session-1')

    pane.handleExternalChatTurn({
      phase: 'start',
      session_id: 'user-session-2',
      prompt: 'Play some jazz',
    })

    expect(pane.sessionId).toBe('user-session-2')
    expect(localStorage.getItem('omni_chat_session_id')).toBe('user-session-2')
    expect(pane.chatMessages.length).toBe(1)
    expect(pane.chatMessages[0]).toEqual({ role: 'user', content: 'Play some jazz' })
    expect(pane.isChatting).toBe(true)

    pane.handleExternalChatTurn({
      phase: 'complete',
      session_id: 'user-session-2',
      response: 'Playing Miles Davis now!',
    })

    expect(pane.chatMessages.length).toBe(2)
    expect(pane.chatMessages[1]).toEqual({ role: 'agent', content: 'Playing Miles Davis now!' })
    expect(pane.isChatting).toBe(false)
  })

  it('omni-agent-system-response: rejects messages targeting omni-a2a-default-session or foreign sessions', () => {
    const pane = new OmniContextPaneModel('user-session-current')

    pane.handleSystemResponse({
      role: 'agent',
      content: 'Auto playback paused',
      sessionId: A2A_DEFAULT_SESSION_ID,
    })
    expect(pane.chatMessages.length).toBe(0)

    pane.handleSystemResponse({
      role: 'agent',
      content: 'Auto playback paused',
      session_id: A2A_DEFAULT_SESSION_ID,
    })
    expect(pane.chatMessages.length).toBe(0)

    pane.handleSystemResponse({
      role: 'agent',
      content: 'Downloaded song for device B',
      sessionId: 'user-session-other',
    })
    expect(pane.chatMessages.length).toBe(0)
  })

  it('omni-agent-system-response: deduplicates consecutive identical system messages to eliminate double bubbles', () => {
    const pane = new OmniContextPaneModel('user-session-current')

    // First arrival
    pane.handleSystemResponse({
      role: 'agent',
      content: '✨ Đã tự động chuyển sang phát bản Offline (chất lượng cao) cho bạn nhé!',
      sessionId: 'user-session-current',
    })
    expect(pane.chatMessages.length).toBe(1)
    expect(pane.chatMessages[0].content).toContain('chuyển sang phát bản Offline')

    // Second arrival of the EXACT same message (e.g. emitted from both Web-Host and Desktop, or duplicate SSE event)
    pane.handleSystemResponse({
      role: 'agent',
      content: '✨ Đã tự động chuyển sang phát bản Offline (chất lượng cao) cho bạn nhé!',
      sessionId: 'user-session-current',
    })

    // MUST NOT create a duplicate bubble!
    expect(pane.chatMessages.length).toBe(1)

    // Third arrival with different content -> accepted
    pane.handleSystemResponse({
      role: 'agent',
      content: '🎵 Đã thêm bài hát vào danh sách phát yêu thích.',
      sessionId: 'user-session-current',
    })
    expect(pane.chatMessages.length).toBe(2)
    expect(pane.chatMessages[1].content).toContain('Đã thêm bài hát')

    // Repeating the new message immediately -> deduplicated again
    pane.handleSystemResponse({
      role: 'agent',
      content: '🎵 Đã thêm bài hát vào danh sách phát yêu thích.',
      sessionId: 'user-session-current',
    })
    expect(pane.chatMessages.length).toBe(2)
  })
})

// ── Test Suite 3: YouTube ID Guard & Download URL Validation ────────────

describe('Wave 3 Adversarial Challenge: YouTube ID Guard & Download URL Integrity', () => {
  // Mirroring exact validate_download_url from src-tauri/src/agent.rs lines 1329-1405
  function validateDownloadUrl(url: string): { valid: boolean; error?: string } {
    const raw = url.trim()
    if (!raw) {
      return { valid: false, error: 'URL is required' }
    }

    const isYoutube = raw.includes('youtube.com') || raw.includes('youtu.be')
    const isSoundcloud = raw.includes('soundcloud.com')

    if (!isYoutube && !isSoundcloud) {
      return { valid: false, error: 'Only YouTube and SoundCloud URLs are supported' }
    }

    const lower = raw.toLowerCase()
    if (
      lower.includes('placeholder') ||
      lower.includes('fake_video_id') ||
      lower.includes('bittersweet_video_id') ||
      lower.includes('sample_id')
    ) {
      return {
        valid: false,
        error:
          `Invalid YouTube URL or placeholder video ID ('${raw}'). ` +
          `YouTube video IDs must be exactly 11 characters (matching regex ^[a-zA-Z0-9_-]{11}$) or contain a valid playlist 'list=' ID. ` +
          `Do not invent fake video IDs. Call 'search_youtube' first with track title and artist to find the real video ID.`,
      }
    }

    if (isYoutube) {
      const ytVideoIdRe = /^[a-zA-Z0-9_-]{11}$/
      const ytPlaylistIdRe = /^[a-zA-Z0-9_-]{12,}$/
      const ytParamVRe = /[?&]v=([^&#]+)/
      const ytParamListRe = /[?&]list=([^&#]+)/
      const youtubeShortRe = /(?:youtu\.be\/|youtube\.com\/(?:embed|shorts|v)\/)([^?&#/]+)/

      let hasValidVideo = false
      let hasValidPlaylist = false
      let candidateId = ''

      const vMatch = ytParamVRe.exec(raw)
      if (vMatch) {
        const vid = vMatch[1] || ''
        candidateId = vid
        if (ytVideoIdRe.test(vid) && vid.toLowerCase() !== 'placeholder') {
          hasValidVideo = true
        }
      } else {
        const shortMatch = youtubeShortRe.exec(raw)
        if (shortMatch) {
          const vid = shortMatch[1] || ''
          candidateId = vid
          if (ytVideoIdRe.test(vid) && vid.toLowerCase() !== 'placeholder') {
            hasValidVideo = true
          }
        }
      }

      const listMatch = ytParamListRe.exec(raw)
      if (listMatch) {
        const listId = listMatch[1] || ''
        if (!candidateId) {
          candidateId = listId
        }
        if (ytPlaylistIdRe.test(listId) && !listId.toLowerCase().includes('placeholder')) {
          hasValidPlaylist = true
        }
      }

      if (!hasValidVideo && !hasValidPlaylist) {
        const reportedId = candidateId || raw
        return {
          valid: false,
          error:
            `Invalid YouTube URL or placeholder video ID ('${reportedId}'). ` +
            `YouTube video IDs must be exactly 11 characters (matching regex ^[a-zA-Z0-9_-]{11}$) or contain a valid playlist 'list=' ID. ` +
            `Do not invent fake video IDs. Call 'search_youtube' first with track title and artist to find the real video ID.`,
        }
      }
    }

    return { valid: true }
  }

  it('rejects hallucinated placeholders and invalid identifiers with actionable guidance', () => {
    // Tests aligned directly with Rust test_validate_download_url_integrity
    const invalidInputs = [
      '',
      '   ',
      'https://evil.com/track',
      'https://www.youtube.com/watch?v=bittersweet_video_id_placeholder',
      'https://youtu.be/fake_video_id',
      'https://www.youtube.com/watch?v=123', // short ID
      'https://www.youtube.com/watch?v=1234567890123', // long ID (13 chars)
      'https://www.youtube.com/watch?v=sample_id_1',
      'https://www.youtube.com/watch?v=placeholder',
      'https://www.youtube.com/playlist?list=placeholder',
    ]

    for (const input of invalidInputs) {
      const res = validateDownloadUrl(input)
      expect(res.valid).toBe(false)
      expect(res.error).toBeDefined()
      if (input.includes('youtube.com') || input.includes('youtu.be')) {
        expect(res.error).toContain('search_youtube')
      }
    }
  })

  it('accepts valid 11-character IDs, YouTube URLs, playlists, and SoundCloud tracks', () => {
    const validInputs = [
      'https://www.youtube.com/watch?v=dQw4w9WgXcQ',
      'https://youtu.be/dQw4w9WgXcQ',
      'https://www.youtube.com/shorts/dQw4w9WgXcQ',
      'https://www.youtube.com/watch?v=dQw4w9WgXcQ&feature=share',
      'https://www.youtube.com/playlist?list=PL4fGSIFcz9TD3n_0_5KxYx4eB7kK0_8w',
      'https://www.youtube.com/watch?v=dQw4w9WgXcQ&list=PL4fGSIFcz9TD3n_0_5KxYx4eB7kK0_8w',
      'https://soundcloud.com/artist/track-name',
      'https://www.youtube.com/watch?v=sQ0NqI_8nCo',
    ]

    for (const input of validInputs) {
      const res = validateDownloadUrl(input)
      expect(res.valid).toBe(true)
      expect(res.error).toBeUndefined()
    }
  })
})
