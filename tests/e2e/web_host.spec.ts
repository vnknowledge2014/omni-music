import { test, expect } from '@playwright/test';
import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';

/**
 * Proves the browser host actually works against a RUNNING desktop app:
 * the UI is served by the embedded server, data comes over HTTP, and audio
 * streams from /api/file with range requests.
 *
 * Skipped automatically when the desktop app is not running.
 */
const BASE = 'http://127.0.0.1:37711';
const TOKEN_FILE = path.join(
  os.homedir(),
  'Library/Application Support/com.omnimusic.desktop/server_token',
);

function token(): string | null {
  try {
    return fs.readFileSync(TOKEN_FILE, 'utf8').trim();
  } catch {
    return null;
  }
}

async function appIsRunning(): Promise<boolean> {
  try {
    const r = await fetch(`${BASE}/api/health`);
    return r.ok;
  } catch {
    return false;
  }
}

test.describe('Web host (real desktop app as backend)', () => {
  // The playback snapshot is global server state; parallel workers would
  // overwrite each other's setup.
  test.describe.configure({ mode: 'serial' });

  // A handler that blocks the async runtime never fails its own request — it
  // quietly costs the server one of its four workers, and the damage only
  // surfaces in whatever runs next. A keychain read that never returned took
  // the whole server down this way, and the suite still reported green.
  // Probing health after every test names the culprit instead.
  test.afterEach(async () => {
    const res = await fetch(`${BASE}/api/health`, {
      signal: AbortSignal.timeout(5000),
    }).catch(() => null);
    expect(res?.ok, 'the embedded server stopped responding during this test').toBe(true);
  });

  test.beforeEach(async ({ page }) => {
    test.skip(!(await appIsRunning()), 'Omni Music desktop app is not running');
    test.skip(!token(), 'no server token found');
    // Every browser client is a fresh localStorage, so the first-run tour
    // appears and its overlay swallows clicks. Real behaviour — skip it.
    await page.addInitScript(() => localStorage.setItem('omni_tour_completed', 'true'));
  });

  test('serves the same UI bundle over HTTP', async ({ page }) => {
    const res = await page.goto(`${BASE}/?token=${token()}`);
    expect(res?.status()).toBe(200);
    await expect(page.locator('#app')).toBeAttached();
    // The Svelte app must actually boot, not just return HTML.
    await expect(page.locator('.app-shell')).toBeVisible({ timeout: 15000 });
  });

  test('token from the URL is stored and scrubbed from the address bar', async ({ page }) => {
    await page.goto(`${BASE}/?token=${token()}`);
    await expect(page.locator('.app-shell')).toBeVisible({ timeout: 15000 });
    const stored = await page.evaluate(() => localStorage.getItem('omni_server_token'));
    expect(stored).toBe(token());
    expect(page.url()).not.toContain('token=');
  });

  test('library data arrives over the HTTP API, not Tauri IPC', async ({ page }) => {
    const apiCalls: string[] = [];
    page.on('request', (r) => {
      if (r.url().includes('/api/command/')) apiCalls.push(r.url());
    });

    await page.goto(`${BASE}/?token=${token()}`);
    await expect(page.locator('.app-shell')).toBeVisible({ timeout: 15000 });
    await page.click('[data-testid="nav-library"]');

    // Real tracks from the real library.
    await expect(page.locator('.track-row:not(.track-head)').first()).toBeVisible({
      timeout: 15000,
    });
    const count = await page.locator('.track-row:not(.track-head)').count();
    expect(count).toBeGreaterThan(0);
    expect(apiCalls.some((u) => u.includes('get_tracks'))).toBe(true);
  });

  test('playing a track streams audio from /api/file with a range request', async ({ page }) => {
    const fileRequests: { url: string; status: number; range: string | null }[] = [];
    page.on('response', async (r) => {
      if (r.url().includes('/api/file')) {
        fileRequests.push({
          url: r.url(),
          status: r.status(),
          range: r.headers()['content-range'] ?? null,
        });
      }
    });

    await page.goto(`${BASE}/?token=${token()}`);
    await expect(page.locator('.app-shell')).toBeVisible({ timeout: 15000 });
    await page.click('[data-testid="nav-library"]');
    const first = page.locator('.track-row:not(.track-head)').first();
    await expect(first).toBeVisible({ timeout: 15000 });
    await first.click();

    // The browser host must build a local <audio> element, not ask Rust to play.
    await page.waitForFunction(
      () => {
        const a = document.querySelector('audio') as HTMLAudioElement | null;
        return !!a && !!a.src;
      },
      undefined,
      { timeout: 15000 },
    );

    const src = await page.evaluate(
      () => (document.querySelector('audio') as HTMLAudioElement).src,
    );
    expect(src).toContain('/api/file');

    await expect
      .poll(() => fileRequests.length, { timeout: 15000 })
      .toBeGreaterThan(0);
    // Chromium issues a ranged GET for media; the server must answer 200/206.
    expect(fileRequests.every((r) => r.status === 200 || r.status === 206)).toBe(true);
  });

  test('a bare visit with no token shows the token screen, not an empty library', async ({
    page,
  }) => {
    // Regression: visiting http://127.0.0.1:37711 directly rendered "0 tracks"
    // plus "BackendError: missing or invalid bearer token" — technically true,
    // useless to the user.
    await page.context().clearCookies();
    await page.goto(`${BASE}/`);
    await page.evaluate(() => localStorage.removeItem('omni_server_token'));
    await page.reload();

    await expect(page.getByText('Cần token để kết nối')).toBeVisible({ timeout: 15000 });
    await expect(page.getByPlaceholder('Dán token vào đây')).toBeVisible();
    // The broken half-state must not be showing behind the gate.
    await expect(page.getByText('missing or invalid bearer token')).toHaveCount(0);
  });

  test('pasting a valid token into the gate unlocks the app', async ({ page }) => {
    await page.goto(`${BASE}/`);
    await page.evaluate(() => localStorage.removeItem('omni_server_token'));
    await page.reload();
    await expect(page.getByPlaceholder('Dán token vào đây')).toBeVisible({ timeout: 15000 });

    await page.getByPlaceholder('Dán token vào đây').fill(token()!);
    await page.getByRole('button', { name: 'Kết nối' }).click();

    await expect(page.locator('.app-shell')).toBeVisible({ timeout: 15000 });
    await page.click('[data-testid="nav-library"]');
    await expect(page.locator('.track-row:not(.track-head)').first()).toBeVisible({
      timeout: 15000,
    });
  });

  test('a wrong token is rejected without breaking the app', async ({ page }) => {
    await page.goto(`${BASE}/`);
    await page.evaluate(() => localStorage.removeItem('omni_server_token'));
    await page.reload();
    await page.getByPlaceholder('Dán token vào đây').fill('definitely-not-the-token');
    await page.getByRole('button', { name: 'Kết nối' }).click();
    await expect(page.getByText('Token không đúng. Kiểm tra lại rồi thử tiếp.')).toBeVisible();
    // Nothing stored, so a reload returns to the gate rather than a half-broken app.
    expect(await page.evaluate(() => localStorage.getItem('omni_server_token'))).toBeNull();
  });

  test('desktop-only controls are hidden in the browser', async ({ page }) => {
    // "Quét thư mục thư viện" calls scan_folder, which is deliberately not
    // exposed over HTTP — showing the button guaranteed an error on click.
    await page.goto(`${BASE}/?token=${token()}`);
    await expect(page.locator('.app-shell')).toBeVisible({ timeout: 15000 });
    await page.click('[data-testid="nav-library"]');
    await expect(page.getByRole('button', { name: /Quét thư mục/i })).toHaveCount(0);
    await expect(page.getByText('Shazam', { exact: true })).toHaveCount(0);

    // Per-track actions that write to the library on the host machine. Both
    // commands are desktop-only, so in a browser these buttons could only ever
    // produce a raw "not exposed over HTTP" toast.
    await expect(page.locator('.delete-btn')).toHaveCount(0);
    await expect(page.locator('.fix-btn')).toHaveCount(0);

    // The API key lives in the OS keychain; the browser cannot read or write
    // it, and the field used to claim no key was stored even when one was.
    await page.click('[data-testid="nav-settings"]');
    // Prove we actually reached Settings, so the assertion below is not vacuous.
    await expect(page.getByText(/Khoá API|API key/i).first()).toBeVisible({ timeout: 10000 });
    await expect(page.locator('.api-key-row')).toHaveCount(0);
  });

  test('mirrors playback started on another device (Spotify-Connect style)', async ({
    page,
  }) => {
    await page.goto(`${BASE}/?token=${token()}`);
    await expect(page.locator('.app-shell')).toBeVisible({ timeout: 15000 });

    // A different device announces that it is playing.
    await page.evaluate(
      async ({ base, tok }) => {
        await fetch(`${base}/api/command/publish_playback_state`, {
          method: 'POST',
          headers: { 'Content-Type': 'application/json', Authorization: `Bearer ${tok}` },
          body: JSON.stringify({
            snapshot: {
              device_id: 'desktop-e2e',
              device_name: 'Ứng dụng máy tính',
              track: { id: 'e2e-1', title: 'Bài kiểm thử', artist: 'Nghệ sĩ', duration: '3:30' },
              position_seconds: 12,
              duration_seconds: 210,
              is_playing: true,
              volume: 80,
              shuffle: false,
              repeat_mode: 'none',
            },
          }),
        });
      },
      { base: BASE, tok: token() },
    );

    // The browser must adopt that track and show which device owns playback.
    await expect(page.locator('.device-badge')).toBeVisible({ timeout: 15000 });
    await expect(page.locator('.track-info').first()).toContainText('Bài kiểm thử');
    await expect(page.locator('.device-badge')).toContainText('Ứng dụng máy tính');

    // Mirroring must not start a second audio stream on this device.
    const playing = await page.evaluate(() => {
      const a = document.querySelector('audio') as HTMLAudioElement | null;
      return a ? !a.paused : false;
    });
    expect(playing).toBe(false);
  });

  test('a paused remote device does not block local playback', async ({ page }) => {
    // Establish a known baseline first: the previous test may have left a
    // *playing* snapshot on the server.
    await page.goto(`${BASE}/?token=${token()}`);
    await expect(page.locator('.app-shell')).toBeVisible({ timeout: 15000 });

    await page.evaluate(
      async ({ base, tok }) => {
        await fetch(`${base}/api/command/publish_playback_state`, {
          method: 'POST',
          headers: { 'Content-Type': 'application/json', Authorization: `Bearer ${tok}` },
          body: JSON.stringify({
            snapshot: {
              device_id: 'desktop-e2e',
              device_name: 'Ứng dụng máy tính',
              track: { id: 'e2e-2', title: 'Đã tạm dừng' },
              is_playing: false,
              position_seconds: 0,
              duration_seconds: 100,
              volume: 80,
              shuffle: false,
              repeat_mode: 'none',
            },
          }),
        });
      },
      { base: BASE, tok: token() },
    );
    await page.waitForTimeout(700);

    // No mirror badge: a paused device must not own the session.
    await expect(page.locator('.device-badge')).toHaveCount(0);
  });

  test('a cover mirrored from the desktop actually loads in the browser', async ({ page }) => {
    await page.goto(`${BASE}/?token=${token()}`);
    await expect(page.locator('.app-shell')).toBeVisible({ timeout: 15000 });

    // Borrow a real cover path from the library.
    const cover: string = await page.evaluate(
      async ({ base, tok }) => {
        const r = await fetch(`${base}/api/command/get_tracks`, {
          method: 'POST',
          headers: { 'Content-Type': 'application/json', Authorization: `Bearer ${tok}` },
          body: '{}',
        });
        const rows = await r.json();
        return (rows[0]?.cover_url ?? '').replace('asset://localhost', '');
      },
      { base: BASE, tok: token() },
    );
    expect(cover, 'library has no cover to test with').not.toBe('');

    // Publish it exactly as the desktop used to: wrapped in its own `omni://`
    // protocol, which no browser can load. The receiving client must reduce it
    // back to the path and re-resolve it for this host.
    await page.evaluate(
      async ({ base, tok, cover }) => {
        await fetch(`${base}/api/command/publish_playback_state`, {
          method: 'POST',
          headers: { 'Content-Type': 'application/json', Authorization: `Bearer ${tok}` },
          body: JSON.stringify({
            snapshot: {
              device_id: 'desktop-e2e',
              device_name: 'Ứng dụng máy tính',
              track: {
                id: 'e2e-cover',
                title: 'Bài có ảnh bìa',
                artist: 'Nghệ sĩ',
                cover: 'omni://localhost' + encodeURIComponent(cover),
              },
              position_seconds: 5,
              duration_seconds: 200,
              is_playing: true,
              volume: 80,
              shuffle: false,
              repeat_mode: 'none',
            },
          }),
        });
      },
      { base: BASE, tok: token(), cover },
    );

    await expect(page.locator('.device-badge')).toBeVisible({ timeout: 15000 });

    // Not just a plausible src — the image has to decode.
    await expect
      .poll(
        async () =>
          page.evaluate(() => {
            const img = document.querySelector('.player-bar img') as HTMLImageElement | null;
            return img ? { src: img.src, w: img.naturalWidth } : null;
          }),
        { timeout: 10000 },
      )
      .toMatchObject({ w: expect.any(Number) });

    const img = await page.evaluate(() => {
      const el = document.querySelector('.player-bar img') as HTMLImageElement | null;
      return el ? { src: el.src, w: el.naturalWidth } : null;
    });
    expect(img?.src, 'the desktop protocol leaked into the browser').not.toContain('omni://');
    expect(img?.w, 'the cover did not decode — broken image').toBeGreaterThan(0);
  });

  test('taking playback over does not flicker back into mirroring', async ({ page }) => {
    await page.goto(`${BASE}/?token=${token()}`);
    await expect(page.locator('.app-shell')).toBeVisible({ timeout: 15000 });

    // A REAL track, with a file_path. A stub without one makes the takeover
    // path exit early and the test passes for the wrong reason.
    const publish = (isPlaying: boolean) =>
      page.evaluate(
        async ({ base, tok, isPlaying }) => {
          const r = await fetch(`${base}/api/command/get_tracks`, {
            method: 'POST',
            headers: { 'Content-Type': 'application/json', Authorization: `Bearer ${tok}` },
            body: '{}',
          });
          const track = (await r.json())[0];
          await fetch(`${base}/api/command/publish_playback_state`, {
            method: 'POST',
            headers: { 'Content-Type': 'application/json', Authorization: `Bearer ${tok}` },
            body: JSON.stringify({
              snapshot: {
                device_id: 'desktop-e2e',
                device_name: 'Ứng dụng máy tính',
                track,
                position_seconds: 20,
                duration_seconds: 200,
                is_playing: isPlaying,
                volume: 80,
                shuffle: false,
                repeat_mode: 'none',
              },
            }),
          });
        },
        { base: BASE, tok: token(), isPlaying },
      );

    await publish(true);
    await expect(page.locator('.device-badge')).toBeVisible({ timeout: 15000 });

    // `click()` waits for the element to stop moving, and the track title next
    // to it is a marquee that never stops — dispatch the event instead.
    await page.locator('.device-badge').dispatchEvent('click');
    await expect(page.locator('.device-badge')).toHaveCount(0);

    // Taking over must actually claim the session, not just hide the badge.
    await expect
      .poll(
        () =>
          page.evaluate(
            async ({ base, tok }) => {
              const r = await fetch(`${base}/api/command/get_playback_state`, {
                method: 'POST',
                headers: { 'Content-Type': 'application/json', Authorization: `Bearer ${tok}` },
                body: '{}',
              });
              const s = await r.json();
              return s?.device_id === localStorage.getItem('omni_device_id');
            },
            { base: BASE, tok: token() },
          ),
        { timeout: 8000, message: 'this device never claimed the session' },
      )
      .toBe(true);

    // The bug: a snapshot the other device had already sent — it has not heard
    // the transfer yet — dragged this device straight back into mirroring, so
    // the badge and the play button flickered once per second.
    await publish(true);
    await page.waitForTimeout(1200);
    await expect(
      page.locator('.device-badge'),
      'an in-flight snapshot pulled playback back to the other device',
    ).toHaveCount(0);

    // And once the other device has relinquished, it stays relinquished even
    // after the grace window closes.
    await publish(false);
    await page.waitForTimeout(3200);
    await expect(page.locator('.device-badge')).toHaveCount(0);
  });

  test('covers survive a saved session from an earlier run', async ({ page }) => {
    await page.goto(`${BASE}/?token=${token()}`);
    await expect(page.locator('.app-shell')).toBeVisible({ timeout: 15000 });

    // Release the session first: an earlier test may have left a *playing*
    // snapshot, and mirroring it would replace the restored track before this
    // test can look at it.
    await page.evaluate(
      async ({ base, tok }) => {
        await fetch(`${base}/api/command/publish_playback_state`, {
          method: 'POST',
          headers: { 'Content-Type': 'application/json', Authorization: `Bearer ${tok}` },
          body: JSON.stringify({
            snapshot: {
              device_id: 'idle-e2e',
              device_name: 'Idle',
              track: null,
              is_playing: false,
              position_seconds: 0,
              duration_seconds: 0,
              volume: 80,
              shuffle: false,
              repeat_mode: 'none',
            },
          }),
        });
      },
      { base: BASE, tok: token() },
    );

    // Seed exactly what an earlier run left behind: tracks whose cover was
    // saved as a fully-resolved URL carrying that run's bearer token, and no
    // raw path to fall back on. Every track the user had *played* was stored
    // this way, which is why played covers came back broken and untouched
    // ones did not.
    const seeded = await page.evaluate(
      async ({ base, tok }) => {
        const r = await fetch(`${base}/api/command/get_tracks`, {
          method: 'POST',
          headers: { 'Content-Type': 'application/json', Authorization: `Bearer ${tok}` },
          body: '{}',
        });
        const rows = await r.json();
        const stale = (t: { cover_url?: string }) => ({
          ...t,
          cover: `${base}/api/file?path=${encodeURIComponent(
            (t.cover_url ?? '').replace('asset://localhost', ''),
          )}&token=TOKEN-FROM-A-PREVIOUS-RUN`,
        });
        const tracks = rows.slice(0, 3).map(stale);
        localStorage.setItem(
          'omni_player_state',
          JSON.stringify({
            currentTrack: tracks[0],
            baseQueue: tracks,
            unplayed: tracks,
            playbackHistory: tracks,
            volume: 80,
            duration: 200,
            currentTime: 10,
            eqBands: [0, 0, 0, 0, 0, 0, 0, 0, 0, 0],
          }),
        );
        return tracks.length;
      },
      { base: BASE, tok: token() },
    );
    expect(seeded).toBeGreaterThan(0);

    await page.reload();
    await expect(page.locator('.app-shell')).toBeVisible({ timeout: 15000 });
    await expect(page.locator('.player-bar img')).toBeVisible({ timeout: 15000 });

    // Give the covers a chance to decode before judging them: an image still
    // in flight also reports naturalWidth 0.
    await expect
      .poll(
        () =>
          page.evaluate(() =>
            Array.from(document.images)
              .filter((i) => i.src && i.src.includes('/api/file'))
              .every((i) => i.complete && i.naturalWidth > 0),
          ),
        { timeout: 10000, message: 'a restored cover never decoded' },
      )
      .toBe(true);

    const stale = await page.evaluate(() =>
      Array.from(document.images)
        .map((i) => i.src)
        .filter((s) => s.includes('TOKEN-FROM-A-PREVIOUS-RUN')),
    );
    expect(stale, 'a cover URL from the previous run was reused verbatim').toEqual([]);
  });

  test('a mirroring device follows the active device to the same next track', async ({ page }) => {
    await page.goto(`${BASE}/?token=${token()}`);
    await expect(page.locator('.app-shell')).toBeVisible({ timeout: 15000 });

    const tracks: Array<{ id: string; title: string }> = await page.evaluate(
      async ({ base, tok }) => {
        const r = await fetch(`${base}/api/command/get_tracks`, {
          method: 'POST',
          headers: { 'Content-Type': 'application/json', Authorization: `Bearer ${tok}` },
          body: '{}',
        });
        return r.json();
      },
      { base: BASE, tok: token() },
    );
    expect(tracks.length).toBeGreaterThan(2);

    const publish = (track: unknown) =>
      page.evaluate(
        async ({ base, tok, track }) => {
          await fetch(`${base}/api/command/publish_playback_state`, {
            method: 'POST',
            headers: { 'Content-Type': 'application/json', Authorization: `Bearer ${tok}` },
            body: JSON.stringify({
              snapshot: {
                device_id: 'active-e2e',
                device_name: 'Ứng dụng máy tính',
                track,
                position_seconds: 0,
                duration_seconds: 200,
                is_playing: true,
                volume: 80,
                shuffle: false,
                repeat_mode: 'none',
              },
            }),
          });
        },
        { base: BASE, tok: token(), track },
      );

    // Give this device a queue of its own, so it *could* pick its own next
    // track. Without that, the test cannot tell "followed" from "had nothing".
    await page.click('[data-testid="nav-library"]');
    await expect(page.locator('[data-track-id], .track-row').first()).toBeVisible({
      timeout: 15000,
    });

    // The active device is playing the FIRST track.
    await publish(tracks[0]);
    await expect(page.locator('.device-badge')).toBeVisible({ timeout: 15000 });
    await expect(page.locator('.track-info').first()).toContainText(tracks[0].title);

    // Its track ends and it advances to the LAST track — deliberately not the
    // one this device's own queue would have chosen next.
    const advancedTo = tracks[tracks.length - 1];
    await publish(advancedTo);

    // The bug: the native engine's `audio-ended` reached every browser, so this
    // device advanced its *own* queue instead of following, and the two ended
    // up on different songs.
    await expect(page.locator('.track-info').first()).toContainText(advancedTo.title, {
      timeout: 10000,
    });
    await expect(page.locator('.track-info').first()).not.toContainText(tracks[1].title);

    // And it must still not be making sound of its own.
    const audible = await page.evaluate(() => {
      const a = document.querySelector('audio') as HTMLAudioElement | null;
      return a ? !a.paused : false;
    });
    expect(audible, 'a mirroring device started its own audio').toBe(false);
  });

  test('taking over inherits the other device\'s queue, not this one\'s', async ({ page }) => {
    await page.goto(`${BASE}/?token=${token()}`);
    await expect(page.locator('.app-shell')).toBeVisible({ timeout: 15000 });

    const tracks: Array<{ id: string; title: string }> = await page.evaluate(
      async ({ base, tok }) => {
        const r = await fetch(`${base}/api/command/get_tracks`, {
          method: 'POST',
          headers: { 'Content-Type': 'application/json', Authorization: `Bearer ${tok}` },
          body: '{}',
        });
        return r.json();
      },
      { base: BASE, tok: token() },
    );
    expect(tracks.length).toBeGreaterThan(3);

    // The other device is playing track 0 and has tracks 2 and 3 queued —
    // deliberately skipping track 1, which is what a local queue would offer.
    const queued = [tracks[2], tracks[3]];
    await page.evaluate(
      async ({ base, tok, track, queue }) => {
        await fetch(`${base}/api/command/publish_playback_state`, {
          method: 'POST',
          headers: { 'Content-Type': 'application/json', Authorization: `Bearer ${tok}` },
          body: JSON.stringify({
            snapshot: {
              device_id: 'active-e2e',
              device_name: 'Ứng dụng máy tính',
              track,
              queue,
              position_seconds: 5,
              duration_seconds: 200,
              is_playing: true,
              volume: 80,
              shuffle: false,
              repeat_mode: 'none',
            },
          }),
        });
      },
      { base: BASE, tok: token(), track: tracks[0], queue: queued },
    );

    await expect(page.locator('.device-badge')).toBeVisible({ timeout: 15000 });
    await page.locator('.device-badge').dispatchEvent('click');
    await expect(page.locator('.device-badge')).toHaveCount(0);

    // Skip to the next track, through the same remote-control path a phone
    // would use. Whatever plays next must come from the handed-over queue.
    await page.evaluate(
      async ({ base, tok }) => {
        await fetch(`${base}/api/command/send_remote_command`, {
          method: 'POST',
          headers: { 'Content-Type': 'application/json', Authorization: `Bearer ${tok}` },
          body: JSON.stringify({ command: 'next', value: null, fromDeviceId: 'some-phone' }),
        });
      },
      { base: BASE, tok: token() },
    );

    const dbg = await page.evaluate(
      async ({ base, tok }) => {
        const r = await fetch(`${base}/api/command/get_playback_state`, {
          method: 'POST',
          headers: { 'Content-Type': 'application/json', Authorization: `Bearer ${tok}` },
          body: '{}',
        });
        const s = await r.json();
        return {
          owner: s?.device_id,
          self: localStorage.getItem('omni_device_id'),
          title: s?.track?.title,
          queueLen: (s?.queue ?? []).length,
          queueTitles: (s?.queue ?? []).map((t: any) => t.title),
          playing: s?.is_playing,
        };
      },
      { base: BASE, tok: token() },
    );
    console.log('DBG ' + JSON.stringify(dbg));
    expect(dbg.title).toBe(queued[0].title);
  });

  test('the API rejects a browser without the token', async ({ page }) => {
    await page.goto(`${BASE}/`);
    const status = await page.evaluate(async (base) => {
      const r = await fetch(`${base}/api/command/get_tracks`, {
        method: 'POST',
        headers: { 'Content-Type': 'application/json' },
        body: '{}',
      });
      return r.status;
    }, BASE);
    expect(status).toBe(401);
  });
});
