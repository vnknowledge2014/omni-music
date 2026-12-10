/**
 * Tests for the markdown render-surface defences.
 * These guard against exfiltration via agent-authored <img> tags.
 */
import { describe, it, expect } from 'vitest'
import {
  isAllowedImageHost,
  sanitizeImageUrl,
  safeExternalHref,
  sanitizeQrSvg,
  sanitizeLocaleHtml,
  sanitizeMarkdownHtml,
  ALLOWED_IMAGE_HOSTS,
} from '../lib/security'

describe('isAllowedImageHost', () => {
  it('accepts the artwork CDNs the app actually uses', () => {
    expect(isAllowedImageHost('is1-ssl.mzstatic.com')).toBe(true)
    expect(isAllowedImageHost('i.ytimg.com')).toBe(true)
    expect(isAllowedImageHost('coverartarchive.org')).toBe(true)
    expect(isAllowedImageHost('ia801504.us.archive.org')).toBe(true)
    expect(isAllowedImageHost('picsum.photos')).toBe(true)
  })

  it('is case- and trailing-dot-insensitive', () => {
    expect(isAllowedImageHost('I.YTIMG.COM')).toBe(true)
    expect(isAllowedImageHost('i.ytimg.com.')).toBe(true)
  })

  it('rejects arbitrary hosts', () => {
    expect(isAllowedImageHost('evil.example.com')).toBe(false)
    expect(isAllowedImageHost('localhost')).toBe(false)
    expect(isAllowedImageHost('')).toBe(false)
  })

  it('cannot be fooled by suffix look-alikes', () => {
    // "notytimg.com" must not match the "ytimg.com" entry.
    expect(isAllowedImageHost('notytimg.com')).toBe(false)
    expect(isAllowedImageHost('evil-mzstatic.com')).toBe(false)
    expect(isAllowedImageHost('ytimg.com.evil.net')).toBe(false)
  })
})

describe('sanitizeImageUrl', () => {
  it('keeps allowlisted https images', () => {
    expect(sanitizeImageUrl('https://i.ytimg.com/vi/abc/hqdefault.jpg')).toBe(
      'https://i.ytimg.com/vi/abc/hqdefault.jpg',
    )
  })

  it('strips the query string that carries exfiltrated data', () => {
    expect(sanitizeImageUrl('https://i.ytimg.com/vi/a.jpg?leak=SECRET&more=DATA')).toBe(
      'https://i.ytimg.com/vi/a.jpg',
    )
    expect(sanitizeImageUrl('https://picsum.photos/500/500#SECRET')).toBe(
      'https://picsum.photos/500/500',
    )
  })

  it('drops images pointing at attacker-controlled hosts', () => {
    expect(sanitizeImageUrl('https://evil.example.com/log?d=SECRET')).toBeNull()
    expect(sanitizeImageUrl('https://attacker.io/pixel.gif')).toBeNull()
  })

  it('drops non-https schemes', () => {
    expect(sanitizeImageUrl('http://i.ytimg.com/vi/a.jpg')).toBeNull()
    expect(sanitizeImageUrl('javascript:alert(1)')).toBeNull()
    expect(sanitizeImageUrl('file:///etc/passwd')).toBeNull()
    // The local file protocol must not be reachable from agent markdown.
    expect(sanitizeImageUrl('omni://localhost/etc/passwd')).toBeNull()
  })

  it('keeps inline raster data images and rejects data:image/svg+xml', () => {
    const png = 'data:image/png;base64,iVBORw0KGgo='
    expect(sanitizeImageUrl(png)).toBe(png)
    expect(sanitizeImageUrl('data:image/svg+xml,<svg onload=alert(1)>')).toBeNull()
    expect(sanitizeImageUrl('data:image/svg+xml;base64,PHN2Zz4=')).toBeNull()
  })

  it('drops malformed and empty input', () => {
    expect(sanitizeImageUrl('')).toBeNull()
    expect(sanitizeImageUrl('not a url')).toBeNull()
  })

  it('every allowlist entry is a bare registrable domain', () => {
    for (const host of ALLOWED_IMAGE_HOSTS) {
      expect(host.startsWith('*')).toBe(false)
      expect(host.startsWith('.')).toBe(false)
      expect(host).toContain('.')
    }
  })
})

describe('DOMPurify wrappers fail closed without a DOM window', () => {
  it('returns empty string when called in a windowless Node runtime', () => {
    expect(sanitizeQrSvg('<svg></svg>')).toBe('')
    expect(sanitizeLocaleHtml('<strong>ok</strong>')).toBe('')
    expect(sanitizeMarkdownHtml('<p>ok</p>')).toBe('')
  })
})

describe('safeExternalHref', () => {
  it('allows https and http external URLs', () => {
    expect(safeExternalHref('https://www.shazam.com/track/12345')).toBe(
      'https://www.shazam.com/track/12345',
    )
    expect(safeExternalHref('http://example.com/song')).toBe('http://example.com/song')
  })

  it('blocks dangerous or non-web protocols and malformed input', () => {
    expect(safeExternalHref('javascript:alert(1)')).toBeNull()
    expect(safeExternalHref('data:text/html,<script>alert(1)</script>')).toBeNull()
    expect(safeExternalHref('file:///etc/passwd')).toBeNull()
    expect(safeExternalHref('omni://localhost/etc/passwd')).toBeNull()
    expect(safeExternalHref('')).toBeNull()
    expect(safeExternalHref(null)).toBeNull()
    expect(safeExternalHref(undefined)).toBeNull()
    expect(safeExternalHref('not a valid url')).toBeNull()
  })
})
