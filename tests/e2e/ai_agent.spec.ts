import { test, expect } from '@playwright/test';
import { setupTauriMock } from './utils/mockTauri';

test.describe('Core 1: Context & AI Memory', () => {
  test.beforeEach(async ({ page }) => {
    await setupTauriMock(page);
    await page.goto('/');
  });

  test('AI should be aware of real-time track deletions', async ({ page }) => {
    // 1. Initial mock library has 4 tracks
    // Navigate to Tracks tab to see all tracks
    await page.click('[data-testid="nav-library"]');
    // Wait for the tracks to load
    await expect(page.locator('.track-row:not(.track-head)')).toHaveCount(4);

    // 2. Open Omni AI panel (it's open by default on desktop, so just verify it's there)
    await expect(page.locator('.context-pane')).toBeVisible();
    
    // 3. Ask AI for total tracks
    await page.fill('textarea[placeholder*="Chat"]', 'Thư viện hiện có bao nhiêu bài hát?');
    await page.keyboard.press('Enter');
    
    // Expect AI to respond with "Thư viện hiện có 4 bài hát."
    await expect(page.locator('.chat-bubble.agent').last()).toContainText('4 bài hát', { timeout: 5000 });

    // 4. Ask AI to delete a track (e.g. Song 1)
    await page.fill('textarea[placeholder*="Chat"]', 'Xoá bài này đi');
    await page.keyboard.press('Enter');

    // 5. Verify backend IPC for deletion was called
    // Since mockTauri intercepts `delete_track`, the mock simulates deletion by removing it from the global map.
    // Ensure AI response acknowledges the deletion.
    await expect(page.locator('.chat-bubble.agent').last()).toContainText('đã xoá', { timeout: 5000 });

    // 6. Verify total tracks dropped to 3
    await page.fill('textarea[placeholder*="Chat"]', 'Bây giờ thư viện còn mấy bài?');
    await page.keyboard.press('Enter');
    await expect(page.locator('.chat-bubble.agent').last()).toContainText('3 bài hát', { timeout: 5000 });
  });
});
