import { test, expect } from '@playwright/test';
import { setupTauriMock } from './utils/mockTauri';

/**
 * Guards the test harness itself.
 *
 * The mock used to silently return `null` for any command it did not know, so
 * it drifted out of sync with the real backend (update_os_metadata,
 * analyze_track, download_youtube were all unimplemented) and specs exercised
 * code paths that could never work. This fails the build instead.
 */
test.describe('Harness: Tauri mock coverage', () => {
  test.beforeEach(async ({ page }) => {
    await setupTauriMock(page);
    await page.goto('/');
  });

  test('a real playback session invokes no unmocked commands', async ({ page }) => {
    // Navigating alone is not enough: update_os_metadata, update_os_playback_state
    // and analyze_track only fire once a track is actually playing, which is
    // exactly why those gaps went unnoticed. Drive a real session.
    for (const tab of ['nav-library', 'nav-artists', 'nav-playlists']) {
      const el = page.locator(`[data-testid="${tab}"]`);
      if (await el.count()) {
        await el.click();
        await page.waitForTimeout(200);
      }
    }

    await page.click('[data-testid="nav-library"]');
    const firstTrack = page.locator('.track-row:not(.track-head)').first();
    await expect(firstTrack).toBeVisible();
    await firstTrack.click(); // -> audio_play, update_os_*, analyze_track
    await page.waitForTimeout(600);

    // Exercise the transport controls too.
    for (const sel of ['.btn-play', '[aria-label="Play"]', '[aria-label="Pause"]']) {
      const btn = page.locator(sel).first();
      if (await btn.count()) {
        await btn.click({ trial: false }).catch(() => {});
        await page.waitForTimeout(200);
        break;
      }
    }
    await page.waitForTimeout(400);

    const unhandled = await page.evaluate(
      () => (window as any).__mockState.unhandledCommands as string[],
    );
    expect(unhandled, `mock is missing handlers for: ${unhandled.join(', ')}`).toEqual([]);
  });

  test('delete_track removes the track the app actually asked for', async ({ page }) => {
    // Regression: the mock read args.id while the app sends args.filePath, so
    // it filtered on undefined and removed nothing.
    const before = await page.evaluate(() => (window as any).__mockState.tracks.length);
    await page.evaluate(async () => {
      await (window as any).__TAURI_INTERNALS__.invoke('delete_track', {
        filePath: '/path/1.mp3',
      });
    });
    const after = await page.evaluate(() => (window as any).__mockState.tracks.length);
    expect(after).toBe(before - 1);
  });
});
