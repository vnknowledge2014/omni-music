import { test, expect } from '@playwright/test';
import { spawn, type ChildProcess } from 'node:child_process';
import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import { setupTauriMock } from './utils/mockTauri';
import { buildGapRequest } from '../../src/lib/gapClient';

test.describe('PlayerBar Room <-> Personal Source Switcher & Transport Controls', () => {
  test.beforeEach(async ({ page }) => {
    await setupTauriMock(page);
    await page.goto('/');
  });

  test('switches between Room and Personal playback sources on PlayerBar and controls transport from any view', async ({
    page,
    browserName,
  }) => {
    // Source switcher must be hidden when not in a room
    await expect(page.getByTestId('player-source-switcher')).toHaveCount(0);

    // 1. Navigate to Rooms and create a Collaborative Sync Room
    await page.getByTestId('nav-rooms').click();
    await page.locator('.rooms-view header .btn-primary').click();
    await page.locator('#room-name').fill('Café Acoustic Room');
    await page.locator('.modal-content form button[type="submit"]').click();

    // Verify we entered RoomView AND PlayerBar immediately renders the [ Phòng | Cá nhân ] switcher
    await expect(page.locator('.room-view h1')).toHaveText('Café Acoustic Room');
    const switcher = page.getByTestId('player-source-switcher');
    const roomBtn = page.getByTestId('player-source-room');
    const personalBtn = page.getByTestId('player-source-personal');
    const roomBadge = page.getByTestId('player-room-badge');

    await expect(switcher).toBeVisible();
    await expect(roomBtn).toHaveAttribute('aria-pressed', 'true');
    await expect(personalBtn).toHaveAttribute('aria-pressed', 'false');
    await expect(roomBadge).toContainText('Café Acoustic Room');

    // Simulate a second listener joining the café room so personal headphone playback won't pause the shared room
    const roomId = await page.evaluate(() => {
      const rooms = (window as any).__mockState.rooms || [];
      return rooms[0]?.id;
    });
    expect(roomId).toBeTruthy();
    await page.evaluate((rid) => {
      const r = (window as any).__mockState.roomsData[rid];
      r.members['guest-phone-1'] = {
        device_id: 'guest-phone-1',
        device_name: 'Guest iPhone',
        role: 'listener',
        joined_at: Math.floor(Date.now() / 1000),
        last_seen_at: Math.floor(Date.now() / 1000),
      };
      (window as any).__emitMockEvent('room-member-joined', {
        room_id: rid,
        device_id: 'guest-phone-1',
        device_name: 'Guest iPhone',
        role: 'listener',
      });
    }, roomId);

    // 2. Add Song 3 and Song 4 to the Room queue via RoomView modal
    await page.locator('.queue-section .section-actions .btn-primary').click();
    const pickerRows = page.locator('.track-picker-modal .picker-row');
    await expect(pickerRows).toHaveCount(4);
    await pickerRows.nth(2).locator('button').click(); // Song 3
    await pickerRows.nth(3).locator('button').click(); // Song 4
    await page.keyboard.press('Escape');
    await expect(page.locator('.queue-list .queue-item')).toHaveCount(2);

    // 3. Navigate away to Library view — control Room transport directly from the main PlayerBar!
    await page.getByTestId('nav-library').click();
    await expect(page.locator('.track-row:not(.track-head)')).toHaveCount(4);

    // Press Play on main PlayerBar -> starts Room playback of Song 3
    await page.getByTestId('player-play-toggle').click();
    await expect(page.locator('#tour-player-bar .track-title')).toContainText('Song 3');
    await expect(page.locator('#tour-player-bar .track-artist')).toContainText('Artist B');

    // Press Next on main PlayerBar -> skips Room to Song 4
    await page.locator('#tour-player-bar .controls .buttons button').nth(3).click();
    await expect(page.locator('#tour-player-bar .track-title')).toContainText('Song 4');
    await expect(page.locator('#tour-player-bar .track-artist')).toContainText('Artist C');

    // 4. Switch PlayerBar source to Personal (`Cá nhân`) and play Song 1 locally
    await personalBtn.click();
    await expect(personalBtn).toHaveAttribute('aria-pressed', 'true');
    await expect(roomBtn).toHaveAttribute('aria-pressed', 'false');
    await expect(page.getByTestId('player-room-badge')).toHaveCount(0);

    // Click Song 1 in Library
    await page.locator('.track-row:not(.track-head)').first().click();
    await expect(page.locator('#tour-player-bar .track-title')).toContainText('Song 1');
    await expect(page.locator('#tour-player-bar .track-artist')).toContainText('Artist A');

    // Verify room_pause was NOT invoked when playing personal audio in a multi-member café room!
    const roomPausedCount = await page.evaluate(() => {
      return (window as any).__mockState.invokedCommands.filter((c: any) => c.cmd === 'room_pause')
        .length;
    });
    expect(roomPausedCount).toBe(0);

    // QueueView should show the Personal queue (4 library tracks starting from Song 1)
    await page.getByTestId('btn-queue').click();
    await expect(page.locator('.queue-view .track-row.playing')).toContainText('Song 1');

    // 5. Switch PlayerBar source back to Room (`Phòng`) -> restores Song 4 & clickable room badge!
    await roomBtn.click();
    await expect(roomBtn).toHaveAttribute('aria-pressed', 'true');
    await expect(personalBtn).toHaveAttribute('aria-pressed', 'false');
    await expect(page.locator('#tour-player-bar .track-title')).toContainText('Song 4');
    await expect(page.getByTestId('player-room-badge')).toContainText('Café Acoustic Room');

    // Clicking the room badge on PlayerBar navigates right back to RoomView
    await page.getByTestId('player-room-badge').click();
    await expect(page.locator('.room-view h1')).toHaveText('Café Acoustic Room');

    // 6. Switch back to Personal (`Cá nhân`) -> preserved personal Song 1 auto-resumes with Pause icon (`Tạm dừng` / `Pause`)!
    await personalBtn.click();
    await expect(page.locator('#tour-player-bar .track-title')).toContainText('Song 1');
    await expect(page.locator('#tour-player-bar .track-artist')).toContainText('Artist A');
    await expect(page.getByTestId('player-play-toggle')).toHaveAttribute(
      'aria-label',
      /Tạm dừng|Pause|暂停/,
    );

    // Pause Personal explicitly -> Play button shows Play (`Phát` / `Play`), switch to Room and back to Personal -> MUST stay Play (`Phát` / `Play`)!
    await page.getByTestId('player-play-toggle').click();
    await expect(page.getByTestId('player-play-toggle')).toHaveAttribute(
      'aria-label',
      /Phát|Play|播放/,
    );
    await roomBtn.click();
    await expect(page.getByTestId('player-play-toggle')).toHaveAttribute(
      'aria-label',
      /Tắt tiếng|Pause|Tạm dừng|静音/,
    );
    await personalBtn.click();
    await expect(page.getByTestId('player-play-toggle')).toHaveAttribute(
      'aria-label',
      /Phát|Play|播放/,
    );

    // 7. Test Share Room Link (`?room=<id>`) + Unified Local & YouTube search in BOTH Add-to-Queue and Song-Request modals!
    await roomBtn.click();
    await page.getByTestId('player-room-badge').click();
    await expect(page.locator('.room-view h1')).toHaveText('Café Acoustic Room');

    // Grant clipboard permissions on Chromium; spy navigator.clipboard on WebKit (doesn't recognize clipboard-write)
    let copiedLink = '';
    if (browserName === 'chromium') {
      await page.context().grantPermissions(['clipboard-read', 'clipboard-write']);
      await page.getByTestId('room-share-btn').click();
      copiedLink = await page.evaluate(() => navigator.clipboard.readText());
    } else {
      await page.evaluate(() => {
        (window as any).__copiedText = '';
        try {
          Object.defineProperty(navigator, 'clipboard', {
            configurable: true,
            value: {
              writeText: async (txt: string) => {
                (window as any).__copiedText = txt;
              },
              readText: async () => (window as any).__copiedText || '',
            },
          });
        } catch {}
        const origExec = document.execCommand?.bind(document);
        document.execCommand = ((cmd: string) => {
          if (cmd === 'copy') {
            const ta = document.querySelector('textarea') as HTMLTextAreaElement | null;
            if (ta?.value) (window as any).__copiedText = ta.value;
            return true;
          }
          return origExec ? origExec(cmd) : false;
        }) as typeof document.execCommand;
      });
      await page.getByTestId('room-share-btn').click();
      copiedLink = await page.evaluate(() => (window as any).__copiedText || '');
    }
    expect(copiedLink).toContain(`?room=${roomId}`);

    // Unified Local + YouTube search in Add-to-Queue modal
    await page.locator('.queue-section .section-actions .btn-primary').click();
    await expect(page.getByTestId('room-picker-source-both')).toHaveAttribute('aria-pressed', 'true');
    await page.getByTestId('room-add-track-search-input').fill('Acoustic');
    await expect(
      page.locator('.track-picker-modal .picker-row', { hasText: 'YouTube Live: Acoustic' }),
    ).toBeVisible();
    await page
      .locator('.track-picker-modal .picker-row', { hasText: 'YouTube Live: Acoustic' })
      .locator('button')
      .click();
    await page.keyboard.press('Escape');
    await expect(
      page.locator('.queue-list .queue-item', { hasText: 'YouTube Live: Acoustic' }),
    ).toBeVisible();

    // Unified Local + YouTube search in Request-Song modal
    await page.locator('.tabs-bar .tab-btn').nth(1).click();
    await page.locator('.requests-section .section-actions .btn-primary').click();
    await expect(page.getByTestId('room-request-source-both')).toHaveAttribute('aria-pressed', 'true');
    await page.getByTestId('room-request-song-search-input').fill('Bossa');
    await expect(
      page.locator('.track-picker-modal .picker-row', { hasText: 'YouTube Live: Bossa' }),
    ).toBeVisible();
    await page
      .locator('.track-picker-modal .picker-row', { hasText: 'YouTube Live: Bossa' })
      .locator('button')
      .click();
    await expect(
      page.locator('.requests-list .request-item', { hasText: 'YouTube Live: Bossa' }),
    ).toBeVisible();

    // Zero unhandled Tauri IPC commands
    const unhandled = await page.evaluate(() => (window as any).__mockState.unhandledCommands);
    expect(unhandled).toEqual([]);
  });
});

