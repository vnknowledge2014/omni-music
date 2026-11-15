import { test, expect } from '@playwright/test';
import { setupTauriMock } from './utils/mockTauri';

test.describe('Core 4: Utilities', () => {
  test.beforeEach(async ({ page }) => {
    await setupTauriMock(page);
    await page.addInitScript(() => {
      localStorage.setItem('omni_locale', 'en');
      localStorage.setItem('omni_language', 'en');
    });
    await page.goto('/');
  });

  test('Downloader UI interactions and progress reporting', async ({ page }) => {
    // 1. Open Download panel
    await page.click('[data-testid="nav-download"]');
    await expect(page.locator('.download-container')).toBeVisible();

    // 2. Type URL
    const urlInput = page.locator('.download-container input[type="text"]');
    await urlInput.fill('https://youtube.com/watch?v=12345');
    await expect(urlInput).toHaveValue('https://youtube.com/watch?v=12345');

    // 3. Submit
    await page.click('button.download-btn');

    // 4. Assert download progress card and UI indicators appear
    const progressCard = page.locator('.progress-card');
    await expect(progressCard).toBeVisible();
    await expect(page.locator('.progress-pct')).toHaveText('65%');
    await expect(page.locator('.progress-detail')).toContainText('Mock Downloaded Track');
    await expect(page.locator('.progress-bar-fill')).toHaveAttribute('style', /65%/);
  });

  test('Equalizer 10-band slider persistence across route switches', async ({ page }) => {
    // 1. Open EQ panel
    await page.click('[data-testid="nav-eq"]');
    await expect(page.locator('.eq-view')).toBeVisible();

    // 2. Assert all 10 frequency band sliders exist
    const sliders = page.locator('.bands-container input[type="range"]');
    await expect(sliders).toHaveCount(10);

    // 3. Adjust first band (32Hz) and last band (16kHz)
    await sliders.first().fill('6');
    await sliders.first().dispatchEvent('input');

    await sliders.last().fill('-4');
    await sliders.last().dispatchEvent('input');

    // 4. Assert updated values, gain labels, and underlying audio_set_eq_band IPC calls
    await expect(sliders.first()).toHaveValue('6');
    await expect(sliders.last()).toHaveValue('-4');
    await expect(page.locator('.band .gain-value').first()).toHaveText('+6.0 dB');
    await expect(page.locator('.band .gain-value').last()).toHaveText('-4.0 dB');

    const eqCalls = await page.evaluate(() =>
      ((window as any).__mockState.invokedCommands as Array<{ cmd: string; args: any }>).filter(
        (c) => c.cmd === 'audio_set_eq_band',
      ),
    );
    expect(eqCalls.length).toBeGreaterThanOrEqual(2);
    expect(eqCalls).toEqual(
      expect.arrayContaining([
        { cmd: 'audio_set_eq_band', args: { index: 0, gain: 6 } },
        { cmd: 'audio_set_eq_band', args: { index: 9, gain: -4 } },
      ]),
    );

    // 5. Switch route to library
    await page.click('[data-testid="nav-library"]');
    await expect(page.locator('.track-row:not(.track-head)')).toHaveCount(4);

    // 6. Switch back to EQ and verify 10-band slider persistence
    await page.click('[data-testid="nav-eq"]');
    const persistedSliders = page.locator('.bands-container input[type="range"]');
    await expect(persistedSliders).toHaveCount(10);
    await expect(persistedSliders.first()).toHaveValue('6');
    await expect(persistedSliders.last()).toHaveValue('-4');
    await expect(page.locator('.band .gain-value').first()).toHaveText('+6.0 dB');
    await expect(page.locator('.band .gain-value').last()).toHaveText('-4.0 dB');
  });

  test('Broken 404 cover URLs swap cleanly to placeholders across library, rooms, and track picker modals', async ({
    page,
  }) => {
    await page.route('**/broken-cover-*.jpg', (route) =>
      route.fulfill({ status: 404, contentType: 'text/plain', body: 'Not Found' }),
    );
    await page.addInitScript(() => {
      const state = (window as any).__mockState;
      if (state?.tracks?.[0]) {
        state.tracks[0].cover_url = 'http://127.0.0.1:4173/broken-cover-song1.jpg';
      }
      if (state?.tracks?.[1]) {
        state.tracks[1].cover_url =
          'omni://localhost/omni%3A%2F%2Flocalhost%2FUsers%2Fmike%2Fbroken-cover-nested.jpg';
      }
      state.rooms = [
        {
          id: 'broken-cover-room',
          name: 'Broken Artwork Room',
          description: 'Room with 404 cover',
          visibility: 'public',
          has_password: false,
          owner_device_id: 'desktop',
          owner_name: 'Owner',
          cover_url: 'http://127.0.0.1:4173/broken-cover-room.jpg',
          max_members: 0,
          playback_mode: 'sync',
          request_policy: 'open',
          is_pinned: false,
          sync_volume: false,
          repeat_mode: 'off',
          created_at: 1700000000,
          member_count: 1,
          is_playing: false,
          current_track_title: null,
        },
      ];
    });
    await page.reload();

    // 1. Library view: broken cover URLs must fall back cleanly instead of leaving broken <img>
    await page.click('[data-testid="nav-library"]');
    const song1Row = page.locator('.track-row:not(.track-head)', { hasText: 'Song 1' });
    await expect(song1Row.locator('.track-cover-fallback')).toBeVisible();
    await expect(song1Row.locator('img.track-cover-small')).toHaveCount(0);

    const song2Row = page.locator('.track-row:not(.track-head)', { hasText: 'Song 2' });
    await expect(song2Row.locator('.track-cover-fallback')).toBeVisible();
    await expect(song2Row.locator('img.track-cover-small')).toHaveCount(0);

    // 2. Rooms view: room card with 404 cover_url swaps cleanly to `.cover-placeholder`
    await page.click('[data-testid="nav-rooms"]');
    const roomCard = page.locator('.room-card', { hasText: 'Broken Artwork Room' });
    await expect(roomCard).toBeVisible();
    await expect(roomCard.locator('.cover-placeholder')).toBeVisible();
    await expect(roomCard.locator('.card-cover img')).toHaveCount(0);

    // 3. Create a room and open Add-to-Queue modal: local tracks with broken artwork swap to `.picker-cover-placeholder`
    await page.locator('.rooms-view header .btn-primary').click();
    await page.locator('#room-name').fill('Modal Artwork Check');
    await page.locator('.modal-content form button[type="submit"]').click();
    await expect(page.locator('.room-view h1')).toHaveText('Modal Artwork Check');

    await page.locator('.queue-section .section-actions .btn-primary').click();
    await page.getByTestId('room-add-track-search-input').fill('Song');
    const song1PickerRow = page.locator('.track-picker-modal .picker-row', { hasText: 'Song 1' });
    await expect(song1PickerRow).toBeVisible();
    await expect(song1PickerRow.locator('.picker-cover-placeholder')).toBeVisible();
    await expect(song1PickerRow.locator('img.picker-cover')).toHaveCount(0);

    const brokenImgs = await page.evaluate(() =>
      Array.from(document.querySelectorAll('img')).filter(
        (img) => img.complete && img.naturalWidth === 0,
      ).length,
    );
    expect(brokenImgs).toBe(0);
  });
});
