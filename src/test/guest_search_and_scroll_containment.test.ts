/**
 * Regression guards for guest web layout containment, LyricsView local-only
 * scrolling, OmniContextPane responsive cover proportions, and RoomView
 * YouTube search error/retry + IME composition handling.
 */
import { describe, it, expect } from 'vitest'
import fs from 'node:fs'
import path from 'node:path'

const REPO_ROOT = path.resolve(process.cwd())

function readSrc(relPath: string): string {
  return fs.readFileSync(path.join(REPO_ROOT, relPath), 'utf8')
}

describe('Layout & scroll containment regressions', () => {
  it('locks root shell containers with overflow: clip so descendant scroll calls cannot shift app-body', () => {
    const css = readSrc('src/app.css')
    expect(css).toMatch(/html,\s*body,\s*#app\s*\{[^}]*overflow:\s*clip;/s)
    expect(css).toMatch(/\.app-shell\s*\{[^}]*min-height:\s*0;[^}]*overflow:\s*clip;/s)
    expect(css).toMatch(/\.app-body\s*\{[^}]*min-height:\s*0;[^}]*overflow:\s*clip;/s)
    expect(css).toMatch(/\.app-main\s*\{[^}]*min-height:\s*0;[^}]*overflow:\s*clip;/s)
  })

  it('LyricsView scrolls only its own .content scroller and never calls scrollIntoView()', () => {
    const lyricsSrc = readSrc('src/lib/components/LyricsView.svelte')
    expect(lyricsSrc).not.toMatch(/\.scrollIntoView\s*\(/)
    expect(lyricsSrc).toContain('containerRef.scrollTo')
    expect(lyricsSrc).toMatch(/\.lyrics-container\s*\{[^}]*min-height:\s*0;[^}]*overflow:\s*clip;/s)
    expect(lyricsSrc).toMatch(/\.content\s*\{[^}]*min-height:\s*0;[^}]*overflow-y:\s*auto;[^}]*overscroll-behavior:\s*contain;/s)
  })

  it('OmniContextPane bounds cover artwork height and contains .pane-content-top scroll', () => {
    const paneSrc = readSrc('src/lib/components/OmniContextPane.svelte')
    expect(paneSrc).toMatch(/\.context-pane\s*\{[^}]*min-height:\s*0;[^}]*overflow:\s*clip;/s)
    expect(paneSrc).toMatch(/\.pane-content-top\s*\{[^}]*min-height:\s*0;[^}]*overflow-y:\s*auto;[^}]*overscroll-behavior:\s*contain;/s)
    expect(paneSrc).toMatch(/\.large-cover\s*\{[^}]*width:\s*min\(100%,\s*clamp\(/s)
    expect(paneSrc).toMatch(/\.cover-placeholder\s*\{[^}]*width:\s*min\(100%,\s*clamp\(/s)
  })

  it('RoomView exposes explicit remote search error + Retry state and IME guard', () => {
    const roomSrc = readSrc('src/lib/components/RoomView.svelte')
    expect(roomSrc).toContain('let remoteSearchError = $state')
    expect(roomSrc).toContain('let isComposingSearch = $state')
    expect(roomSrc).toContain('function retryRemoteSearch()')
    expect(roomSrc).toContain('function mergeUniqueTracks(')
    expect(roomSrc).toContain('rooms.youtube_search_failed')
    expect(roomSrc).toContain('data-testid="room-picker-retry"')
    expect(roomSrc).toContain('data-testid="room-request-retry"')
    expect(roomSrc).toContain('!searchingRemote && !remoteSearchError')
  })

  it('backend marks global_search as a long-running HTTP command', () => {
    const backendSrc = readSrc('src/lib/backend.ts')
    const setMatch = /LONG_RUNNING_HTTP_COMMANDS\s*=\s*new Set\(\[([\s\S]*?)\]\)/.exec(backendSrc)
    expect(setMatch?.[1]).toContain("'global_search'")
  })
})
