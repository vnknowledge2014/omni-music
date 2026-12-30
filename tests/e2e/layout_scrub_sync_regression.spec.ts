import { test, expect, type Page } from '@playwright/test';
import { setupTauriMock } from './utils/mockTauri';

async function setupRoomPlayingSong3(page: Page, roomName = 'Scrub Sync Room') {
  await page.getByTestId('nav-rooms').click();
  await page.locator('.rooms-view header .btn-primary').click();
  await page.locator('#room-name').fill(roomName);
  const submitBtn = page.locator('.modal-content form button[type="submit"]');
  await submitBtn.scrollIntoViewIfNeeded();
  await submitBtn.click({ force: true });
  await expect(page.locator('.room-view h1')).toHaveText(roomName);

  // Add Song 3 to Room queue
  await page.locator('.queue-section .section-actions .btn-primary').click();
  const pickerRows = page.locator('.track-picker-modal .picker-row');
  await expect(pickerRows).toHaveCount(4);
  const pickBtn = pickerRows.nth(2).locator('button');
  await pickBtn.scrollIntoViewIfNeeded();
  await pickBtn.click({ force: true });
  await page.keyboard.press('Escape');
  await expect(page.locator('.queue-list .queue-item')).toHaveCount(1);

  // Start room playback
  await page.getByTestId('player-play-toggle').click();
  await expect(page.locator('#tour-player-bar .track-title')).toContainText('Song 3');
}

