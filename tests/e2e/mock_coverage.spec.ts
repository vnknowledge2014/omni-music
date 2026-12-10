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
    for (const tab of ['nav-library', 'nav-artists', 'nav-playlists', 'nav-eq', 'nav-settings']) {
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

  test('Room v2, Settings, System-1, Pairing, Lyrics, and EQ commands are all mocked', async ({ page }) => {
    const requiredCommands = [
      // Room v2 (11)
      'room_set_repeat',
      'room_queue_add_batch',
      'room_save_as_playlist',
      'room_heartbeat',
      'room_transfer_ownership',
      'room_request_add',
      'room_request_list',
      'room_request_vote',
      'room_request_approve',
      'room_request_reject',
      'room_request_remove',
      // Settings / System-1 / Pairing / Lyrics / EQ
      'get_system_one_status',
      'set_system_one_enabled',
      'clear_api_key',
      'set_lan_access',
      'set_guest_access',
      'get_auth_info',
      'rotate_guest_token',
      'get_server_info',
      'open_web_ui',
      'start_pairing_cmd',
      'list_paired_devices_cmd',
      'revoke_paired_device_cmd',
      'fetch_lyrics',
      'save_track_lyrics',
      'align_lyrics_with_ai',
      'get_cached_track_eq',
      'cache_track_eq',
      'save_eq_preset',
      'delete_eq_preset',
    ];

    const results = await page.evaluate(async (cmds: string[]) => {
      const invoke = (window as any).__TAURI_INTERNALS__.invoke;
      const sysOne = await invoke('get_system_one_status', {});
      const authInfo = await invoke('get_auth_info', {});
      for (const c of cmds) {
        await invoke(c, { roomId: 'r1', trackId: '1', id: '1', name: 'Preset' });
      }
      return {
        unhandled: (window as any).__mockState.unhandledCommands as string[],
        sysOne,
        authInfo,
      };
    }, requiredCommands);

    expect(results.unhandled).toEqual([]);
    expect(results.sysOne).toMatchObject({
      enabled: false,
      installed: true,
      reachable: false,
      url: 'http://127.0.0.1:11434',
      provider: 'auto',
      effective_provider: 'ollama',
      effective_model: 'laya:322m-multilingual-bf16',
    });
    expect(results.authInfo).toEqual({
      permission: 'write',
      is_guest: false,
    });
  });

  test('System-1 Setup Guide dialog opens, switches all 4 provider tabs, and closes cleanly', async ({
    page,
  }) => {
    await page.click('[data-testid="nav-settings"]');
    await expect(page.getByTestId('system-one-config-panel')).toBeVisible({ timeout: 10000 });

    const guideBtn = page.getByTestId('system-one-guide-btn');
    await expect(guideBtn).toBeVisible();
    await guideBtn.click();

    const dialog = page.getByTestId('system-one-guide-dialog');
    await expect(dialog).toBeVisible();

    // 1. Ollama tab default
    await expect(dialog.locator('code').first()).toContainText('laya:322m-multilingual-bf16');

    // 2. Gemini Decision 1 tab
    await page.getByTestId('s1-tab-gemini').click();
    await expect(dialog).toContainText('/v1beta/decisions');
    await expect(dialog).toContainText('gemini-decision-1');

    // 3. Jev / NVIDIA / Open-Source tab
    await page.getByTestId('s1-tab-jev').click();
    await expect(dialog).toContainText('/v1/systemone');

    // 4. Manual @receptron/laya tab
    await page.getByTestId('s1-tab-laya').click();
    await expect(dialog).toContainText('@receptron/laya');

    // Back to Ollama and close via close button
    await page.getByTestId('s1-tab-ollama').click();
    await page.getByTestId('system-one-guide-close').click();
    await expect(dialog).not.toBeVisible();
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
