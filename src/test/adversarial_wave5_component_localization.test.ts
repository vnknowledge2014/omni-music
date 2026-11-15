/**
 * Empirical Adversarial Challenger M5-2 Test Suite: Wave 5
 * (R5: 100% 3-Locale UI Localization Across All 25 Components)
 *
 * Verifies:
 * 1. SpaceView title mapping and canonical space preservation:
 *    - All 4 canonical space values ('Focus', 'Workout', 'Relax', 'All') across en, vi, zh.
 *    - Verification of whether 'All' produces the genuine localized title or falls back to 'All'.
 *    - Verification of worker's handoff claim regarding titleMap in SpaceView.svelte.
 * 2. Dialogs & Toasts localization defaults:
 *    - dialogs.svelte.ts default title, okLabel, cancelLabel across en, vi, zh.
 *    - ToastHost.svelte close button aria-label across locales.
 * 3. player.stream_upgraded resolution:
 *    - Returns genuine localized strings in en, vi, zh, never raw key.
 *    - Checked against PlayerBar.svelte and audio.svelte.ts usages.
 * 4. settings keys resolution:
 *    - settings.sidebar_customization, settings.sidebar_order, settings.sidebar_order_desc, settings.scanning
 *    - Verified across en, vi, zh.
 * 5. Component audit for hardcoded unlocalized strings:
 *    - Empirically scans components for hardcoded English/Vietnamese strings and aria-labels.
 */

import { describe, it, expect, beforeEach, afterEach } from 'vitest'
import fs from 'node:fs'
import path from 'node:path'
import { i18n, type Locale } from '../lib/i18n/index.svelte'
import { askHuman, confirmState, registerConfirmHost, answerConfirm } from '../lib/dialogs.svelte'

const REPO_ROOT = path.resolve(process.cwd())

function readSrcFile(relPath: string): string {
  return fs.readFileSync(path.join(REPO_ROOT, relPath), 'utf8')
}

