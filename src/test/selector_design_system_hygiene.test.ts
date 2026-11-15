import { describe, it, expect } from 'vitest'
import fs from 'fs'
import path from 'path'

function collectSvelteFiles(dir: string): string[] {
  const entries = fs.readdirSync(dir, { withFileTypes: true })
  const out: string[] = []
  for (const entry of entries) {
    const full = path.join(dir, entry.name)
    if (entry.isDirectory()) {
      out.push(...collectSvelteFiles(full))
    } else if (entry.isFile() && entry.name.endsWith('.svelte')) {
      out.push(full)
    }
  }
  return out
}

describe('Selector & Toggle Design System Hygiene', () => {
  const srcDir = path.resolve('src')
  const svelteFiles = collectSvelteFiles(srcDir)

  it('strictly forbids native <select> elements across all Svelte components (prevents OS blue popup menu on macOS WKWebView)', () => {
    const offenders: string[] = []
    for (const file of svelteFiles) {
      const content = fs.readFileSync(file, 'utf8')
      if (/<select[\s>]/i.test(content)) {
        offenders.push(path.relative(process.cwd(), file))
      }
    }
    expect(offenders).toEqual([])
  })

  it('requires every binary option toggle checkbox outside MainView table-row selection to use .toggle-switch with role="switch"', () => {
    const offenders: string[] = []
    for (const file of svelteFiles) {
      const rel = path.relative(process.cwd(), file)
      if (rel.endsWith('MainView.svelte')) continue
      const content = fs.readFileSync(file, 'utf8')
      const lines = content.split('\n')
      lines.forEach((line, idx) => {
        if (line.includes('type="checkbox"') || line.includes("type='checkbox'")) {
          const windowSlice = lines.slice(Math.max(0, idx - 4), Math.min(lines.length, idx + 6)).join('\n')
          if (!windowSlice.includes('toggle-switch') || !windowSlice.includes('role="switch"')) {
            offenders.push(`${rel}:${idx + 1}`)
          }
        }
      })
    }
    expect(offenders).toEqual([])
  })

  it('verifies OmniSelect.svelte implements WAI-ARIA listbox contract, keyboard navigation, and body portal positioning', () => {
    const omniSelectPath = path.resolve('src/lib/components/OmniSelect.svelte')
    expect(fs.existsSync(omniSelectPath)).toBe(true)
    const content = fs.readFileSync(omniSelectPath, 'utf8')

    expect(content).toContain('aria-haspopup="listbox"')
    expect(content).toContain('aria-expanded={open}')
    expect(content).toContain('role="listbox"')
    expect(content).toContain('role="option"')
    expect(content).toContain('aria-selected={isSelected}')
    expect(content).toContain('portalToBody')
    expect(content).toContain('ArrowDown')
    expect(content).toContain('ArrowUp')
    expect(content).toContain('Home')
    expect(content).toContain('End')
    expect(content).toContain('Escape')
  })

  it('verifies app.css enforces unconditional appearance:none custom checkboxes/radios and unified .segmented-control', () => {
    const appCss = fs.readFileSync(path.resolve('src/app.css'), 'utf8')
    expect(appCss).toContain("input[type='checkbox']:not(.toggle-switch input):not(.toggle input)")
    expect(appCss).toContain('--omni-icon-check')
    expect(appCss).toContain('--omni-icon-dash')
    expect(appCss).toContain('.segmented-control {')
  })
})
