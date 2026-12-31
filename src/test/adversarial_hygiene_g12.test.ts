import { describe, it, expect } from 'vitest'
import fs from 'fs'
import path from 'path'
import { i18n } from '../lib/i18n/index.svelte'
import { getDesktopOnlyMessage, DESKTOP_ONLY_MESSAGE } from '../lib/hostCapabilities'
import {
  normalizeString,
  isAlreadyDownloaded,
  ShazamStateMachine,
  type ShazamResult,
} from '../lib/shazamUtils'

describe('Adversarial Challenge: Offline Fonts & CSP Enforcement', () => {
  it('strictly prohibits remote Google Font domains in CSP configuration', () => {
    const tauriConfPath = path.resolve('src-tauri/tauri.conf.json')
    const tauriConf = JSON.parse(fs.readFileSync(tauriConfPath, 'utf8'))
    const csp: string = tauriConf.app?.security?.csp || ''

    expect(csp).toBeTruthy()
    expect(csp).not.toContain('fonts.googleapis.com')
    expect(csp).not.toContain('fonts.gstatic.com')
    expect(csp).toMatch(/font-src\s+'self'\s+data:/)
    expect(csp).toMatch(/style-src\s+'self'\s+'unsafe-inline'/)
  })

  it('contains zero external font @import rules in CSS files', () => {
    const appCss = fs.readFileSync(path.resolve('src/app.css'), 'utf8')
    expect(appCss).not.toMatch(/@import\s+url\(['"]https?:\/\//i)
    expect(appCss).not.toContain('fonts.googleapis.com')
    expect(appCss).not.toContain('fonts.gstatic.com')
  })

  it('bundles all 7 Inter woff2 font files locally with valid WOFF2 magic headers', () => {
    const requiredFonts = [
      { name: 'Inter-Light.woff2', weight: 300 },
      { name: 'Inter-Regular.woff2', weight: 400 },
      { name: 'Inter-Medium.woff2', weight: 500 },
      { name: 'Inter-SemiBold.woff2', weight: 600 },
      { name: 'Inter-Bold.woff2', weight: 700 },
      { name: 'Inter-ExtraBold.woff2', weight: 800 },
      { name: 'Inter-Black.woff2', weight: 900 },
    ]

    const fontsDir = path.resolve('public/fonts')
    expect(fs.existsSync(fontsDir)).toBe(true)

    const appCss = fs.readFileSync(path.resolve('src/app.css'), 'utf8')

    for (const font of requiredFonts) {
      const filePath = path.join(fontsDir, font.name)
      expect(fs.existsSync(filePath), `Missing font file: ${font.name}`).toBe(true)

      const buffer = fs.readFileSync(filePath)
      // File must be non-trivial size (>50KB)
      expect(buffer.length).toBeGreaterThan(50 * 1024)

      // WOFF2 magic bytes are 'wOF2' = [0x77, 0x4F, 0x46, 0x32]
      expect(buffer[0]).toBe(0x77)
      expect(buffer[1]).toBe(0x4f)
      expect(buffer[2]).toBe(0x46)
      expect(buffer[3]).toBe(0x32)

      // Verify app.css declares @font-face for this font and weight
      expect(appCss).toContain(`/fonts/${font.name}`)
      expect(appCss).toContain(`font-weight: ${font.weight};`)
    }
  })
})

describe('Adversarial Challenge: 100% 3-Language i18n Key Parity & Robustness', () => {
  it('guarantees identical leaf key sets across en, vi, and zh locales', async () => {
    const en = (await import('../lib/i18n/locales/en.json')).default
    const vi = (await import('../lib/i18n/locales/vi.json')).default
    const zh = (await import('../lib/i18n/locales/zh.json')).default

    function extractLeafKeys(obj: Record<string, unknown>, prefix = ''): string[] {
      let keys: string[] = []
      for (const [k, v] of Object.entries(obj)) {
        const full = prefix ? `${prefix}.${k}` : k
        if (typeof v === 'object' && v !== null && !Array.isArray(v)) {
          keys = keys.concat(extractLeafKeys(v as Record<string, unknown>, full))
        } else {
          keys.push(full)
        }
      }
      return keys.sort()
    }

    const enKeys = extractLeafKeys(en)
    const viKeys = extractLeafKeys(vi)
    const zhKeys = extractLeafKeys(zh)

    expect(enKeys.length).toBeGreaterThanOrEqual(213)
    expect(viKeys.length).toBe(enKeys.length)
    expect(zhKeys.length).toBe(enKeys.length)

    expect(enKeys).toEqual(viKeys)
    expect(enKeys).toEqual(zhKeys)
    expect(viKeys).toEqual(zhKeys)

    // Ensure no empty string translations exist
    function assertNoEmptyValues(obj: Record<string, unknown>, lang: string, prefix = '') {
      for (const [k, v] of Object.entries(obj)) {
        const full = prefix ? `${prefix}.${k}` : k
        if (typeof v === 'object' && v !== null && !Array.isArray(v)) {
          assertNoEmptyValues(v as Record<string, unknown>, lang, full)
        } else {
          expect(typeof v, `[${lang}] ${full} is not string`).toBe('string')
          expect((v as string).trim().length, `[${lang}] ${full} is empty string`).toBeGreaterThan(0)
        }
      }
    }

    assertNoEmptyValues(en, 'en')
    assertNoEmptyValues(vi, 'vi')
    assertNoEmptyValues(zh, 'zh')
  })

  it('handles adversarial interpolation inputs and missing keys safely', () => {
    // Non-existent keys fail safely
    expect(i18n.t('__non_existent__.__bad_key__')).toBe('__non_existent__.__bad_key__')

    // Interpolation with regex special characters in replacement values
    i18n.setLocale('en')
    const withSpecial = i18n.t('app.scan_failed', { error: '$1 and *regex* (test)' })
    expect(withSpecial).toContain('$1 and *regex* (test)')

    // Numeric interpolation
    const withNum = i18n.t('app.scanned', { count: 0 })
    expect(withNum).toContain('0')

    // Desktop only message reflects locale switching
    i18n.setLocale('en')
    expect(getDesktopOnlyMessage()).toBe('This feature is only available in the desktop application.')
    expect(getDesktopOnlyMessage('Auto-EQ')).toBe('Auto-EQ: This feature is only available in the desktop application.')

    i18n.setLocale('vi')
    expect(getDesktopOnlyMessage()).toBe('Tính năng này chỉ dùng được trên ứng dụng máy tính.')
    expect(getDesktopOnlyMessage('Auto-EQ')).toBe('Auto-EQ: Tính năng này chỉ dùng được trên ứng dụng máy tính.')

    i18n.setLocale('zh')
    expect(getDesktopOnlyMessage()).toBe('此功能仅在桌面应用程序中可用。')
    expect(getDesktopOnlyMessage('Auto-EQ')).toBe('Auto-EQ: 此功能仅在桌面应用程序中可用。')

    expect(DESKTOP_ONLY_MESSAGE).toBeTruthy()
  })
})

describe('Adversarial Challenge: Shazam String Normalization, Deduplication & FSM', () => {
  it('stress-tests normalizeString with adversarial titles, punctuation, and brackets', () => {
    expect(normalizeString('')).toBe('')
    expect(normalizeString('   ')).toBe('')
    expect(normalizeString('Song (feat. Artist A) [Remastered] {Deluxe}')).toBe('songdeluxe')
    expect(normalizeString('Rock & Roll & Rock & Roll')).toBe('rockandrollandrockandroll')
    expect(normalizeString('---===///###$$$@@@***')).toBe('')
    expect(normalizeString('Track 2024 (Live at Wembley 1986) [FLAC]')).toBe('track2024')
    expect(normalizeString('  A  B  C  ')).toBe('abc')
  })

  it('stress-tests isAlreadyDownloaded with nulls, malformed track lists, and case variance', () => {
    const library = [
      { title: 'Imagine (2010 Mix)', artist: 'John Lennon & The Plastic Ono Band' },
      { title: 'Bohemian Rhapsody', artist: 'Queen' },
    ]

    // Null inputs
    expect(isAlreadyDownloaded(null, library)).toBe(false)
    expect(isAlreadyDownloaded({ title: 'Song', artist: 'Artist' }, null)).toBe(false)
    expect(isAlreadyDownloaded({ title: 'Song', artist: 'Artist' }, undefined)).toBe(false)
    expect(isAlreadyDownloaded({ title: 'Song', artist: 'Artist' }, [])).toBe(false)

    // Fuzzy matching
    expect(
      isAlreadyDownloaded(
        {
          title: 'Imagine',
          artist: 'John Lennon and The Plastic Ono Band',
        },
        library
      )
    ).toBe(true)

    // Non-match
    expect(
      isAlreadyDownloaded(
        {
          title: 'Imagine',
          artist: 'Paul McCartney',
        },
        library
      )
    ).toBe(false)
  })

  it('exhaustively asserts valid and invalid state transitions in ShazamStateMachine', () => {
    const sm = new ShazamStateMachine()
    expect(sm.state).toBe('idle')

    // Invalid transitions from idle
    expect(sm.process()).toBe(false)
    expect(sm.state).toBe('idle')
    expect(sm.found()).toBe(false)
    expect(sm.state).toBe('idle')
    expect(sm.notFound()).toBe(false)
    expect(sm.state).toBe('idle')

    // Start -> listening
    expect(sm.start()).toBe(true)
    expect(sm.state).toBe('listening')

    // Invalid from listening
    expect(sm.start()).toBe(false) // cannot start while listening
    expect(sm.found()).toBe(false) // cannot jump straight to found
    expect(sm.notFound()).toBe(false) // cannot jump straight to notFound
    expect(sm.state).toBe('listening')

    // Cancel back to idle
    sm.cancel()
    expect(sm.state).toBe('idle')

    // Lifecycle to found
    expect(sm.start()).toBe(true)
    expect(sm.process()).toBe(true)
    expect(sm.state).toBe('processing')

    // Invalid from processing
    expect(sm.start()).toBe(false)
    expect(sm.process()).toBe(false)
    expect(sm.state).toBe('processing')

    expect(sm.found()).toBe(true)
    expect(sm.state).toBe('found')

    // Restart from found
    expect(sm.start()).toBe(true)
    expect(sm.state).toBe('listening')
    expect(sm.process()).toBe(true)
    expect(sm.notFound()).toBe(true)
    expect(sm.state).toBe('not_found')

    // Restart from not_found
    expect(sm.start()).toBe(true)
    sm.error()
    expect(sm.state).toBe('error')

    // Restart from error
    expect(sm.start()).toBe(true)
    expect(sm.state).toBe('listening')
  })
})

describe('Adversarial Challenge: Licensing & Attribution Compliance', () => {
  it('asserts PolyForm-Noncommercial-1.0.0 in Cargo.toml and package.json', () => {
    const cargoToml = fs.readFileSync(path.resolve('src-tauri/Cargo.toml'), 'utf8')
    expect(cargoToml).toMatch(/^license\s*=\s*"PolyForm-Noncommercial-1\.0\.0"/m)

    const packageJson = JSON.parse(fs.readFileSync(path.resolve('package.json'), 'utf8'))
    expect(packageJson.license).toBe('PolyForm-Noncommercial-1.0.0')
  })

  it('asserts Apache-2.0 in Obscura workspace Cargo.toml', () => {
    const obscuraCargo = fs.readFileSync(path.resolve('src-tauri/crates/obscura/Cargo.toml'), 'utf8')
    expect(obscuraCargo).toMatch(/license\s*=\s*"Apache-2.0"/)
  })

  it('asserts valid root NOTICE file with Infinite Agent Labs required notices and attributions', () => {
    const noticePath = path.resolve('NOTICE')
    expect(fs.existsSync(noticePath)).toBe(true)
    const notice = fs.readFileSync(noticePath, 'utf8')

    expect(notice).toContain('Omni Music')
    expect(notice).toContain('Infinite Agent Labs')
    expect(notice).toContain('PolyForm-Noncommercial-1.0.0')
    expect(notice).toContain('Required Notice:')
    expect(notice).toContain('Obscura Headless Browser Engine')
    expect(notice).toContain('Apache License, Version 2.0')
    expect(notice).toContain('Inter Typeface')
    expect(notice).toContain('SIL Open Font License, Version 1.1')
  })

  it('asserts valid DISCLAIMER.md covering demo scope, non-commercial rules, paid data commitment, and brand reservation', () => {
    const disclaimerPath = path.resolve('DISCLAIMER.md')
    expect(fs.existsSync(disclaimerPath)).toBe(true)
    const disclaimer = fs.readFileSync(disclaimerPath, 'utf8')

    expect(disclaimer).toContain('Omni Music')
    expect(disclaimer).toContain('Omni Ecosystem')
    expect(disclaimer).toContain('Infinite Agent Labs')
    expect(disclaimer).toContain('PolyForm-Noncommercial-1.0.0')
    expect(disclaimer).toMatch(/non-commercial|noncommercial/i)
    expect(disclaimer).toMatch(/production/i)
    expect(disclaimer).toMatch(/paid/i)
    expect(disclaimer).toMatch(/trademark/i)
  })

  it('asserts valid Obscura crate NOTICE file with Apache 2.0 text', () => {
    const obscuraNoticePath = path.resolve('src-tauri/crates/obscura/NOTICE')
    expect(fs.existsSync(obscuraNoticePath)).toBe(true)
    const obscuraNotice = fs.readFileSync(obscuraNoticePath, 'utf8')

    expect(obscuraNotice).toContain('Obscura Headless Browser Engine')
    expect(obscuraNotice).toContain('Apache License, Version 2.0')
  })

  it('confirms absence of stray file named "-"', () => {
    expect(fs.existsSync(path.resolve('-'))).toBe(false)
  })
})
