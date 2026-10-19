import { test, expect } from '@playwright/test';
import { setupTauriMock } from './utils/mockTauri';

test.describe('Core 2 & 5: Library, Relational Data & Deduplication', () => {
  test.beforeEach(async ({ page }) => {
    await setupTauriMock(page);
    await page.goto('/');
  });

  test('Multi-artist splitting and rendering', async ({ page }) => {
    // Check if Artist A, B, and C are displayed
    await page.click('[data-testid="nav-artists"]');
    await expect(page.locator('.artist-card')).toHaveCount(3);
    
    // Check Data projection for Artist A
    await page.click('text="Artist A"');
    // Artist A has Song 1 and Song 2
    await expect(page.locator('.track-row:not(.track-head)')).toHaveCount(2);
    await expect(page.locator('.track-row:not(.track-head)').first()).toContainText('Song 1');
    await expect(page.locator('.track-row:not(.track-head)').nth(1)).toContainText('Song 2');
  });

  test('Deduplication prevents rendering identical tracks from different paths', async ({ page }) => {
    // Go back to all tracks
    await page.click('[data-testid="nav-library"]');
    
    // Total tracks should be 4, regardless of whether a duplicated path was added to DB
    // Assuming backend handles the UNIQUE constraint, UI just renders what it gets.
    await expect(page.locator('.track-row:not(.track-head)')).toHaveCount(4);
  });
});
