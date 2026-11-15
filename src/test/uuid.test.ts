import { describe, it, expect, afterEach, vi } from 'vitest'
import { safeRandomUuid } from '../lib/uuid'

const UUID_V4_REGEX = /^[0-9a-f]{8}-[0-9a-f]{4}-4[0-9a-f]{3}-[89ab][0-9a-f]{3}-[0-9a-f]{12}$/

describe('safeRandomUuid', () => {
  afterEach(() => {
    vi.unstubAllGlobals()
  })

  it('uses crypto.randomUUID when available', () => {
    const mockRandomUuid = vi.fn(() => '11111111-2222-4333-8444-555555555555' as const)
    vi.stubGlobal('crypto', {
      randomUUID: mockRandomUuid,
      getRandomValues: globalThis.crypto.getRandomValues.bind(globalThis.crypto),
    })

    expect(safeRandomUuid()).toBe('11111111-2222-4333-8444-555555555555')
    expect(mockRandomUuid).toHaveBeenCalledTimes(1)
  })

  it('falls back cleanly to RFC 4122 v4 via getRandomValues when randomUUID is missing (non-secure HTTP LAN)', () => {
    vi.stubGlobal('crypto', {
      randomUUID: undefined,
      getRandomValues: globalThis.crypto.getRandomValues.bind(globalThis.crypto),
    })

    const generated = new Set<string>()
    for (let i = 0; i < 20; i++) {
      const id = safeRandomUuid()
      expect(id).toMatch(UUID_V4_REGEX)
      generated.add(id)
    }
    expect(generated.size).toBe(20)
  })

  it('falls back to getRandomValues when crypto.randomUUID throws', () => {
    vi.stubGlobal('crypto', {
      randomUUID: () => {
        throw new TypeError('randomUUID blocked')
      },
      getRandomValues: globalThis.crypto.getRandomValues.bind(globalThis.crypto),
    })

    expect(safeRandomUuid()).toMatch(UUID_V4_REGEX)
  })

  it('falls back to Math.random RFC 4122 v4 when crypto object is completely absent', () => {
    vi.stubGlobal('crypto', undefined)

    for (let i = 0; i < 10; i++) {
      expect(safeRandomUuid()).toMatch(UUID_V4_REGEX)
    }
  })
})
