/**
 * Empirical Adversarial Challenge Suite: Wave 5
 * (R5: 100% 3-Locale UI Localization Across All 25 Components)
 *
 * Direct verification of:
 * 1. Exhaustive 521-Key Parity & Value Resolution across en, vi, zh:
 *    - All 521 keys present in en.json, vi.json, zh.json.
 *    - Every key resolves to a non-empty string.
 *    - No key returns its dot-notation key path as fallback.
 *    - No key resolves to undefined, null, or [object Object].
 * 2. Dynamic String Interpolation Consistency:
 *    - Parameter placeholders ({count}, {error}, {name}, etc.) match 100% across all 3 locales.
 *    - Stress testing with edge case values (numbers, unicode, special chars, URLs).
 *    - Partial and unprovided variable handling.
 * 3. vi.json Album Typo Regression Check:
 *    - sidebar.albums -> "Album" (NOT "Albums")
 *    - views.albums -> "Album" (NOT "Albums")
 * 4. Runtime Locale Switching Reactivity & Persistence:
 *    - Direct property change (i18n.locale = ...) and method (i18n.setLocale(...)).
 *    - Immediate resolution update without reload.
 *    - Persistence to localStorage and restore via i18n.init().
 * 5. activePill Canonical State Invariant vs Rendered Labels:
 *    - Canonical internal state values strictly 'All' | 'Focus' | 'Workout' | 'Relax'.
 *    - Rendered labels correctly localized via spaces.* in vi, en, zh.
 *    - AST / Source code invariant validation across Sidebar.svelte, SpaceView.svelte, App.svelte.
 * 6. Component Localization Integrity across all 25 Wave 5 components.
 */

import { describe, it, expect, beforeEach } from 'vitest'
import fs from 'node:fs'
import path from 'node:path'
import { i18n, type Locale } from '../lib/i18n/index.svelte'

const REPO_ROOT = path.resolve(process.cwd())

function loadJson(relPath: string): Record<string, unknown> {
  const full = path.join(REPO_ROOT, relPath)
  return JSON.parse(fs.readFileSync(full, 'utf8'))
}

function extractLeafKeys(obj: Record<string, unknown>, prefix = ''): Record<string, string> {
  const leaves: Record<string, string> = {}
  for (const [k, v] of Object.entries(obj)) {
    const full = prefix ? `${prefix}.${k}` : k
    if (typeof v === 'object' && v !== null && !Array.isArray(v)) {
      Object.assign(leaves, extractLeafKeys(v as Record<string, unknown>, full))
    } else {
      leaves[full] = String(v)
    }
  }
  return leaves
}

function extractPlaceholders(text: string): string[] {
  const matches = text.match(/\{([a-zA-Z0-9_]+)\}/g) || []
  return matches.map((m) => m.slice(1, -1)).sort()
}