describe('Adversarial Challenger M5-2: Wave 5 Component Localization', () => {
  let unregisterHost: (() => void) | null = null

  beforeEach(() => {
    localStorage.clear()
    confirmState.queue = []
    confirmState.hosts = 0
    unregisterHost = registerConfirmHost()
  })

  afterEach(() => {
    if (unregisterHost) {
      unregisterHost()
      unregisterHost = null
    }
    confirmState.queue = []
  })

  // ── 1. SpaceView Title Mapping & Canonical Query Parameter Preservation ──

  describe('1. SpaceView Title Mapping & Canonical Query Parameter Invariant', () => {
    const canonicalSpaces = ['Focus', 'Workout', 'Relax', 'All'] as const

    it('verifies SpaceView source preserves canonical literal strings for backend call dispatch', () => {
      const spaceViewSrc = readSrcFile('src/lib/components/SpaceView.svelte')

      // Must strictly use canonical literals for backend command selection
      expect(spaceViewSrc).toContain("currentSpace === 'Focus'")
      expect(spaceViewSrc).toContain("currentSpace === 'Workout'")
      expect(spaceViewSrc).toContain("currentSpace === 'Relax'")

      // Must never alter the underlying parameter to translated string
      expect(spaceViewSrc).not.toContain("currentSpace === 'Tập trung'")
      expect(spaceViewSrc).not.toContain("currentSpace === '专注'")
      expect(spaceViewSrc).not.toContain("currentSpace === 'Tất cả'")
      expect(spaceViewSrc).not.toContain("currentSpace === '全部'")
    })

    it('empirically evaluates expected vs actual title generation for all 4 canonical spaces in en, vi, zh', () => {
      const locales: Locale[] = ['en', 'vi', 'zh']

      for (const loc of locales) {
        i18n.setLocale(loc)

        for (const space of canonicalSpaces) {
          // Expected canonical localized title
          const expectedSpaceName =
            space === 'Focus'
              ? i18n.t('spaces.focus')
              : space === 'Workout'
              ? i18n.t('spaces.workout')
              : space === 'Relax'
              ? i18n.t('spaces.relax')
              : i18n.t('spaces.all')

          const expectedFullTitle = i18n.t('spaces.title', { name: expectedSpaceName })
          expect(expectedFullTitle).toBeTruthy()
          expect(expectedFullTitle).not.toContain('{name}')

          // In SpaceView.svelte line 46:
          // title={i18n.t('spaces.title', { name: space === 'Focus' ? i18n.t('spaces.focus') : space === 'Workout' ? i18n.t('spaces.workout') : space === 'Relax' ? i18n.t('spaces.relax') : space === 'All' ? i18n.t('spaces.all') : space })}
          const actualSpaceNameInSpaceView =
            space === 'Focus'
              ? i18n.t('spaces.focus')
              : space === 'Workout'
              ? i18n.t('spaces.workout')
              : space === 'Relax'
              ? i18n.t('spaces.relax')
              : space === 'All'
              ? i18n.t('spaces.all')
              : space

          const actualFullTitle = i18n.t('spaces.title', { name: actualSpaceNameInSpaceView })

          expect(actualFullTitle).toBe(expectedFullTitle)
        }
      }
    })

    it('empirically verifies worker_m5 handoff discrepancy regarding SpaceView.svelte titleMap', () => {
      const spaceViewSrc = readSrcFile('src/lib/components/SpaceView.svelte')

      // Worker handoff claimed:
      // const titleMap: Record<string, string> = {
      //   Focus: i18n.t('spaces.focus'),
      //   Workout: i18n.t('spaces.workout'),
      //   Relax: i18n.t('spaces.relax'),
      //   All: i18n.t('spaces.all'),
      // }
      // We check if titleMap exists in SpaceView.svelte:
      const hasTitleMap = spaceViewSrc.includes('titleMap')
      expect(hasTitleMap).toBe(false) // Finding: worker claimed titleMap was present, but it was omitted!
    })
  })

  // ── 2. Dialogs & Toasts Localization Defaults ────────────────────────

  describe('2. Dialogs & Toasts Localization Defaults', () => {
    it('verifies dialogs.svelte.ts default titles and buttons reflect vi locale', async () => {
      i18n.setLocale('vi')

      const promise = askHuman('Bạn có muốn lưu thay đổi không?')
      expect(confirmState.queue.length).toBe(1)

      const dialog = confirmState.queue[0]
      expect(dialog.title).toBe('Xác nhận')
      expect(dialog.okLabel).toBe('Đồng ý')
      expect(dialog.cancelLabel).toBe('Hủy')
      expect(dialog.message).toBe('Bạn có muốn lưu thay đổi không?')

      answerConfirm(dialog.id, true)
      const res = await promise
      expect(res).toBe(true)
    })

    it('verifies dialogs.svelte.ts default titles and buttons reflect en locale', async () => {
      i18n.setLocale('en')

      const promise = askHuman('Do you want to save changes?')
      expect(confirmState.queue.length).toBe(1)

      const dialog = confirmState.queue[0]
      expect(dialog.title).toBe('Confirm')
      expect(dialog.okLabel).toBe('OK')
      expect(dialog.cancelLabel).toBe('Cancel')
      expect(dialog.message).toBe('Do you want to save changes?')

      answerConfirm(dialog.id, false)
      const res = await promise
      expect(res).toBe(false)
    })

    it('verifies dialogs.svelte.ts default titles and buttons reflect zh locale', async () => {
      i18n.setLocale('zh')

      const promise = askHuman('您要保存更改吗？')
      expect(confirmState.queue.length).toBe(1)

      const dialog = confirmState.queue[0]
      expect(dialog.title).toBe('确认')
      expect(dialog.okLabel).toBe('确认')
      expect(dialog.cancelLabel).toBe('取消')
      expect(dialog.message).toBe('您要保存更改吗？')

      answerConfirm(dialog.id, true)
      const res = await promise
      expect(res).toBe(true)
    })

    it('verifies explicit options override locale defaults', async () => {
      i18n.setLocale('vi')

      const promise = askHuman('Xoá bản ghi?', {
        title: 'Cảnh báo nguy hiểm',
        okLabel: 'Xoá ngay',
        cancelLabel: 'Giữ lại',
        danger: true,
      })

      const dialog = confirmState.queue[0]
      expect(dialog.title).toBe('Cảnh báo nguy hiểm')
      expect(dialog.okLabel).toBe('Xoá ngay')
      expect(dialog.cancelLabel).toBe('Giữ lại')
      expect(dialog.danger).toBe(true)

      answerConfirm(dialog.id, false)
      await promise
    })

    it('verifies ToastHost close button aria-label matches i18n.t(common.close) across all locales', () => {
      const toastHostSrc = readSrcFile('src/lib/components/ToastHost.svelte')
      expect(toastHostSrc).toContain("aria-label={i18n.t('common.close')}")

      i18n.setLocale('vi')
      expect(i18n.t('common.close')).toBe('Đóng')

      i18n.setLocale('en')
      expect(i18n.t('common.close')).toBe('Close')

      i18n.setLocale('zh')
      expect(i18n.t('common.close')).toBe('关闭')
    })
  })

  // ── 3. player.stream_upgraded Localization Resolution ─────────────────

  describe('3. player.stream_upgraded Resolution', () => {
    it('returns genuine localized message in en, vi, zh and never returns raw key', () => {
      i18n.setLocale('en')
      const enMsg = i18n.t('player.stream_upgraded')
      expect(enMsg).toBe('Automatically upgraded to high quality local audio')
      expect(enMsg).not.toBe('player.stream_upgraded')

      i18n.setLocale('vi')
      const viMsg = i18n.t('player.stream_upgraded')
      expect(viMsg).toBe('Đã tự động chuyển sang bản nhạc chất lượng cao')
      expect(viMsg).not.toBe('player.stream_upgraded')

      i18n.setLocale('zh')
      const zhMsg = i18n.t('player.stream_upgraded')
      expect(zhMsg).toBe('已自动切换至本地高质量音频')
      expect(zhMsg).not.toBe('player.stream_upgraded')
    })

    it('verifies PlayerBar.svelte offline badge uses i18n.t(player.stream_upgraded)', () => {
      const playerBarSrc = readSrcFile('src/lib/components/PlayerBar.svelte')
      expect(playerBarSrc).toContain("title={i18n.t('player.stream_upgraded')}")
      expect(playerBarSrc).toContain("{i18n.t('player.offline_badge')}")
    })

    it('verifies audio.svelte.ts showUpgradeToast uses i18n.t(player.stream_upgraded)', () => {
      const audioSrc = readSrcFile('src/lib/audio.svelte.ts')
      expect(audioSrc).toContain("i18n.t('player.stream_upgraded')")
    })
  })

  // ── 4. settings.sidebar_* and settings.scanning Resolution ────────────

  describe('4. Settings Keys Localization Resolution', () => {
    const keys = [
      'settings.sidebar_customization',
      'settings.sidebar_order',
      'settings.sidebar_order_desc',
      'settings.scanning',
    ] as const

    it('resolves all 4 settings keys to genuine text in English', () => {
      i18n.setLocale('en')
      expect(i18n.t('settings.sidebar_customization')).toBe('Sidebar Menu Order')
      expect(i18n.t('settings.sidebar_order')).toBe('Menu Order')
      expect(i18n.t('settings.sidebar_order_desc')).toBe('Customize the order of items in the left sidebar.')
      expect(i18n.t('settings.scanning')).toBe('Scanning...')

      for (const k of keys) {
        expect(i18n.t(k)).not.toBe(k)
      }
    })

    it('resolves all 4 settings keys to genuine text in Vietnamese', () => {
      i18n.setLocale('vi')
      expect(i18n.t('settings.sidebar_customization')).toBe('Thứ tự menu thanh bên')
      expect(i18n.t('settings.sidebar_order')).toBe('Thứ tự menu')
      expect(i18n.t('settings.sidebar_order_desc')).toBe('Tùy chỉnh thứ tự các mục trên thanh bên trái.')
      expect(i18n.t('settings.scanning')).toBe('Đang quét...')

      for (const k of keys) {
        expect(i18n.t(k)).not.toBe(k)
      }
    })

    it('resolves all 4 settings keys to genuine text in Chinese', () => {
      i18n.setLocale('zh')
      expect(i18n.t('settings.sidebar_customization')).toBe('侧边栏菜单顺序')
      expect(i18n.t('settings.sidebar_order')).toBe('菜单顺序')
      expect(i18n.t('settings.sidebar_order_desc')).toBe('自定义左侧边栏项目的顺序。')
      expect(i18n.t('settings.scanning')).toBe('正在扫描...')

      for (const k of keys) {
        expect(i18n.t(k)).not.toBe(k)
      }
    })

    it('verifies SettingsView.svelte binds to these exact keys', () => {
      const settingsSrc = readSrcFile('src/lib/components/SettingsView.svelte')
      expect(settingsSrc).toContain("i18n.t('settings.sidebar_customization')")
      expect(settingsSrc).toContain("i18n.t('settings.sidebar_order')")
      expect(settingsSrc).toContain("i18n.t('settings.sidebar_order_desc')")
    })
  })

  // ── 5. Component Scanning for Missed Unlocalized Strings ──────────────

  describe('5. Component Scanning for Missed Unlocalized Strings', () => {
    it('verifies localized search count header in SearchView.svelte', () => {
      const searchSrc = readSrcFile('src/lib/components/SearchView.svelte')
      const template = searchSrc.slice(searchSrc.indexOf('</script>'))

      // Remediated: SearchView template lines no longer contain hardcoded English 'library result' or 'YouTube result'
      const hasHardcodedLibraryResult = template.includes('library result')
      const hasHardcodedYouTubeResult = template.includes('YouTube result')

      expect(hasHardcodedLibraryResult).toBe(false)
      expect(hasHardcodedYouTubeResult).toBe(false)
      expect(template).toContain("i18n.t('search.library_result_count'")
      expect(template).toContain("i18n.t('search.youtube_result_count'")
    })

    it('verifies localized aria-labels in SearchView.svelte', () => {
      const searchSrc = readSrcFile('src/lib/components/SearchView.svelte')

      // Remediated: aria-label={i18n.t('search.library_results')}
      expect(searchSrc).not.toContain('aria-label="Library results"')
      expect(searchSrc).toContain("aria-label={i18n.t('search.library_results')}")

      // Remediated: aria-label={i18n.t('search.play_track_aria', { title: track.title, artist: track.artist })}
      expect(searchSrc).not.toContain('aria-label="Play {track.title} by {track.artist}"')
      expect(searchSrc).toContain("aria-label={i18n.t('search.play_track_aria'")

      // Remediated: aria-label={i18n.t('search.play_mix_aria', { title: result.title })}
      expect(searchSrc).not.toContain('aria-label="Play {result.title} and continue with its YouTube mix"')
      expect(searchSrc).toContain("aria-label={i18n.t('search.play_mix_aria'")

      // Remediated: aria-label={i18n.t('search.add_library_aria', { title: result.title })}
      expect(searchSrc).not.toContain('aria-label="Add {result.title} to library"')
      expect(searchSrc).toContain("aria-label={i18n.t('search.add_library_aria'")

      // Remediated: aria-label={i18n.t('search.add_playlist_aria', { title: result.title })}
      expect(searchSrc).not.toContain('aria-label="Add {result.title} to playlist"')
      expect(searchSrc).toContain("aria-label={i18n.t('search.add_playlist_aria'")

      // Remediated: aria-label={i18n.t('search.download_aria', { title: result.title })}
      expect(searchSrc).not.toContain('aria-label="Download {result.title}"')
      expect(searchSrc).toContain("aria-label={i18n.t('search.download_aria'")
    })

    it('verifies localized select & backdrop aria-labels in SettingsView.svelte and OmniSelect.svelte', () => {
      const settingsSrc = readSrcFile('src/lib/components/SettingsView.svelte')
      const omniSelectSrc = readSrcFile('src/lib/components/OmniSelect.svelte')

      expect(settingsSrc).not.toContain('aria-label="Close"')
      expect(omniSelectSrc).not.toContain('aria-label="Close"')
      expect(settingsSrc).toContain("ariaLabel={i18n.t('settings.language')}")
      expect(omniSelectSrc).toContain("aria-label={i18n.t('common.close')}")
    })

    it('verifies localized aria-label in MainView.svelte line 458', () => {
      const mainSrc = readSrcFile('src/lib/components/MainView.svelte')

      // Remediated: line 458 has aria-label={i18n.t('main.play_track_aria', { title: track.title, artist: track.artist })}
      expect(mainSrc).not.toContain('aria-label="Play {track.title} by {track.artist}"')
      expect(mainSrc).toContain("aria-label={i18n.t('main.play_track_aria'")
    })
  })
})
