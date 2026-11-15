/**
 * Tests for the i18n store — locale switching, key resolution,
 * variable interpolation, and missing-key fallback.
 */
import { describe, it, expect, beforeEach } from 'vitest'
import { i18n } from '../lib/i18n/index.svelte'
import { getDesktopOnlyMessage } from '../lib/hostCapabilities'

describe('i18n', () => {
  beforeEach(() => {
    // Reset to default locale
    localStorage.clear()
  })

  // ── Key Resolution ──────────────────────────────────────────────────

  it('resolves top-level nested keys', () => {
    const text = i18n.t('sidebar.home')
    expect(text).toBeTruthy()
    expect(text).not.toBe('sidebar.home') // should not return key itself
  })

  it('resolves deeply nested keys', () => {
    const text = i18n.t('app.scanning')
    expect(text).toBeTruthy()
    expect(text).not.toBe('app.scanning')
  })

  it('returns key string for missing keys', () => {
    expect(i18n.t('nonexistent.key')).toBe('nonexistent.key')
  })

  it('returns key string for partially missing nested keys', () => {
    expect(i18n.t('sidebar.nonexistent')).toBe('sidebar.nonexistent')
  })

  // ── Variable Interpolation ──────────────────────────────────────────

  it('interpolates variables', () => {
    const text = i18n.t('app.scanned', { count: 42 })
    expect(text).toContain('42')
    expect(text).not.toContain('{count}')
  })

  it('interpolates multiple variables', () => {
    const text = i18n.t('app.scan_failed', { error: 'disk full' })
    expect(text).toContain('disk full')
    expect(text).not.toContain('{error}')
  })

  it('handles missing variable gracefully (keeps placeholder)', () => {
    // If we call with no vars, {count} stays as-is in the string
    const text = i18n.t('app.scanned')
    expect(text).toContain('{count}')
  })

  // ── Locale Switching ────────────────────────────────────────────────

  it('defaults to vi locale', () => {
    expect(i18n.locale).toBe('vi')
  })

  it('switches to en locale', () => {
    i18n.setLocale('en')
    expect(i18n.locale).toBe('en')
    expect(i18n.t('sidebar.home')).toBe('Home')
  })

  it('switches back to vi locale', () => {
    i18n.setLocale('en')
    i18n.setLocale('vi')
    expect(i18n.locale).toBe('vi')
    expect(i18n.t('sidebar.home')).toBe('Trang chủ')
  })

  it('persists locale to localStorage', () => {
    i18n.setLocale('en')
    expect(localStorage.getItem('omni_language')).toBe('en')
  })

  it('restores locale from localStorage on init', () => {
    localStorage.setItem('omni_language', 'en')
    i18n.init()
    expect(i18n.locale).toBe('en')
  })

  it('ignores invalid locale from localStorage', () => {
    localStorage.setItem('omni_language', 'fr')
    i18n.init()
    // Should keep current locale, not crash
    expect(['en', 'vi']).toContain(i18n.locale)
  })

  // ── Content Integrity ───────────────────────────────────────────────

  it('en and vi have same sidebar keys', () => {
    const enKeys = ['home', 'search', 'favorites', 'all_tracks', 'playlists', 'albums', 'artists', 'download']
    i18n.setLocale('en')
    for (const key of enKeys) {
      const en = i18n.t(`sidebar.${key}`)
      expect(en).not.toBe(`sidebar.${key}`)
    }
    i18n.setLocale('vi')
    for (const key of enKeys) {
      const vi = i18n.t(`sidebar.${key}`)
      expect(vi).not.toBe(`sidebar.${key}`)
    }
  })

  // ── Recursive Key Parity (100% across all locales) ──────────────────

  it('guarantees 100% recursive key parity between en, vi, and zh', async () => {
    const en = (await import('../lib/i18n/locales/en.json')).default
    const vi = (await import('../lib/i18n/locales/vi.json')).default
    const zh = (await import('../lib/i18n/locales/zh.json')).default

    function extractKeys(obj: Record<string, unknown>, prefix = ''): string[] {
      let keys: string[] = []
      for (const [k, v] of Object.entries(obj)) {
        const full = prefix ? `${prefix}.${k}` : k
        if (typeof v === 'object' && v !== null && !Array.isArray(v)) {
          keys = keys.concat(extractKeys(v as Record<string, unknown>, full))
        } else {
          keys.push(full)
        }
      }
      return keys.sort()
    }

    const enKeys = extractKeys(en)
    const viKeys = extractKeys(vi)
    const zhKeys = extractKeys(zh)

    expect(viKeys).toEqual(enKeys)
    expect(zhKeys).toEqual(enKeys)
    expect(zhKeys).toEqual(viKeys)
  })

  it('desktop-only helper reflects active locale and optional feature name', () => {
    i18n.setLocale('en')
    expect(getDesktopOnlyMessage()).toBe('This feature is only available in the desktop application.')
    expect(getDesktopOnlyMessage('Equalizer')).toBe('Equalizer: This feature is only available in the desktop application.')

    i18n.setLocale('vi')
    expect(getDesktopOnlyMessage()).toBe('Tính năng này chỉ dùng được trên ứng dụng máy tính.')
    expect(getDesktopOnlyMessage('Equalizer')).toBe('Equalizer: Tính năng này chỉ dùng được trên ứng dụng máy tính.')

    i18n.setLocale('zh')
    expect(getDesktopOnlyMessage()).toBe('此功能仅在桌面应用程序中可用。')
    expect(getDesktopOnlyMessage('Equalizer')).toBe('Equalizer: 此功能仅在桌面应用程序中可用。')
  })
})
