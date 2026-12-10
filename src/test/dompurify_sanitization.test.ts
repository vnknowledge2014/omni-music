// @vitest-environment jsdom
/**
 * Real DOMPurify (jsdom) verification for all `{@html}` render surfaces:
 * - SettingsView QR SVGs (`sanitizeQrSvg` with `USE_PROFILES: { svg: true }`)
 * - DownloadView & TokenGate i18n helper strings (`sanitizeLocaleHtml` with `<strong>` only)
 * - OmniContextPane markdown replies (`sanitizeMarkdownHtml` + `marked.parse`)
 * - Static audit ensuring zero unsanitized `{@html}` sites or raw emojis remain in `src/`
 */
import { describe, it, expect } from 'vitest'
import fs from 'node:fs'
import path from 'node:path'
import QRCode from 'qrcode'
import { marked } from 'marked'
import { i18n } from '../lib/i18n/index.svelte'
import {
  sanitizeQrSvg,
  sanitizeLocaleHtml,
  sanitizeMarkdownHtml,
} from '../lib/security'

function collectFiles(dir: string, exts: string[]): string[] {
  const out: string[] = []
  for (const entry of fs.readdirSync(dir, { withFileTypes: true })) {
    const full = path.join(dir, entry.name)
    if (entry.isDirectory()) {
      if (entry.name !== 'test' && entry.name !== 'node_modules') {
        out.push(...collectFiles(full, exts))
      }
    } else if (entry.isFile() && exts.some((ext) => entry.name.endsWith(ext))) {
      out.push(full)
    }
  }
  return out
}

describe('DOMPurify QR SVG sanitization (SettingsView)', () => {
  it('preserves valid QRCode SVG geometry and crispEdges styling', async () => {
    const rawSvg = await QRCode.toString('http://192.168.1.42:37711/?token=guest-123', {
      type: 'svg',
      width: 180,
      margin: 2,
      errorCorrectionLevel: 'M',
    })
    const clean = sanitizeQrSvg(rawSvg)

    expect(clean).toContain('<svg')
    expect(clean).toContain('viewBox=')
    expect(clean).toContain('width="180"')
    expect(clean).toContain('height="180"')
    expect(clean).toContain('shape-rendering="crispEdges"')
    expect(clean).toContain('<path')
    expect(clean).toContain('fill="#ffffff"')
    expect(clean).toContain('stroke="#000000"')
  })

  it('strips script, onload, foreignObject, javascript: links, and SVG filter payloads', () => {
    const hostileSvg = [
      '<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 33 33" onload="alert(1)">',
      '<script>alert("xss")</script>',
      '<foreignObject><body onload="alert(2)"><iframe src="https://evil.test"></iframe></body></foreignObject>',
      '<filter id="f"><feImage href="https://evil.example/leak"/></filter>',
      '<a href="javascript:alert(3)"><path d="M0 0h10v10H0z" onmouseover="alert(4)"/></a>',
      '</svg>',
    ].join('')

    const clean = sanitizeQrSvg(hostileSvg)

    const cleanLower = clean.toLowerCase()
    expect(cleanLower).not.toContain('<script')
    expect(cleanLower).not.toContain('onload')
    expect(cleanLower).not.toContain('onmouseover')
    expect(cleanLower).not.toContain('foreignobject')
    expect(cleanLower).not.toContain('javascript:')
    expect(cleanLower).not.toContain('feimage')
    expect(cleanLower).not.toContain('evil.example')
    expect(clean).toContain('<svg')
    expect(clean).toContain('<path d="M0 0h10v10H0z"')
  })
})

describe('DOMPurify Locale HTML sanitization (DownloadView & TokenGate)', () => {
  it('retains exact <strong> formatting across en, vi, and zh for all tip/step keys', () => {
    const keys = [
      'download.tip_search',
      'download.tip_paste',
      'token_gate.step_1',
      'token_gate.step_2',
    ] as const

    for (const locale of ['en', 'vi', 'zh'] as const) {
      i18n.setLocale(locale)
      for (const key of keys) {
        const raw = i18n.t(key)
        const clean = sanitizeLocaleHtml(raw)
        expect(clean).toBe(raw)
        expect(clean).toContain('<strong>')
        expect(clean).toContain('</strong>')
      }
    }
  })

  it('strips scripts, event handlers, attributes, and non-allowlisted tags from locale strings', () => {
    const dirty =
      '<strong onclick="alert(1)" data-x="1">Safe</strong> ' +
      '<img src="x" onerror="alert(2)">' +
      '<a href="javascript:alert(3)">click</a>' +
      '<script>alert(4)</script>' +
      '<b>bold</b>'

    const clean = sanitizeLocaleHtml(dirty)

    expect(clean).toContain('<strong>Safe</strong>')
    expect(clean).not.toContain('onclick')
    expect(clean).not.toContain('data-x')
    expect(clean).not.toContain('<img')
    expect(clean).not.toContain('onerror')
    expect(clean).not.toContain('<a')
    expect(clean).not.toContain('javascript:')
    expect(clean).not.toContain('<script')
    expect(clean).not.toContain('<b>')
    expect(clean).toContain('bold')
  })
})

