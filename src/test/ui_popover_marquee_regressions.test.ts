import { describe, it, expect } from 'vitest'
import { readFileSync } from 'node:fs'
import { resolve } from 'node:path'
import { computePopoverAboveAnchor } from '../lib/popoverPosition'

function readComponent(name: string): string {
  return readFileSync(resolve(process.cwd(), 'src/lib/components', name), 'utf8')
}

describe('computePopoverAboveAnchor', () => {
  it('centers popover directly above a right-side trigger button cleared above playerBarTop', () => {
    const pos = computePopoverAboveAnchor(
      { left: 980, top: 730, width: 36, height: 36 },
      172,
      1280,
      800,
      { margin: 12, gap: 10, playerBarTop: 695 },
    )
    expect(pos.left).toBe(Math.round(980 + 18 - 86))
    expect(pos.bottom).toBe(800 - 695 + 10)
  })

  it('clamps popover cleanly inside the right edge on narrow viewports', () => {
    const pos = computePopoverAboveAnchor(
      { left: 860, top: 730, width: 36, height: 36 },
      172,
      900,
      700,
      { margin: 12, gap: 10, playerBarTop: 595 },
    )
    expect(pos.left).toBe(900 - 172 - 12)
    expect(pos.bottom).toBe(700 - 595 + 10)
  })

  it('clamps popover cleanly inside the left edge when trigger is near x=0', () => {
    const pos = computePopoverAboveAnchor(
      { left: 4, top: 620, width: 32, height: 32 },
      172,
      400,
      700,
      { margin: 12, gap: 10 },
    )
    expect(pos.left).toBe(12)
    expect(pos.bottom).toBe(700 - 620 + 10)
  })

  it('falls back to right-aligned placement above playerBarTop when trigger is hidden or null', () => {
    expect(
      computePopoverAboveAnchor(
        { left: 0, top: 0, width: 0, height: 0 },
        172,
        1000,
        700,
        { margin: 12, gap: 10, playerBarTop: 595 },
      ),
    ).toEqual({
      left: 1000 - 172 - 12,
      bottom: 700 - 595 + 10,
    })

    expect(
      computePopoverAboveAnchor(null, 172, 1000, 700, { margin: 12, fallbackBottom: 118 }),
    ).toEqual({
      left: 1000 - 172 - 12,
      bottom: 118,
    })
  })
})

describe('UI popover anchoring and marquee regressions', () => {
  it('passes hoverOnly={true} to every MarqueeText in HomeView and PlayerBar', () => {
    for (const file of ['HomeView.svelte', 'PlayerBar.svelte']) {
      const src = readComponent(file)
      const tags = src.match(/<MarqueeText\b[^>]*>/g) ?? []
      expect(tags.length).toBeGreaterThan(0)
      for (const tag of tags) {
        expect(tag, `${file} has MarqueeText without hoverOnly={true}: ${tag}`).toMatch(
          /hoverOnly=\{true\}/,
        )
      }
    }
  })

  it('keeps idle hoverOnly MarqueeText unmasked and wires parent card hover triggers', () => {
    const src = readComponent('MarqueeText.svelte')
    expect(src).toContain('.has-mask:not(.hover-only)')
    expect(src).toContain(':global(.recent-card:hover)')
    expect(src).toContain(':global(.album-card:hover)')
    expect(src).toContain(':global(.now-playing:hover)')
    expect(src).toContain(':global(.track-info-mini:hover)')
    expect(src).toContain('text-overflow: ellipsis;')
    expect(src).toContain('.marquee-container.hover-only .duplicate')
    expect(src).toContain('width: max-content;')
    expect(src).toContain('flex: 0 0 auto;')
  })

  it('does not hardcode centered positioning on .sleep-timer-portal in PlayerBar', () => {
    const src = readComponent('PlayerBar.svelte')
    const portalBlock = src.match(/\.sleep-timer-portal\s*\{[^}]*\}/)
    expect(portalBlock).not.toBeNull()
    expect(portalBlock![0]).not.toContain('justify-content: center')
    expect(portalBlock![0]).not.toContain('bottom: 118px')
    expect(src).toContain('computePopoverAboveAnchor')
    expect(src).toContain('style={sleepTimerStyle}')
    expect(src).not.toMatch(/\.stream-badge,\s*\.offline-badge\s*\{[^}]*margin-right:\s*6px/)
    expect(src).not.toMatch(/\.device-badge\s*\{[^}]*margin-right:\s*6px/)
  })
})