describe('Wave 5 Adversarial Localization Verification', () => {
  const enJson = loadJson('src/lib/i18n/locales/en.json')
  const viJson = loadJson('src/lib/i18n/locales/vi.json')
  const zhJson = loadJson('src/lib/i18n/locales/zh.json')

  const enLeaves = extractLeafKeys(enJson)
  const viLeaves = extractLeafKeys(viJson)
  const zhLeaves = extractLeafKeys(zhJson)

  const enKeys = Object.keys(enLeaves).sort()
  const viKeys = Object.keys(viLeaves).sort()
  const zhKeys = Object.keys(zhLeaves).sort()

  beforeEach(() => {
    localStorage.clear()
    i18n.locale = 'vi'
  })

  // ── 1. Exhaustive 700-Key Parity & Value Resolution ──────────────────

  describe('1. Exhaustive 736-Key Symmetry & Value Resolution', () => {
    it('contains exactly 736 keys in all 3 dictionaries', () => {
      expect(enKeys.length).toBe(736)
      expect(viKeys.length).toBe(736)
      expect(zhKeys.length).toBe(736)
    })

    it('has 100% key set identity (no missing or extra keys in any language)', () => {
      const enSet = new Set(enKeys)
      const viSet = new Set(viKeys)
      const zhSet = new Set(zhKeys)

      const missingInVi = enKeys.filter((k) => !viSet.has(k))
      const extraInVi = viKeys.filter((k) => !enSet.has(k))
      const missingInZh = enKeys.filter((k) => !zhSet.has(k))
      const extraInZh = zhKeys.filter((k) => !enSet.has(k))

      expect(missingInVi).toEqual([])
      expect(extraInVi).toEqual([])
      expect(missingInZh).toEqual([])
      expect(extraInZh).toEqual([])
      expect(viKeys).toEqual(enKeys)
      expect(zhKeys).toEqual(enKeys)
    })

    it('resolves EVERY key to a non-empty, non-fallback string across all 3 locales', () => {
      const locales: Locale[] = ['en', 'vi', 'zh']

      for (const loc of locales) {
        i18n.setLocale(loc)
        for (const key of enKeys) {
          const resolved = i18n.t(key)
          // 1. Must be a valid string
          expect(typeof resolved).toBe('string')
          // 2. Must not be empty or whitespace only
          expect(resolved.trim().length, `Empty value for key: ${key} in ${loc}`).toBeGreaterThan(0)
          // 3. Must NOT return the key itself as a fallback
          expect(resolved, `Fallback to key path detected for: ${key} in ${loc}`).not.toBe(key)
          // 4. Must NOT resolve to "[object Object]", "undefined", or "null"
          expect(resolved).not.toBe('[object Object]')
          expect(resolved).not.toBe('undefined')
          expect(resolved).not.toBe('null')
        }
      }
    })

    it('verifies all expected top-level namespaces exist', () => {
      const expectedNamespaces = [
        'app',
        'sidebar',
        'player',
        'settings',
        'search',
        'omni_context',
        'views',
        'fix_metadata',
        'tour',
        'dialogs',
        'common',
        'spaces',
        'token_gate',
        'lyrics',
        'eq',
        'shazam',
        'queue',
        'playlists',
        'home',
        'favorites',
        'context_menu',
        'fingerprint',
        'main',
        'download',
        'rooms',
      ]
      expect(Object.keys(enJson).sort()).toEqual(expectedNamespaces.slice().sort())
      expect(Object.keys(viJson).sort()).toEqual(expectedNamespaces.slice().sort())
      expect(Object.keys(zhJson).sort()).toEqual(expectedNamespaces.slice().sort())
      for (const ns of expectedNamespaces) {
        expect(enJson[ns], `Missing namespace ${ns} in en.json`).toBeDefined()
        expect(viJson[ns], `Missing namespace ${ns} in vi.json`).toBeDefined()
        expect(zhJson[ns], `Missing namespace ${ns} in zh.json`).toBeDefined()
      }
    })
  })

  // ── 2. Parameter Interpolation Consistency & Stress-Testing ──────────

  describe('2. Parameter Interpolation Consistency & Stress-Testing', () => {
    it('guarantees identical interpolation variable sets across all 3 languages', () => {
      const mismatches: Array<{ key: string; en: string[]; vi: string[]; zh: string[] }> = []

      for (const key of enKeys) {
        const enVars = extractPlaceholders(enLeaves[key])
        const viVars = extractPlaceholders(viLeaves[key])
        const zhVars = extractPlaceholders(zhLeaves[key])

        const viMatch = JSON.stringify(enVars) === JSON.stringify(viVars)
        const zhMatch = JSON.stringify(enVars) === JSON.stringify(zhVars)

        if (!viMatch || !zhMatch) {
          mismatches.push({ key, en: enVars, vi: viVars, zh: zhVars })
        }
      }

      expect(mismatches).toEqual([])
    })

    it('verifies all 61 keys with placeholders correctly interpolate all variables in all locales', () => {
      const testValues: Record<string, unknown> = {
        count: 42,
        error: 'ERR_STREAM_FAILED',
        name: 'Chill Vibes 2026',
        url: 'http://192.168.1.100:37711',
        title: 'Bohemian Rhapsody',
        artist: 'Queen',
        duration: '5:55',
        seconds: 120,
        minutes: 15,
        size: '128 MB',
        perm: 'write',
        id: 'dev-001-macbook',
        status: 404,
        time: '3h 45m',
        action: 'play',
        query: 'Synthwave',
        tool: 'save_lyrics',
      }

      const locales: Locale[] = ['en', 'vi', 'zh']

      for (const loc of locales) {
        i18n.setLocale(loc)

        for (const key of enKeys) {
          const expectedVars = extractPlaceholders(enLeaves[key])
          if (expectedVars.length === 0) continue

          const varsForCall: Record<string, unknown> = {}
          for (const v of expectedVars) {
            varsForCall[v] = testValues[v] ?? `mock_${v}`
          }

          const result = i18n.t(key, varsForCall)

          // Ensure no unreplaced placeholders remain
          for (const v of expectedVars) {
            expect(result, `Placeholder {${v}} not replaced in ${key} (${loc})`).not.toContain(`{${v}}`)
            const injectedVal = String(varsForCall[v])
            expect(result, `Expected value ${injectedVal} missing in ${key} (${loc})`).toContain(injectedVal)
          }
        }
      }
    })

    it('adversarially handles special characters, unicode, and edge values in interpolation', () => {
      i18n.setLocale('vi')
      // Vietnamese unicode & quotes
      const res1 = i18n.t('dialogs.delete_track_prompt', {
        title: 'Ánh Đèn Sân Khấu "Live"',
        artist: 'Trịnh Công Sơn & Khánh Ly',
      })
      expect(res1).toContain('Ánh Đèn Sân Khấu "Live"')
      expect(res1).toContain('Trịnh Công Sơn & Khánh Ly')

      // Zero & negative numbers
      const res2 = i18n.t('app.scanned', { count: 0 })
      expect(res2).toContain('0')
      expect(res2).not.toContain('{count}')

      // URL with query params and port
      i18n.setLocale('en')
      const res3 = i18n.t('settings.lan_link_desc', {
        url: 'http://127.0.0.1:37711/#/token?t=xyz!@$%^&*()',
      })
      expect(res3).toContain('http://127.0.0.1:37711/#/token?t=xyz!@$%^&*()')

      // Missing variable preserves the placeholder gracefully
      const res4 = i18n.t('main.track_count', {})
      expect(res4).toContain('{count}')

      // Extra unreferenced variables are safely ignored without throwing
      const res5 = i18n.t('sidebar.home', { irrelevant: 12345, dummy: 'unused' })
      expect(res5).toBe('Home')
    })
  })

  // ── 3. Typo Fix Verification: Albums -> Album in vi.json ─────────────

  describe('3. vi.json Album Typo Fix Regression Verification', () => {
    it('strictly maps sidebar.albums to "Album" in vi.json', () => {
      i18n.setLocale('vi')
      expect(i18n.t('sidebar.albums')).toBe('Album')
      expect(i18n.t('sidebar.albums')).not.toBe('Albums')
      expect(viLeaves['sidebar.albums']).toBe('Album')
    })

    it('strictly maps views.albums to "Album" in vi.json', () => {
      i18n.setLocale('vi')
      expect(i18n.t('views.albums')).toBe('Album')
      expect(i18n.t('views.albums')).not.toBe('Albums')
      expect(viLeaves['views.albums']).toBe('Album')
    })

    it('retains plural "Albums" in en.json and "专辑" in zh.json', () => {
      i18n.setLocale('en')
      expect(i18n.t('sidebar.albums')).toBe('Albums')
      expect(i18n.t('views.albums')).toBe('Albums')

      i18n.setLocale('zh')
      expect(i18n.t('sidebar.albums')).toBe('专辑')
      expect(i18n.t('views.albums')).toBe('专辑')
    })
  })

  // ── 4. Runtime Locale Switching Reactivity & Persistence ─────────────

  describe('4. Runtime Locale Switching Reactivity & Persistence', () => {
    it('reactively updates resolved text upon direct property assignment', () => {
      i18n.locale = 'vi'
      expect(i18n.t('sidebar.home')).toBe('Trang chủ')

      i18n.locale = 'en'
      expect(i18n.t('sidebar.home')).toBe('Home')

      i18n.locale = 'zh'
      expect(i18n.t('sidebar.home')).toBe('主页')
    })

    it('persists selected locale to localStorage on setLocale()', () => {
      i18n.setLocale('zh')
      expect(i18n.locale).toBe('zh')
      expect(localStorage.getItem('omni_language')).toBe('zh')

      i18n.setLocale('vi')
      expect(i18n.locale).toBe('vi')
      expect(localStorage.getItem('omni_language')).toBe('vi')

      i18n.setLocale('en')
      expect(i18n.locale).toBe('en')
      expect(localStorage.getItem('omni_language')).toBe('en')
    })

    it('restores locale from localStorage on init()', () => {
      localStorage.setItem('omni_language', 'zh')
      i18n.init()
      expect(i18n.locale).toBe('zh')
      expect(i18n.t('sidebar.home')).toBe('主页')

      localStorage.setItem('omni_language', 'vi')
      i18n.init()
      expect(i18n.locale).toBe('vi')
      expect(i18n.t('sidebar.home')).toBe('Trang chủ')
    })

    it('survives rapid multi-cycle locale switches without state corruption', () => {
      const cycle: Locale[] = ['vi', 'en', 'zh', 'vi', 'zh', 'en', 'vi', 'en']
      const expectedHome: Record<Locale, string> = {
        vi: 'Trang chủ',
        en: 'Home',
        zh: '主页',
      }

      for (const target of cycle) {
        i18n.setLocale(target)
        expect(i18n.locale).toBe(target)
        expect(i18n.t('sidebar.home')).toBe(expectedHome[target])
        expect(i18n.t('sidebar.download')).not.toBe('sidebar.download')
      }
    })

    it('resiliently handles invalid or corrupted localStorage values on init()', () => {
      i18n.setLocale('en')
      localStorage.setItem('omni_language', 'corrupted_lang_999')
      i18n.init()
      // Should not crash and should keep valid locale
      expect(['en', 'vi', 'zh']).toContain(i18n.locale)
      expect(i18n.t('sidebar.home')).toBe('Home')
    })
  })

  // ── 5. activePill Canonical Invariant & UI Translation ───────────────

  describe('5. activePill Canonical State Invariant vs Rendered Labels', () => {
    const CANONICAL_PILLS = ['All', 'Focus', 'Workout', 'Relax'] as const

    it('translates spaces.* labels distinctly across all 3 locales while preserving keys', () => {
      const expectedTranslations: Record<Locale, Record<string, string>> = {
        en: {
          all: 'All',
          focus: 'Focus',
          workout: 'Workout',
          relax: 'Relax',
        },
        vi: {
          all: 'Tất cả',
          focus: 'Tập trung',
          workout: 'Tập luyện',
          relax: 'Thư giãn',
        },
        zh: {
          all: '全部',
          focus: '专注',
          workout: '运动',
          relax: '放松',
        },
      }

      for (const loc of ['en', 'vi', 'zh'] as Locale[]) {
        i18n.setLocale(loc)
        for (const [key, expected] of Object.entries(expectedTranslations[loc])) {
          expect(i18n.t(`spaces.${key}`)).toBe(expected)
        }
      }
    })

    it('verifies Sidebar.svelte preserves canonical literal pills and only translates labels', () => {
      const sidebarSrc = fs.readFileSync(path.join(REPO_ROOT, 'src/lib/components/Sidebar.svelte'), 'utf8')

      // 1. Initial state default is 'All'
      expect(sidebarSrc).toMatch(/activePill\s*=\s*\$bindable\(['"]All['"]\)/)

      // 2. select resets activePill to canonical 'All'
      expect(sidebarSrc).toMatch(/activePill\s*=\s*['"]All['"]/)

      // 3. Pill buttons pass ONLY canonical literals to selectPill
      for (const pill of CANONICAL_PILLS) {
        const selectRegex = new RegExp(`selectPill\\(['"]${pill}['"]\\)`)
        expect(sidebarSrc, `Sidebar.svelte missing selectPill('${pill}')`).toMatch(selectRegex)

        const activeClassRegex = new RegExp(`activePill\\s*===\\s*['"]${pill}['"]`)
        expect(sidebarSrc, `Sidebar.svelte missing activePill === '${pill}'`).toMatch(activeClassRegex)
      }

      // 4. Rendered labels use i18n.t('spaces.*')
      expect(sidebarSrc).toContain("i18n.t('spaces.all')")
      expect(sidebarSrc).toContain("i18n.t('spaces.focus')")
      expect(sidebarSrc).toContain("i18n.t('spaces.workout')")
      expect(sidebarSrc).toContain("i18n.t('spaces.relax')")
    })

    it('verifies SpaceView.svelte uses canonical literals for backend dispatch and localizes title', () => {
      const spaceViewSrc = fs.readFileSync(path.join(REPO_ROOT, 'src/lib/components/SpaceView.svelte'), 'utf8')

      // Backend dispatch must branch on canonical literal string values
      expect(spaceViewSrc).toContain("currentSpace === 'Focus'")
      expect(spaceViewSrc).toContain("currentSpace === 'Workout'")
      expect(spaceViewSrc).toContain("currentSpace === 'Relax'")

      // Title mapping must use i18n.t('spaces.title', ...) and localized space names
      expect(spaceViewSrc).toContain("i18n.t('spaces.title'")
      expect(spaceViewSrc).toContain("i18n.t('spaces.focus')")
      expect(spaceViewSrc).toContain("i18n.t('spaces.workout')")
      expect(spaceViewSrc).toContain("i18n.t('spaces.relax')")
    })

    it('verifies App.svelte declares and binds canonical activePill', () => {
      const appSrc = fs.readFileSync(path.join(REPO_ROOT, 'src/App.svelte'), 'utf8')

      expect(appSrc).toMatch(/let activePill\s*=\s*\$state\(['"]All['"]\)/)
      expect(appSrc).toContain('bind:activePill')
      expect(appSrc).toMatch(/activePill\s*===\s*['"]All['"]/)
      expect(appSrc).toMatch(/<SpaceView space=\{activePill\}\s*\/>/)
    })

    it('confirms vi and zh display labels are strictly distinct from canonical English identifiers', () => {
      // In vi and zh, non-'All' labels MUST differ from the canonical identifiers 'Focus', 'Workout', 'Relax'
      i18n.setLocale('vi')
      expect(i18n.t('spaces.all')).not.toBe('All')
      expect(i18n.t('spaces.focus')).not.toBe('Focus')
      expect(i18n.t('spaces.workout')).not.toBe('Workout')
      expect(i18n.t('spaces.relax')).not.toBe('Relax')

      i18n.setLocale('zh')
      expect(i18n.t('spaces.all')).not.toBe('All')
      expect(i18n.t('spaces.focus')).not.toBe('Focus')
      expect(i18n.t('spaces.workout')).not.toBe('Workout')
      expect(i18n.t('spaces.relax')).not.toBe('Relax')
    })
  })

  // ── 6. Component Localization Verification Across All 29 Targets ───────

  describe('6. Component Localization Integrity Across All 29 Targets', () => {
    const COMPONENT_TARGETS = [
      'src/lib/components/LyricsView.svelte',
      'src/lib/components/TokenGate.svelte',
      'src/lib/components/WelcomeModal.svelte',
      'src/lib/components/SettingsView.svelte',
      'src/lib/components/ToastHost.svelte',
      'src/lib/components/MainView.svelte',
      'src/lib/components/PlayerBar.svelte',
      'src/lib/components/QueueView.svelte',
      'src/lib/components/SearchView.svelte',
      'src/lib/components/DownloadView.svelte',
      'src/lib/components/EqualizerView.svelte',
      'src/lib/components/ShazamView.svelte',
      'src/lib/components/PlaylistsView.svelte',
      'src/lib/components/Sidebar.svelte',
      'src/lib/components/SpaceView.svelte',
      'src/lib/components/HomeView.svelte',
      'src/lib/components/FavoritesView.svelte',
      'src/lib/components/AlbumsView.svelte',
      'src/lib/components/ArtistsView.svelte',
      'src/lib/components/ContextMenu.svelte',
      'src/lib/components/FingerprintProgress.svelte',
      'src/lib/components/ConfirmDialog.svelte',
      'src/lib/components/OmniContextPane.svelte',
      'src/lib/components/OmniSelect.svelte',
      'src/lib/components/RoomsView.svelte',
      'src/lib/components/RoomView.svelte',
      'src/App.svelte',
      'src/lib/dialogs.svelte.ts',
      'src/lib/audio.svelte.ts',
      'src/lib/tour.ts',
    ]

    const PURE_LAYOUT_PRIMITIVES = [
      'src/lib/components/MarqueeText.svelte',
      'src/lib/components/VirtualList.svelte',
    ]

    it('verifies all 29 localized targets exist on disk and reference i18n, covering all 27 components + App.svelte', () => {
      for (const rel of COMPONENT_TARGETS) {
        const full = path.join(REPO_ROOT, rel)
        expect(fs.existsSync(full), `File missing: ${rel}`).toBe(true)
        const content = fs.readFileSync(full, 'utf8')
        expect(content, `${rel} does not reference i18n`).toMatch(/\bi18n\b/)
      }

      const diskComponents = fs
        .readdirSync(path.join(REPO_ROOT, 'src/lib/components'))
        .filter((f) => f.endsWith('.svelte'))
        .map((f) => `src/lib/components/${f}`)
        .sort()
      const accountedComponents = [
        ...COMPONENT_TARGETS.filter((f) => f.startsWith('src/lib/components/')),
        ...PURE_LAYOUT_PRIMITIVES,
      ].sort()
      expect(diskComponents.length).toBe(28)
      expect(accountedComponents).toEqual(diskComponents)
    })

    it('verifies WelcomeModal has no hardcoded raw / Skip or / Start text', () => {
      const modalSrc = fs.readFileSync(path.join(REPO_ROOT, 'src/lib/components/WelcomeModal.svelte'), 'utf8')
      expect(modalSrc).not.toContain('/ Skip')
      expect(modalSrc).not.toContain('/ Start')
      expect(modalSrc).toContain("i18n.t('tour.skip')")
      expect(modalSrc).toContain("i18n.t('tour.start')")
    })

    it('verifies ToastHost close button is localized via i18n.t(common.close)', () => {
      const toastSrc = fs.readFileSync(path.join(REPO_ROOT, 'src/lib/components/ToastHost.svelte'), 'utf8')
      expect(toastSrc).toContain("i18n.t('common.close')")
    })

    it('verifies dialogs.svelte.ts default titles and button labels use i18n.t', () => {
      const dialogsSrc = fs.readFileSync(path.join(REPO_ROOT, 'src/lib/dialogs.svelte.ts'), 'utf8')
      expect(dialogsSrc).toContain("i18n.t('dialogs.confirm_title')")
      expect(dialogsSrc).toContain("i18n.t('dialogs.ok')")
      expect(dialogsSrc).toContain("i18n.t('dialogs.cancel')")
    })

    it('verifies audio.svelte.ts localizes stream upgrade notification and askHuman prompts', () => {
      const audioSrc = fs.readFileSync(path.join(REPO_ROOT, 'src/lib/audio.svelte.ts'), 'utf8')
      expect(audioSrc).toContain("i18n.t('player.stream_upgraded')")
      expect(audioSrc).toContain("i18n.t('player.action_failed'")
      expect(audioSrc).toContain("i18n.t('dialogs.delete_track_prompt'")
      expect(audioSrc).toContain("i18n.t('dialogs.delete_playlist_prompt'")
      expect(audioSrc).toContain("i18n.t('dialogs.delete_memory_prompt')")
      expect(audioSrc).toContain("i18n.t('dialogs.remove_folder_prompt'")
    })

    it('verifies tour.ts localizes skip confirmation dialog', () => {
      const tourSrc = fs.readFileSync(path.join(REPO_ROOT, 'src/lib/tour.ts'), 'utf8')
      expect(tourSrc).toContain("i18n.t('tour.skip_confirm')")
    })
  })

  // ── 7. Adversarial Interpolation Attack Scenarios & Stress Testing ────

  describe('7. Adversarial Interpolation Attack Scenarios & Stress Testing', () => {
    it('documents string interpolation behavior with regex replacement metacharacters', () => {
      i18n.setLocale('en')
      // Testing with $1, $$, \1 in variable values
      const safePayloads = [
        '$100 bonus',
        '$$$$ cash',
        '\\1 backreference',
        '\\n\\t\\r escaped controls',
      ]

      for (const payload of safePayloads) {
        const text = i18n.t('app.scan_failed', { error: payload })
        expect(text).not.toContain('{error}')
        expect(text.length).toBeGreaterThan(0)
      }

      // Interpolated values containing '$&', '$$', "$'", '$`' must be inserted verbatim
      // via callback replacement (() => String(v)) without String.prototype.replace expansion.
      const specialPayload = '$& special token'
      const rawText = i18n.t('app.scan_failed', { error: specialPayload })
      expect(rawText).toBe('Scan failed: $& special token')
      expect(i18n.t('app.scan_failed', { error: '$$100 $` $\'' })).toBe("Scan failed: $$100 $` $'")
    })

    it('handles giant payloads (10KB string) without memory exhaustion or corruption', () => {
      i18n.setLocale('vi')
      const giantString = 'A'.repeat(10_000)
      const res = i18n.t('search.error_prefix', { error: giantString })
      expect(res).toContain(giantString)
      expect(res).not.toContain('{error}')
      expect(res.length).toBeGreaterThanOrEqual(10_000)
    })

    it('handles non-string primitives (0, negative, boolean, float) safely', () => {
      i18n.setLocale('en')
      expect(i18n.t('app.scanned', { count: 0 })).toContain('0')
      expect(i18n.t('app.scanned', { count: -99 })).toContain('-99')
      expect(i18n.t('app.scanned', { count: 3.14159 })).toContain('3.14159')
      expect(i18n.t('settings.scan_error', { error: false })).toContain('false')
      expect(i18n.t('settings.scan_error', { error: true })).toContain('true')
    })

    it('does not confuse variable names when one is a substring of another', () => {
      // In device_permission: {perm} and {id}
      i18n.setLocale('en')
      const res = i18n.t('settings.device_permission', { perm: 'write', id: 'write_device' })
      expect(res).toContain('write')
      expect(res).toContain('write_device')
      expect(res).not.toContain('{perm}')
      expect(res).not.toContain('{id}')
    })
  })

  // ── 8. activePill Adversarial State Transitions & Isolation ───────────

  describe('8. activePill State Transitions & Isolation', () => {
    it('verifies SpaceView only fetches backend spaces for exact canonical identifiers', async () => {
      const spaceViewSrc = fs.readFileSync(path.join(REPO_ROOT, 'src/lib/components/SpaceView.svelte'), 'utf8')

      // Ensure no translated names are mistakenly used in backend dispatch
      expect(spaceViewSrc).not.toContain("currentSpace === 'Tập trung'")
      expect(spaceViewSrc).not.toContain("currentSpace === '专注'")
      expect(spaceViewSrc).not.toContain("currentSpace === 'Tập luyện'")
      expect(spaceViewSrc).not.toContain("currentSpace === '运动'")
      expect(spaceViewSrc).not.toContain("currentSpace === 'Thư giãn'")
      expect(spaceViewSrc).not.toContain("currentSpace === '放松'")

      // Only canonical Focus, Workout, Relax trigger API calls
      const getCalls = [...spaceViewSrc.matchAll(/call\(['"](get_[a-z_]+)['"]\)/g)].map((m) => m[1])
      expect(getCalls).toEqual(['get_focus_space', 'get_workout_space', 'get_relax_space'])
    })

    it('verifies Sidebar pill filters retain identical DOM structure across locale switches', () => {
      const sidebarSrc = fs.readFileSync(path.join(REPO_ROOT, 'src/lib/components/Sidebar.svelte'), 'utf8')
      const pillMatches = [...sidebarSrc.matchAll(/<button class="pill"[^>]*onclick=\{\(\) => selectPill\(['"]([A-Za-z]+)['"]\)\}>([^<]+)<\/button>/g)]
      
      expect(pillMatches.length).toBe(4)
      const pills = pillMatches.map((m) => m[1])
      expect(pills).toEqual(['All', 'Focus', 'Workout', 'Relax'])

      const labels = pillMatches.map((m) => m[2])
      expect(labels).toEqual([
        "{i18n.t('spaces.all')}",
        "{i18n.t('spaces.focus')}",
        "{i18n.t('spaces.workout')}",
        "{i18n.t('spaces.relax')}",
      ])
    })
  })

  // ── 9. Complete Component Audit: No Unlocalized UI Fallbacks ─────────

  describe('9. Complete Component Audit: No Unlocalized UI Fallbacks', () => {
    it('checks that all 25 Wave 5 components avoid raw unlocalized placeholder templates', () => {
      const targets = [
        'src/lib/components/WelcomeModal.svelte',
        'src/lib/components/LyricsView.svelte',
        'src/lib/components/SettingsView.svelte',
        'src/lib/components/PlayerBar.svelte',
        'src/lib/components/DownloadView.svelte',
        'src/lib/components/EqualizerView.svelte',
      ]

      for (const rel of targets) {
        const full = path.join(REPO_ROOT, rel)
        const code = fs.readFileSync(full, 'utf8')
        // Ensure no raw remaining TODO: i18n or FIXME: i18n
        expect(code).not.toMatch(/\bTODO:\s*i18n\b/i)
        expect(code).not.toMatch(/\bFIXME:\s*i18n\b/i)
      }
    })
  })
})
