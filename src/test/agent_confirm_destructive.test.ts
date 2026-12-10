import { describe, it, expect, vi, beforeEach, afterEach } from 'vitest'

type Handler = (event: { payload: any }) => Promise<void> | void
const subscribers = new Map<string, Handler[]>()
let mockIsTauri = true
const mockCall = vi.fn<(...args: any[]) => Promise<any>>(async () => undefined)
const mockAskHuman = vi.fn<(msg: string, opts?: any) => Promise<boolean>>(async () => false)

vi.mock('../lib/backend', async (importOriginal) => {
  const actual = await importOriginal<typeof import('../lib/backend')>()
  return {
    ...actual,
    call: (...args: any[]) => (mockCall as any)(...args),
    subscribe: (event: string, handler: Handler) => {
      const list = subscribers.get(event) ?? []
      list.push(handler)
      subscribers.set(event, list)
      return Promise.resolve(() => {})
    },
    fileUrl: (p: string) => p,
    isTauri: () => mockIsTauri,
  }
})

vi.mock('../lib/dialogs.svelte.ts', () => ({
  askHuman: (...args: any[]) => (mockAskHuman as any)(...args),
}))

describe('audio.svelte.ts agent-confirm-destructive hygiene', () => {
  const g = globalThis as any
  const origWindow = g.window
  const origCustomEvent = g.CustomEvent

  beforeEach(() => {
    mockCall.mockClear()
    mockAskHuman.mockReset()
    mockAskHuman.mockResolvedValue(false)
    mockIsTauri = true
    localStorage.clear()
    g.window = {
      addEventListener: vi.fn(),
      removeEventListener: vi.fn(),
      dispatchEvent: vi.fn(),
    }
    g.CustomEvent = class {
      type: string
      detail: any
      constructor(type: string, init?: { detail?: any }) {
        this.type = type
        this.detail = init?.detail
      }
    }
  })

  afterEach(() => {
    if (origWindow !== undefined) g.window = origWindow
    else delete g.window
    if (origCustomEvent !== undefined) g.CustomEvent = origCustomEvent
    else delete g.CustomEvent
  })

  async function dispatchConfirm(payload: any) {
    await import('../lib/audio.svelte.ts')
    const handlers = subscribers.get('agent-confirm-destructive') ?? []
    expect(handlers.length).toBeGreaterThan(0)
    for (const h of handlers) {
      await h({ payload })
    }
  }

  it('ignores destructive confirmation events on non-Tauri browser hosts', async () => {
    mockIsTauri = false
    await dispatchConfirm({ kind: 'delete_track', file_path: '/a.mp3', title: 'A', artist: 'B' })
    expect(mockAskHuman).not.toHaveBeenCalled()
    expect(mockCall).not.toHaveBeenCalledWith('delete_track', expect.anything())
  })

  it('ignores null payloads, unknown kinds, and missing required identifiers', async () => {
    await dispatchConfirm(null)
    await dispatchConfirm({ kind: 'arbitrary_unknown_op' })
    await dispatchConfirm({ kind: 'delete_track', title: 'No Path' })
    await dispatchConfirm({ kind: 'delete_playlist', name: 'No Id' })
    await dispatchConfirm({ kind: 'remove_folder', name: 'No Id' })

    expect(mockAskHuman).not.toHaveBeenCalled()
    expect(mockCall).not.toHaveBeenCalledWith('delete_track', expect.anything())
    expect(mockCall).not.toHaveBeenCalledWith('delete_playlist', expect.anything())
    expect(mockCall).not.toHaveBeenCalledWith('remove_library_folder', expect.anything())
  })

  it('normalizes missing title/artist without raw template placeholders and respects denial', async () => {
    mockAskHuman.mockResolvedValueOnce(false)
    await dispatchConfirm({
      kind: 'delete_track',
      file_path: '/music/test.mp3',
      agent_session_id: 'sess-1',
    })

    expect(mockAskHuman).toHaveBeenCalledTimes(1)
    const promptMsg = String(mockAskHuman.mock.calls[0]?.[0] ?? '')
    expect(promptMsg).not.toContain('{title}')
    expect(promptMsg).not.toContain('{artist}')
    expect(mockCall).not.toHaveBeenCalledWith('delete_track', expect.anything())
  })

  it('executes delete_track only after human approval', async () => {
    mockAskHuman.mockResolvedValueOnce(true)
    await dispatchConfirm({
      kind: 'delete_track',
      track_id: 'trk-42',
      file_path: '/music/test.mp3',
      title: 'Test Song',
      artist: 'Test Artist',
      agent_session_id: 'sess-2',
    })

    expect(mockCall).toHaveBeenCalledWith('delete_track', {
      filePath: '/music/test.mp3',
      id: 'trk-42',
    })
    expect(mockCall).toHaveBeenCalledWith('save_agent_message', expect.objectContaining({
      sessionId: 'sess-2',
    }))
  })
})
