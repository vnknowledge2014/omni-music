import { test, expect } from '@playwright/test';
import { setupTauriMock } from './utils/mockTauri';

test.describe('Core 3: Queue Context Switching', () => {
  test.beforeEach(async ({ page }) => {
    // Inject Tauri IPC mock before any script runs
    await setupTauriMock(page);
    await page.goto('/');
  });

  test('Scope Switch should overwrite play queue, not append', async ({ page }) => {
    // 1. App should load 4 tracks total (from mock)
    await page.click('[data-testid="nav-library"]');
    await expect(page.locator('.track-row:not(.track-head)')).toHaveCount(4);

    // 2. Click on Playlists tab in Sidebar
    await page.click('[data-testid="nav-playlists"]');
    
    // 3. Open 'Chill Playlist'
    await page.click('text="Chill Playlist"');
    
    // Playlist has 2 tracks (Song 1 and Song 3)
    await expect(page.locator('.track-row:not(.track-head)')).toHaveCount(2);

    // 4. Click play on the first track in the playlist
    await page.locator('.track-row:not(.track-head)').first().click();

    // 5. Open the Queue view
    await page.click('[data-testid="btn-queue"]');

    // The queue should only have the 2 tracks from the playlist
    // Assert queue count
    const queueItems = page.locator('.queue-view .track-row');
    await expect(queueItems).toHaveCount(2);

    // 6. Navigate to Artists tab
    await page.click('[data-testid="nav-artists"]');
    
    // 7. Click on Artist A
    await page.click('text="Artist A"');
    
    // Artist A has 2 tracks (Song 1 and Song 2)
    await expect(page.locator('.track-row:not(.track-head)')).toHaveCount(2);

    // 10. Click play on the first track in this album
    await page.locator('.track-row:not(.track-head)').first().click();

    // 9. Check the Queue again
    await page.click('[data-testid="btn-queue"]');
    
    // The queue should now have 2 tracks (Artist A's tracks), NOT 4 tracks (2 from playlist + 2 from artist)
    await expect(page.locator('.queue-view .track-row')).toHaveCount(2);
    await expect(page.locator('.queue-view .track-row').nth(1)).toContainText('Song 2');
  });
});