test.describe('Sidebar 13-Item Geometry, Portal Backdrops, Dual Scrub Release & Space Guard', () => {
  test.beforeEach(async ({ page }) => {
    await setupTauriMock(page);
    await page.goto('/');
  });

  test('keeps 13 sidebar items, top logo, AI spaces, and bottom toggle cleanly within laptop/desktop viewports', async ({
    page,
  }) => {
    const viewports = [
      { width: 1000, height: 700 },
      { width: 1150, height: 750 },
      { width: 1280, height: 800 },
      { width: 1440, height: 900 },
      { width: 1792, height: 1120 },
    ];

    for (const vp of viewports) {
      await page.setViewportSize(vp);
      const navButtons = page.locator('.sidebar .nav button.nav-link');
      await expect(navButtons).toHaveCount(13);

      // Scroll internal nav container to bottom; pinned logo and bottom footer must NOT drift
      await page.evaluate(() => {
        const nav = document.querySelector('.sidebar .nav') as HTMLElement | null;
        if (nav) nav.scrollTop = nav.scrollHeight;
      });

      const metrics = await page.evaluate(() => {
        const vh = window.innerHeight;
        const sidebar = document.querySelector('.sidebar') as HTMLElement;
        const logo = document.querySelector('.sidebar .logo') as HTMLElement;
        const nav = document.querySelector('.sidebar .nav') as HTMLElement;
        const lib = document.querySelector('.sidebar .library-section') as HTMLElement;
        const pills = Array.from(document.querySelectorAll('.sidebar .pill')) as HTMLElement[];
        const collapseBtn = document.querySelector('.sidebar .collapse-toggle') as HTMLElement;
        const playerBar = document.querySelector('#tour-player-bar') as HTMLElement;

        const sidebarRect = sidebar.getBoundingClientRect();
        const logoRect = logo.getBoundingClientRect();
        const navRect = nav.getBoundingClientRect();
        const libRect = lib.getBoundingClientRect();
        const toggleRect = collapseBtn.getBoundingClientRect();
        const playerRect = playerBar.getBoundingClientRect();
        const navCs = window.getComputedStyle(nav);

        return {
          vh,
          sidebarTop: sidebarRect.top,
          sidebarBottom: sidebarRect.bottom,
          logoTop: logoRect.top,
          logoBottom: logoRect.bottom,
          navTop: navRect.top,
          navBottom: navRect.bottom,
          navOverflowY: navCs.overflowY,
          libTop: libRect.top,
          libBottom: libRect.bottom,
          pillCount: pills.length,
          allPillsInside: pills.every((p) => {
            const r = p.getBoundingClientRect();
            return r.height > 14 && r.top >= libRect.top - 1 && r.bottom <= vh;
          }),
          toggleTop: toggleRect.top,
          toggleBottom: toggleRect.bottom,
          playerTop: playerRect.top,
        };
      });

      expect(metrics.sidebarTop).toBeGreaterThanOrEqual(0);
      expect(metrics.logoTop).toBeGreaterThanOrEqual(0);
      expect(metrics.navTop).toBeGreaterThanOrEqual(metrics.logoBottom - 1);
      expect(['auto', 'scroll']).toContain(metrics.navOverflowY);
      expect(metrics.libTop).toBeGreaterThanOrEqual(metrics.navBottom - 1);
      expect(metrics.pillCount).toBe(4);
      expect(metrics.allPillsInside).toBe(true);
      expect(metrics.toggleTop).toBeGreaterThanOrEqual(metrics.libBottom - 1);
      expect(metrics.toggleBottom).toBeLessThanOrEqual(metrics.playerTop + 1);
      expect(metrics.sidebarBottom).toBeLessThanOrEqual(metrics.playerTop + 1);
    }

    // Narrow < 950px collapses sidebar while keeping AI Spaces cycle control accessible
    await page.setViewportSize({ width: 900, height: 700 });
    await page.evaluate(() => window.dispatchEvent(new Event('resize')));
    const spaceCycle = page.locator('.sidebar .collapsed-space-cycle');
    await expect(spaceCycle).toBeVisible();
    await spaceCycle.click();
    await expect(page.locator('.sidebar .collapsed-space-dot')).toBeVisible();
  });

  test('portals modal and sleep-timer backdrops directly to document.body across full viewport', async ({
    page,
  }) => {
    // Launch directly at compact desktop 1000x700 (context-pane starts collapsed <= 1100px)
    await page.setViewportSize({ width: 1000, height: 700 });
    await page.goto('/');

    // 1. Create Room modal backdrop covers full viewport cleanly without clipping inside .app-main
    await page.getByTestId('nav-rooms').click();
    await page.locator('.rooms-view header .btn-primary').click();
    await expect(page.locator('.modal-backdrop')).toBeVisible();

    await expect
      .poll(async () => {
        const modalBounds = await page.evaluate(() => {
          const backdrop = document.querySelector('.modal-backdrop') as HTMLElement;
          const modal = document.querySelector('.modal-backdrop .modal-content') as HTMLElement;
          const br = backdrop.getBoundingClientRect();
          const mr = modal.getBoundingClientRect();
          return {
            isDirectBodyChild: backdrop.parentElement === document.body,
            vw: window.innerWidth,
            vh: window.innerHeight,
            brTop: Math.round(br.top),
            brLeft: Math.round(br.left),
            brRight: Math.round(br.right),
            brBottom: Math.round(br.bottom),
            mrTop: Math.round(mr.top),
            mrBottom: Math.round(mr.bottom),
          };
        });
        return (
          modalBounds.isDirectBodyChild &&
          modalBounds.brTop <= 1 &&
          modalBounds.brLeft <= 1 &&
          modalBounds.brRight >= modalBounds.vw - 1 &&
          modalBounds.brBottom >= modalBounds.vh - 1 &&
          modalBounds.mrTop >= 0 &&
          modalBounds.mrBottom <= modalBounds.vh
        );
      })
      .toBe(true);

    await page.keyboard.press('Escape');
    await expect(page.locator('.modal-backdrop')).toHaveCount(0);

    // 2. PlayerBar sleep timer backdrop portals cleanly above Sidebar/ContextPane/MainView
    //    and anchors the menu directly above its trigger button (not centered in the viewport).
    await page.setViewportSize({ width: 1280, height: 800 });
    const sleepTrigger = page.locator('#tour-player-bar .btn-sleep button');
    await sleepTrigger.click();
    await expect(page.locator('.sleep-timer-backdrop')).toBeVisible();
    await expect(page.locator('.sleep-timer-menu')).toBeVisible();

    const sleepBounds = await page.evaluate(() => {
      const backdrop = document.querySelector('.sleep-timer-backdrop') as HTMLElement;
      const menu = document.querySelector('.sleep-timer-menu') as HTMLElement;
      const trigger = document.querySelector('#tour-player-bar .btn-sleep button') as HTMLElement;
      const playerBar = document.querySelector('#tour-player-bar') as HTMLElement;
      const br = backdrop.getBoundingClientRect();
      const mr = menu.getBoundingClientRect();
      const tr = trigger.getBoundingClientRect();
      const pr = playerBar.getBoundingClientRect();
      return {
        isDirectBodyChild: backdrop.parentElement === document.body,
        vw: window.innerWidth,
        vh: window.innerHeight,
        br: { top: br.top, left: br.left, right: br.right, bottom: br.bottom },
        mr: { left: mr.left, right: mr.right, bottom: mr.bottom, centerX: mr.left + mr.width / 2 },
        tr: { centerX: tr.left + tr.width / 2 },
        pr: { top: pr.top },
      };
    });

    expect(sleepBounds.isDirectBodyChild).toBe(true);
    expect(sleepBounds.br.top).toBeLessThanOrEqual(1);
    expect(sleepBounds.br.left).toBeLessThanOrEqual(1);
    expect(sleepBounds.br.right).toBeGreaterThanOrEqual(sleepBounds.vw - 1);
    expect(sleepBounds.br.bottom).toBeGreaterThanOrEqual(sleepBounds.vh - 1);
    expect(sleepBounds.mr.left).toBeGreaterThanOrEqual(8);
    expect(sleepBounds.mr.right).toBeLessThanOrEqual(sleepBounds.vw - 8);
    expect(sleepBounds.mr.bottom).toBeLessThanOrEqual(sleepBounds.pr.top + 1);
    expect(Math.abs(sleepBounds.mr.centerX - sleepBounds.tr.centerX)).toBeLessThanOrEqual(40);

    await page.locator('.sleep-timer-backdrop').click({ position: { x: 10, y: 10 } });
    await expect(page.locator('.sleep-timer-backdrop')).toHaveCount(0);

    // 3. Narrow desktop (900x700): Sleep Timer opened from More menu anchors to the right edge above PlayerBar.
    await page.setViewportSize({ width: 900, height: 700 });
    await page.locator('#tour-player-bar .btn-more').click();
    await expect(page.locator('.more-menu')).toBeVisible();
    await page.locator('.more-menu .more-menu-item', { hasText: /Hẹn giờ tắt|Sleep Timer|睡眠定时器/i }).click();
    await expect(page.locator('.sleep-timer-menu')).toBeVisible();

    const narrowSleepBounds = await page.evaluate(() => {
      const menu = document.querySelector('.sleep-timer-menu') as HTMLElement;
      const playerBar = document.querySelector('#tour-player-bar') as HTMLElement;
      const mr = menu.getBoundingClientRect();
      const pr = playerBar.getBoundingClientRect();
      return {
        vw: window.innerWidth,
        mr: { left: mr.left, right: mr.right, bottom: mr.bottom },
        pr: { top: pr.top },
      };
    });

    expect(narrowSleepBounds.mr.right).toBeGreaterThanOrEqual(narrowSleepBounds.vw - 80);
    expect(narrowSleepBounds.mr.right).toBeLessThanOrEqual(narrowSleepBounds.vw - 8);
    expect(narrowSleepBounds.mr.bottom).toBeLessThanOrEqual(narrowSleepBounds.pr.top + 1);

    await page.keyboard.press('Escape');
    await expect(page.locator('.sleep-timer-backdrop')).toHaveCount(0);
  });

  test('never freezes RoomView clock at 0:00 after incomplete scrub release and stays synced with PlayerBar', async ({
    page,
  }) => {
    await page.setViewportSize({ width: 1280, height: 800 });
    await setupRoomPlayingSong3(page);

    const roomTimer = page.locator('.room-view .scrubber-row .time').first();
    const playerTimer = page.locator('#tour-player-bar .scrubber .time').first();

    // Advance clock to 0:12
    await page.evaluate(() => {
      (window as any).__emitMockEvent('room-audio-position', [12, true]);
    });
    await expect(roomTimer).toHaveText('0:12');
    await expect(playerTimer).toHaveText('0:12');

    // Simulate click-without-change / external mouseup outside slider in WebKit/Chromium
    const roomSlider = page.locator('.room-view .scrubber-row input[type="range"]');
    const box = await roomSlider.boundingBox();
    expect(box).not.toBeNull();
    await page.mouse.move(box!.x + box!.width * 0.25, box!.y + box!.height / 2);
    await page.mouse.down();
    // Move completely outside viewport and release without firing input/change
    await page.mouse.move(2, 2);
    await page.mouse.up();
    await page.evaluate(() => window.dispatchEvent(new Event('blur')));

    // Next native position tick MUST update BOTH RoomView and PlayerBar to 0:15 (no freeze at 0:00 or 0:12)
    await page.evaluate(() => {
      (window as any).__emitMockEvent('room-audio-position', [15, true]);
    });
    await expect(roomTimer).toHaveText('0:15');
    await expect(playerTimer).toHaveText('0:15');

    // Same incomplete release guard on PlayerBar main scrubber
    const playerSlider = page.locator('#tour-player-bar .scrubber input[type="range"]');
    const pBox = await playerSlider.boundingBox();
    expect(pBox).not.toBeNull();
    await page.mouse.move(pBox!.x + pBox!.width * 0.25, pBox!.y + pBox!.height / 2);
    await page.mouse.down();
    await page.mouse.move(2, 2);
    await page.mouse.up();

    await page.evaluate(() => {
      (window as any).__emitMockEvent('room-audio-position', [18, true]);
    });
    await expect(roomTimer).toHaveText('0:18');
    await expect(playerTimer).toHaveText('0:18');
  });

  test('does not hijack Space on role="switch" or open dialogs, but toggles playback from neutral focus', async ({
    page,
  }) => {
    await page.setViewportSize({ width: 1280, height: 800 });
    await setupRoomPlayingSong3(page);

    const getPauseCount = () =>
      page.evaluate(
        () => (window as any).__mockState.invokedCommands.filter((c: any) => c.cmd === 'room_pause').length,
      );
    const getPlayCount = () =>
      page.evaluate(
        () => (window as any).__mockState.invokedCommands.filter((c: any) => c.cmd === 'room_play').length,
      );

    expect(await getPlayCount()).toBe(1);
    expect(await getPauseCount()).toBe(0);

    // Focusing an ARIA switch in RoomView + pressing Space must NOT pause playback
    const roomSwitch = page.locator('.room-view [role="switch"]').first();
    await roomSwitch.focus();
    await page.keyboard.press('Space');
    expect(await getPauseCount()).toBe(0);

    // Opening a modal dialog + pressing Space inside dialog must NOT pause playback either
    await page.locator('.room-view .queue-section .section-actions .btn-primary').click();
    const openDialog = page.locator('[role="dialog"], dialog[open], .modal-backdrop .modal-content').first();
    await expect(openDialog).toBeVisible();
    await page.keyboard.press('Space');
    expect(await getPauseCount()).toBe(0);
    await page.keyboard.press('Escape');
    await expect(page.locator('.modal-backdrop')).toHaveCount(0);

    // Focusing neutral heading/body + pressing Space MUST pause room playback
    await page.locator('.room-view h1').click();
    await page.keyboard.press('Space');
    await expect.poll(getPauseCount).toBe(1);
  });
});
