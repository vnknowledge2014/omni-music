import { afterEach, describe, expect, it, vi } from 'vitest'
import {
  normalizeClarificationPayload,
  parseMessageMetadata,
} from '../lib/chatClarification'
import { setAuthToken, streamAgUiChat } from '../lib/backend'

const g = globalThis as Record<string, any>
const origFetch = g.fetch

afterEach(() => {
  g.fetch = origFetch
  setAuthToken('')
  vi.restoreAllMocks()
})

describe('chatClarification', () => {
  it('normalizes valid clarification payloads, enforces single recommended option first, and handles camelCase fields', () => {
    expect(normalizeClarificationPayload(null)).toBeNull()
    expect(normalizeClarificationPayload({ question: '  ', options: [] })).toBeNull()
    expect(
      normalizeClarificationPayload({
        question: 'Missing options',
        options: [{ label: '' }],
      }),
    ).toBeNull()

    const clar = normalizeClarificationPayload({
      question: 'Bạn muốn mở lại màn hình nào?',
      reason: 'Ngữ cảnh trước đó chưa rõ.',
      missingSlots: ['target_tab', ''],
      allowFreeText: true,
      round: 1,
      maxRounds: 2,
      options: [
        { label: 'Nghệ sĩ', description: 'Mở tab Nghệ sĩ', recommended: true },
        { id: 'albums', label: 'Album', replyText: 'Mở tab Album', recommended: true },
      ],
    })

    expect(clar).toEqual({
      question: 'Bạn muốn mở lại màn hình nào?',
      reason: 'Ngữ cảnh trước đó chưa rõ.',
      missing_slots: ['target_tab'],
      allow_free_text: true,
      round: 1,
      max_rounds: 2,
      options: [
        {
          id: 'opt_1',
          label: 'Nghệ sĩ',
          description: 'Mở tab Nghệ sĩ',
          reply_text: 'Nghệ sĩ',
          recommended: true,
        },
        {
          id: 'albums',
          label: 'Album',
          reply_text: 'Mở tab Album',
          recommended: false,
        },
      ],
    })

    // Defaults first option to recommended if none marked
    const defaulted = normalizeClarificationPayload({
      question: 'Pick version',
      options: [{ label: 'Original' }, { label: 'Acoustic' }],
    })
    expect(defaulted?.options[0].recommended).toBe(true)
    expect(defaulted?.options[1].recommended).toBe(false)
  })

  it('parses metadata_json source and clarification safely', () => {
    expect(parseMessageMetadata(null)).toEqual({ source: 'llm' })
    expect(parseMessageMetadata('not json')).toEqual({ source: 'llm' })

    const parsed = parseMessageMetadata(
      JSON.stringify({
        source: 'system_two',
        clarification: {
          question: 'Chọn playlist',
          round: 2,
          max_rounds: 2,
          options: [
            { id: 'p1', label: 'Chill', recommended: true },
            { id: 'p2', label: 'Focus' },
          ],
        },
      }),
    )
    expect(parsed.source).toBe('llm')
    expect(parsed.clarification?.question).toBe('Chọn playlist')
    expect(parsed.clarification?.round).toBe(2)

    expect(parseMessageMetadata(JSON.stringify({ source: 'system_one' }))).toEqual({
      source: 'system_one',
    })
  })

  it('streamAgUiChat extracts clarification from CUSTOM clarification_required event', async () => {
    setAuthToken('clarify-sse-tok')
    const encoder = new TextEncoder()
    g.fetch = vi.fn().mockResolvedValue(
      new Response(
        new ReadableStream<Uint8Array>({
          start(controller) {
            controller.enqueue(
              encoder.encode(
                'data: {"type":"RUN_STARTED","threadId":"s-c1","runId":"r-c1"}\n\n' +
                  'data: {"type":"TEXT_MESSAGE_START","messageId":"m-c1","role":"assistant"}\n\n' +
                  'data: {"type":"TEXT_MESSAGE_CONTENT","messageId":"m-c1","delta":"Bạn muốn phát bản nào?"}\n\n' +
                  'data: {"type":"TEXT_MESSAGE_END","messageId":"m-c1"}\n\n' +
                  'data: {"type":"CUSTOM","name":"clarification_required","value":{"question":"Bạn muốn phát bản nào?","round":1,"max_rounds":2,"options":[{"id":"orig","label":"Original","recommended":true},{"id":"live","label":"Live Acoustic"}]}}\n\n' +
                  'data: {"type":"RUN_FINISHED","threadId":"s-c1","runId":"r-c1","outcome":{"type":"interrupt"}}\n\n',
              ),
            )
            controller.close()
          },
        }),
        { status: 200, headers: { 'Content-Type': 'text/event-stream' } },
      ),
    )

    const seen: unknown[] = []
    const res = await streamAgUiChat(
      { sessionId: 's-c1', deviceId: 'web-1', prompt: 'phát bài Golden' },
      {
        onClarification: (c) => seen.push(c),
      },
    )

    expect(seen).toHaveLength(1)
    expect(res.text).toBe('Bạn muốn phát bản nào?')
    expect(res.clarification?.options[0]).toMatchObject({
      id: 'orig',
      label: 'Original',
      recommended: true,
    })
  })

  it('streamAgUiChat falls back to RUN_FINISHED metadata.clarification when CUSTOM absent', async () => {
    setAuthToken('clarify-sse-tok-2')
    const encoder = new TextEncoder()
    g.fetch = vi.fn().mockResolvedValue(
      new Response(
        new ReadableStream<Uint8Array>({
          start(controller) {
            controller.enqueue(
              encoder.encode(
                'data: {"type":"RUN_STARTED","threadId":"s-c2","runId":"r-c2"}\n\n' +
                  'data: {"type":"RUN_FINISHED","threadId":"s-c2","runId":"r-c2","result":{"reply":"Chọn tab?","metadata":{"clarification":{"question":"Chọn tab?","round":1,"max_rounds":2,"options":[{"id":"a","label":"Nghệ sĩ","recommended":true},{"id":"b","label":"Album"}]}}}}\n\n',
              ),
            )
            controller.close()
          },
        }),
        { status: 200, headers: { 'Content-Type': 'text/event-stream' } },
      ),
    )

    const res = await streamAgUiChat({ sessionId: 's-c2', deviceId: 'web-1', prompt: 'mở lại' })
    expect(res.text).toBe('Chọn tab?')
    expect(res.clarification?.options).toHaveLength(2)
  })
})
