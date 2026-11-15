import fs from 'node:fs'
import path from 'node:path'
import { describe, it, expect, vi } from 'vitest'
import { createBrokenImageTracker, hideBrokenImages } from '../lib/brokenImages.svelte.ts'

const REPO_ROOT = path.resolve(import.meta.dirname, '../..')

describe('createBrokenImageTracker', () => {
  it('allows usable URLs and switches them to undefined after failure until reset', () => {
    const tracker = createBrokenImageTracker()
    const deadUrl = 'https://example.com/missing.jpg'
    const liveUrl = 'https://example.com/ok.jpg'

    expect(tracker.usable(undefined)).toBeUndefined()
    expect(tracker.usable(null)).toBeUndefined()
    expect(tracker.usable('')).toBeUndefined()
    expect(tracker.usable(deadUrl)).toBe(deadUrl)

    tracker.markBroken(deadUrl)
    expect(tracker.usable(deadUrl)).toBeUndefined()
    expect(tracker.usable(liveUrl)).toBe(liveUrl)

    tracker.reset()
    expect(tracker.usable(deadUrl)).toBe(deadUrl)
  })

  it('handleError records both attribute src and resolved img src', () => {
    const tracker = createBrokenImageTracker()
    const attrSrc = 'omni://localhost//Users/mike/missing.jpg'
    const resolvedSrc = 'omni://localhost/%2FUsers%2Fmike%2Fmissing.jpg'

    tracker.handleError({
      currentTarget: {
        getAttribute: () => attrSrc,
        src: resolvedSrc,
      },
    } as unknown as Event)

    expect(tracker.usable(attrSrc)).toBeUndefined()
    expect(tracker.usable(resolvedSrc)).toBeUndefined()
  })
})

describe('hideBrokenImages action', () => {
  it('registers capture error listener that hides failing HTMLImageElement targets and cleans up', () => {
    const listeners: Record<string, { fn: EventListener; capture: boolean }> = {}
    const fakeNode = {
      addEventListener: vi.fn((type: string, fn: EventListener, capture = false) => {
        listeners[type] = { fn, capture }
      }),
      removeEventListener: vi.fn(),
    } as unknown as HTMLElement

    const originalImgCtor = (globalThis as any).HTMLImageElement
    class FakeImg {
      style = { display: '' }
    }
    ;(globalThis as any).HTMLImageElement = FakeImg

    try {
      const action = hideBrokenImages(fakeNode)
      expect(fakeNode.addEventListener).toHaveBeenCalledWith('error', expect.any(Function), true)
      expect(listeners.error.capture).toBe(true)

      const img = new FakeImg()
      listeners.error.fn({ target: img } as unknown as Event)
      expect(img.style.display).toBe('none')

      // Non-image targets are ignored safely
      expect(() => listeners.error.fn({ target: {} } as unknown as Event)).not.toThrow()

      action.destroy()
      expect(fakeNode.removeEventListener).toHaveBeenCalledWith('error', listeners.error.fn, true)
    } finally {
      if (originalImgCtor === undefined) {
        delete (globalThis as any).HTMLImageElement
      } else {
        ;(globalThis as any).HTMLImageElement = originalImgCtor
      }
    }
  })
})

describe('Component Cover Rendering Regression Checks', () => {
  it('RoomView picker modals do not double-wrap already-resolved trk.cover through resolveCoverUrl', () => {
    const roomViewSrc = fs.readFileSync(
      path.join(REPO_ROOT, 'src/lib/components/RoomView.svelte'),
      'utf8',
    )
    expect(roomViewSrc).not.toMatch(/resolveCoverUrl\s*\(\s*trk\.cover\s*\)/)
  })

  it('RoomsView resolves room.cover_url through resolveCoverUrl', () => {
    const roomsViewSrc = fs.readFileSync(
      path.join(REPO_ROOT, 'src/lib/components/RoomsView.svelte'),
      'utf8',
    )
    expect(roomsViewSrc).toMatch(/resolveCoverUrl\s*\(\s*room\.cover_url\s*\)/)
  })

  it('every dynamic <img> across views uses onerror fallback to avoid WKWebView [?] glyphs', () => {
    const viewDir = path.join(REPO_ROOT, 'src/lib/components')
    const files = fs.readdirSync(viewDir).filter((f) => f.endsWith('.svelte'))

    for (const file of files) {
      const src = fs.readFileSync(path.join(viewDir, file), 'utf8')
      const imgTags = src.match(/<img[\s\S]*?>/g) ?? []
      for (const tag of imgTags) {
        // Static local bundled icon in Sidebar does not fail over network/custom protocol
        if (tag.includes('src="/app-icon.png"')) continue
        expect(tag, `${file} has unprotected <img>: ${tag}`).toContain('onerror=')
      }
    }
  })
})
