import { describe, it, expect } from 'vitest'
import { readFileSync } from 'node:fs'
import { resolve } from 'node:path'

function readView(name: string): string {
  return readFileSync(resolve(process.cwd(), 'src/lib/components', name), 'utf8')
}

describe('narrow-width track list layout invariants', () => {
  for (const file of ['MainView.svelte', 'SearchView.svelte']) {
    it(`${file} wraps album MarqueeText in a parent-scoped .col-album element`, () => {
      const src = readView(file)
      expect(src).not.toMatch(/<MarqueeText[^>]*className=["']col-album["']/)
      expect(src).toMatch(
        /<span\s+class="col-album">\s*<MarqueeText\s+text=\{track\.album\}\s+hoverOnly=\{true\}\s*\/>\s*<\/span>/,
      )
    })

    it(`${file} hides .col-album under narrow container and viewport breakpoints`, () => {
      const src = readView(file)
      expect(src).toMatch(
        /@container\s+app-main\s*\(inline-size\s*<\s*640px\)[\s\S]*?\.col-album[\s\S]*?display:\s*none;/,
      )
      expect(src).toMatch(
        /@media\s*\(max-width:\s*720px\)[\s\S]*?\.col-album[\s\S]*?display:\s*none;/,
      )
    })

    it(`${file} keeps .track-artist single-line truncated and clips body .col-title without clipping header resizer`, () => {
      const src = readView(file)
      expect(src).toMatch(
        /\.track-row:not\(\.track-head\)\s+\.col-title\s*\{[^}]*overflow:\s*hidden;/,
      )
      expect(src).toMatch(
        /\.track-artist\s*\{[^}]*white-space:\s*nowrap;[^}]*overflow:\s*hidden;[^}]*text-overflow:\s*ellipsis;/,
      )
      expect(src).toMatch(
        /\.col-album\s*\{[^}]*min-inline-size:\s*0;[^}]*inline-size:\s*100%;/,
      )
    })
  }

  it('MainView.svelte allows .title-meta to shrink cleanly inside flex .col-title', () => {
    const src = readView('MainView.svelte')
    expect(src).toMatch(
      /\.title-meta\s*\{[^}]*flex:\s*1\s+1\s+auto;[^}]*min-inline-size:\s*0;[^}]*overflow:\s*hidden;/,
    )
    expect(src).toMatch(
      /\.col-duration\s*\{[^}]*font-variant-numeric:\s*tabular-nums;[^}]*flex-shrink:\s*0;/,
    )
  })
})