describe('DOMPurify Markdown sanitization (OmniContextPane)', () => {
  function renderChatMarkdown(md: string): string {
    const raw = marked.parse(md, { breaks: true, gfm: true }) as string
    return sanitizeMarkdownHtml(raw)
  }

  it('preserves safe markdown formatting, code blocks, external https links, and allowlisted artwork', () => {
    const md = [
      '### Track Summary',
      '',
      '**Title:** *Midnight City*',
      '',
      '- Inline `code` and [Official](https://www.shazam.com/track/123)',
      '',
      '![Cover](https://i.ytimg.com/vi/abc123/hqdefault.jpg?secret=drop)',
    ].join('\n')

    const clean = renderChatMarkdown(md)

    expect(clean).toContain('<h3>Track Summary</h3>')
    expect(clean).toContain('<strong>Title:</strong>')
    expect(clean).toContain('<em>Midnight City</em>')
    expect(clean).toContain('<code>code</code>')
    expect(clean).toContain('href="https://www.shazam.com/track/123"')
    expect(clean).toContain('rel="noopener noreferrer"')
    expect(clean).toContain('src="https://i.ytimg.com/vi/abc123/hqdefault.jpg"')
    expect(clean).not.toContain('secret=drop')
    expect(clean).toContain('loading="lazy"')
    expect(clean).toContain('referrerpolicy="no-referrer"')
  })

  it('neutralizes javascript:, vbscript:, data:, file:, omni: links and XSS event payloads', () => {
    const malicious = [
      '[js](javascript:alert(1))',
      '[js-upper](JAVASCRIPT:alert(1))',
      '[vbs](vbscript:msgbox(1))',
      '[data](data:text/html,<script>alert(1)</script>)',
      '[file](file:///etc/passwd)',
      '[omni](omni://localhost/etc/passwd)',
      '<a href="&#x6a;avascript:alert(1)" onclick="alert(2)">entity</a>',
      '<a href="https://example.com" target="evilFrame" onmouseover="alert(3)">good</a>',
      '<img src="https://evil.example.com/pixel.png?leak=token" onerror="alert(4)">',
      '<img src="data:image/svg+xml,<svg onload=alert(5)>">',
      '<svg onload="alert(6)"><script>alert(7)</script></svg>',
      '<iframe src="https://evil.example.com"></iframe>',
    ].join('\n\n')

    const clean = renderChatMarkdown(malicious)

    expect(clean.toLowerCase()).not.toContain('javascript:')
    expect(clean.toLowerCase()).not.toContain('vbscript:')
    expect(clean.toLowerCase()).not.toContain('data:text/html')
    expect(clean.toLowerCase()).not.toContain('data:image/svg+xml')
    expect(clean.toLowerCase()).not.toContain('file:///')
    expect(clean.toLowerCase()).not.toContain('omni://')
    expect(clean.toLowerCase()).not.toContain('onclick')
    expect(clean.toLowerCase()).not.toContain('onmouseover')
    expect(clean.toLowerCase()).not.toContain('onerror')
    expect(clean.toLowerCase()).not.toContain('onload')
    expect(clean.toLowerCase()).not.toContain('<script')
    expect(clean.toLowerCase()).not.toContain('<svg')
    expect(clean.toLowerCase()).not.toContain('<iframe')
    expect(clean.toLowerCase()).not.toContain('evil.example.com')
    expect(clean).not.toContain('target="evilFrame"')
    expect(clean).toContain('href="https://example.com/"')
    expect(clean).toContain('rel="noopener noreferrer"')
  })

  it('keeps markdown hooks isolated from QR SVG and locale HTML sanitizers', () => {
    renderChatMarkdown('<a href="https://example.com">link</a>')
    const svg = sanitizeQrSvg('<svg xmlns="http://www.w3.org/2000/svg"><path d="M0 0"/></svg>')
    expect(svg).toContain('<svg')
    expect(sanitizeLocaleHtml('<strong>Hi</strong>')).toBe('<strong>Hi</strong>')
  })
})

describe('Frontend {@html} & UI Hygiene Source Audit', () => {
  it('routes every {@html} expression in Svelte files through a sanitizer', () => {
    const svelteFiles = collectFiles(path.resolve('src'), ['.svelte'])
    const unsanitized: string[] = []

    for (const file of svelteFiles) {
      const rel = path.relative(process.cwd(), file)
      const lines = fs.readFileSync(file, 'utf8').split('\n')
      lines.forEach((line, idx) => {
        const match = /\{@html\s+([^}]+)\}/.exec(line)
        if (!match) return
        const expr = match[1].trim()
        const isSafeQr =
          rel === 'src/lib/components/SettingsView.svelte' &&
          (expr === 'guestQrSvg' || expr === 'pairingQrSvg')
        const usesSanitizer =
          /^(?:sanitizeLocaleHtml|sanitizedMarkdown|sanitizeMarkdownHtml|sanitizeQrSvg)\(/.test(expr)
        if (!usesSanitizer && !isSafeQr) {
          unsanitized.push(`${rel}:${idx + 1}: ${expr}`)
        }
      })
    }

    expect(unsanitized).toEqual([])
  })

  it('enforces zero raw emoji literals across src/ components, logic, and locales', () => {
    const files = collectFiles(path.resolve('src'), ['.svelte', '.ts', '.js', '.json'])
    const emojiRe = /[\u{1F300}-\u{1FAFF}\u{2600}-\u{27BF}]/u
    const offenders: string[] = []

    for (const file of files) {
      const content = fs.readFileSync(file, 'utf8')
      if (emojiRe.test(content)) {
        offenders.push(path.relative(process.cwd(), file))
      }
    }

    expect(offenders).toEqual([])
  })
})