function makeSilentWavBuffer(durationSec = 2, sampleRate = 8000): Buffer {
  const numSamples = durationSec * sampleRate;
  const dataBytes = numSamples * 2; // 16-bit mono PCM
  const buf = Buffer.alloc(44 + dataBytes);
  buf.write('RIFF', 0);
  buf.writeUInt32LE(36 + dataBytes, 4);
  buf.write('WAVE', 8);
  buf.write('fmt ', 12);
  buf.writeUInt32LE(16, 16); // PCM chunk size
  buf.writeUInt16LE(1, 20); // PCM format
  buf.writeUInt16LE(1, 22); // Mono
  buf.writeUInt32LE(sampleRate, 24);
  buf.writeUInt32LE(sampleRate * 2, 28); // Byte rate
  buf.writeUInt16LE(2, 32); // Block align
  buf.writeUInt16LE(16, 34); // Bits per sample
  buf.write('data', 36);
  buf.writeUInt32LE(dataBytes, 40);
  return buf;
}

test.describe('Live Web Host Mode: Multi-Browser Room <-> Personal PlayerBar Verification (:38798)', () => {
  // Always run against an isolated temp daemon on :38798 rather than inheriting
  // `OMNI_PORT=37711` from `run_e2e_tests.sh`, so this suite never collides with
  // or mutates the user's live desktop `library.db`.
  const HOST = '127.0.0.1';
  let port = (process.env.OMNI_PLAYERBAR_TEST_PORT || '').trim();
  let base = port ? `http://${HOST}:${port}` : '';
  let activeToken = (process.env.OMNI_PLAYERBAR_TEST_TOKEN || '').trim();
  let tempDataDir = '';
  let daemonProc: ChildProcess | null = null;

  test.beforeAll(async ({}, testInfo) => {
    testInfo.setTimeout(90_000);
    if (!port) {
      const offset = testInfo.parallelIndex * 2 + (testInfo.project.name === 'webkit' ? 100 : 0);
      port = String(38798 + offset);
    }
    base = `http://${HOST}:${port}`;
    if (activeToken) return;

    const releaseBinPath = path.resolve(process.cwd(), 'src-tauri/target/release/omni_music');
    const debugBinPath = path.resolve(process.cwd(), 'src-tauri/target/debug/omni_music');
    const binPath = fs.existsSync(releaseBinPath) ? releaseBinPath : debugBinPath;
    if (!fs.existsSync(binPath)) return;

    tempDataDir = fs.mkdtempSync(path.join(os.tmpdir(), `omni-e2e-${port}-`));
    const tokenPath = path.join(tempDataDir, 'server_token');
    daemonProc = spawn(binPath, [], {
      env: {
        ...process.env,
        OMNI_PORT: port,
        OMNI_DATA_DIR: tempDataDir,
        OMNI_HEADLESS: '1',
        OMNI_DISABLE_KEYCHAIN: '1',
      },
      stdio: 'ignore',
    });

    for (let i = 0; i < 120; i++) {
      try {
        if (fs.existsSync(tokenPath)) {
          const r = await fetch(`${base}/api/health`, { signal: AbortSignal.timeout(1000) });
          if (r.ok) {
            activeToken = fs.readFileSync(tokenPath, 'utf8').trim();
            if (activeToken) break;
          }
        }
      } catch {
        // retry
      }
      await new Promise((r) => setTimeout(r, 250));
    }
  });

  test.afterAll(async () => {
    if (daemonProc && !daemonProc.killed) {
      daemonProc.kill('SIGTERM');
      await new Promise((r) => setTimeout(r, 400));
      if (!daemonProc.killed) {
        daemonProc.kill('SIGKILL');
      }
    }
    if (tempDataDir && fs.existsSync(tempDataDir)) {
      fs.rmSync(tempDataDir, { recursive: true, force: true });
    }
  });

  test('Owner and Listener browser tabs independently switch Room <-> Personal on PlayerBar over live HTTP/SSE', async ({
    browser,
  }) => {
    test.setTimeout(60_000);
    const TOKEN = activeToken;
    test.skip(!TOKEN, 'Requires isolated OMNI_SERVER_TOKEN & live daemon');

    const health = await fetch(`${base}/api/health`).catch(() => null);
    test.skip(!health?.ok, 'Isolated live daemon not reachable');

    // Seed 2 stream tracks into the isolated SQLite DB via GAP GraphQL so both tabs have real tracks
    for (const [vid, title, artist] of [
      ['liveRoomJz1', 'Live Room Jazz', 'Miles Trio'],
      ['persLoFiTr2', 'Personal Headphone LoFi', 'Chill Hopper'],
    ]) {
      const insertReq = buildGapRequest('insert_stream_track', {
        track: {
          video_id: vid,
          title,
          artist,
          duration: 180,
          thumbnail_url: '',
        },
      });
      const res = await fetch(`${base}/graphql?op=insert_stream_track`, {
        method: 'POST',
        headers: {
          'Content-Type': 'application/json',
          Authorization: `Bearer ${TOKEN}`,
          ...(insertReq.idempotencyKey ? { 'Idempotency-Key': insertReq.idempotencyKey } : {}),
        },
        body: JSON.stringify({
          query: insertReq.query,
          operationName: insertReq.operationName,
          variables: insertReq.variables,
        }),
      });
      expect(res.ok).toBe(true);
      const envelope = await res.json();
      const trackId = insertReq.normalizeResult(envelope?.data?.res);
      const incReq = buildGapRequest('increment_play_count', { trackId });
      await fetch(`${base}/graphql?op=increment_play_count`, {
        method: 'POST',
        headers: {
          'Content-Type': 'application/json',
          Authorization: `Bearer ${TOKEN}`,
          ...(incReq.idempotencyKey ? { 'Idempotency-Key': incReq.idempotencyKey } : {}),
        },
        body: JSON.stringify({
          query: incReq.query,
          operationName: incReq.operationName,
          variables: incReq.variables,
        }),
      });
    }

    const silentWav = makeSilentWavBuffer(3);
    const ownerCtx = await browser.newContext({ viewport: { width: 1280, height: 820 } });
    const listenerCtx = await browser.newContext({ viewport: { width: 1280, height: 820 } });
    for (const ctx of [ownerCtx, listenerCtx]) {
      await ctx.route('**/api/stream*', async (route) => {
        await route.fulfill({
          status: 200,
          contentType: 'audio/wav',
          headers: { 'Accept-Ranges': 'bytes' },
          body: silentWav,
        });
      });
    }
    const ownerPage = await ownerCtx.newPage();
    const listenerPage = await listenerCtx.newPage();
    const roomName = `Live Web Café ${Date.now()}`;

    try {
      const ownerDevId = `e2e-web-owner-${Date.now()}`;
      const listenerDevId = `e2e-web-listener-${Date.now()}`;

      await ownerPage.addInitScript((devId: string) => {
        localStorage.setItem('omni_tour_completed', 'true');
        localStorage.setItem('omni_device_id', devId);
        localStorage.setItem('omni_device_name', 'Bar Counter Mac');
      }, ownerDevId);

      await listenerPage.addInitScript((devId: string) => {
        localStorage.setItem('omni_tour_completed', 'true');
        localStorage.setItem('omni_device_id', devId);
        localStorage.setItem('omni_device_name', 'Guest Headphones');
      }, listenerDevId);

      await ownerPage.goto(`${base}/?token=${encodeURIComponent(TOKEN)}`);
      await listenerPage.goto(`${base}/?token=${encodeURIComponent(TOKEN)}`);
      await expect(ownerPage.locator('.app-shell')).toBeVisible({ timeout: 15_000 });
      await expect(listenerPage.locator('.app-shell')).toBeVisible({ timeout: 15_000 });

      // 1. Owner creates room and adds "Live Room Jazz"
      await ownerPage.getByTestId('nav-rooms').click();
      await ownerPage.locator('.rooms-view header .btn-primary').click();
      await ownerPage.locator('#room-name').fill(roomName);
      await ownerPage.locator('.modal-content form button[type="submit"]').click();
      await expect(ownerPage.locator('.room-view h1')).toHaveText(roomName);

      await ownerPage.locator('.queue-section .section-actions .btn-primary').click();
      await ownerPage
        .locator('.track-picker-modal .picker-row', { hasText: 'Live Room Jazz' })
        .locator('button')
        .click();
      await ownerPage.keyboard.press('Escape');

      // Owner starts room playback directly from main PlayerBar!
      await ownerPage.getByTestId('nav-library').click();
      await ownerPage.getByTestId('player-play-toggle').click();
      await expect(ownerPage.locator('#tour-player-bar .track-title')).toContainText(
        'Live Room Jazz',
      );

      // 2. Listener joins the room from second browser context
      await listenerPage.getByTestId('nav-rooms').click();
      await listenerPage
        .locator('.room-card', { hasText: roomName })
        .locator('.join-btn')
        .click();
      await expect(listenerPage.locator('.room-view h1')).toHaveText(roomName);

      // Listener navigates to Library and verifies PlayerBar shows Room switcher + track
      await listenerPage.getByTestId('nav-library').click();
      await expect(listenerPage.getByTestId('player-source-switcher')).toBeVisible();
      await expect(listenerPage.getByTestId('player-source-room')).toHaveAttribute(
        'aria-pressed',
        'true',
      );
      await expect(listenerPage.locator('#tour-player-bar .track-title')).toContainText(
        'Live Room Jazz',
      );

      // Listener primary play toggle mutes/unmutes local room audio in 1 click without pausing Owner!
      await listenerPage.getByTestId('player-play-toggle').click();
      await expect(listenerPage.locator('#tour-player-bar .muted-badge')).toBeVisible();
      await listenerPage.getByTestId('player-play-toggle').click();
      await expect(listenerPage.locator('#tour-player-bar .muted-badge')).toHaveCount(0);

      // 3. Listener switches to Personal (`Cá nhân`) on PlayerBar and plays "Personal Headphone LoFi"
      await listenerPage.getByTestId('player-source-personal').click();
      await expect(listenerPage.getByTestId('player-source-personal')).toHaveAttribute(
        'aria-pressed',
        'true',
      );
      await listenerPage
        .locator('.track-row:not(.track-head)', { hasText: 'Personal Headphone LoFi' })
        .first()
        .click();
      await expect(listenerPage.locator('#tour-player-bar .track-title')).toContainText(
        'Personal Headphone LoFi',
      );

      // Meanwhile Owner's PlayerBar is STILL playing "Live Room Jazz" in the shared room!
      await expect(ownerPage.locator('#tour-player-bar .track-title')).toContainText(
        'Live Room Jazz',
      );

      // 4. Listener switches right back to Room (`Phòng`) on PlayerBar -> hears "Live Room Jazz" again!
      await listenerPage.getByTestId('player-source-room').click();
      await expect(listenerPage.locator('#tour-player-bar .track-title')).toContainText(
        'Live Room Jazz',
      );
      await expect(listenerPage.getByTestId('player-room-badge')).toContainText(roomName);
    } finally {
      await ownerCtx.close();
      await listenerCtx.close();
    }
  });
});
