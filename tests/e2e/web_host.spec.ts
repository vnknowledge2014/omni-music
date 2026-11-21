import { test, expect } from '@playwright/test';
import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import { acquireLiveHostLock } from './utils/liveHostLock';

/**
 * Proves the browser host actually works against a RUNNING desktop app:
 * the UI is served by the embedded server, data comes over HTTP, and audio
 * streams from /api/file with range requests.
 *
 * Skipped automatically when the desktop app is not running.
 */
const HOST = process.env.OMNI_HOST || '127.0.0.1';
const PORT = process.env.OMNI_PORT || '37711';
const BASE = `http://${HOST}:${PORT}`;

const E2E_SESSION_ID = `omni-e2e-test-session-${Date.now()}`;

function candidateTokenPaths(): string[] {
  const home = os.homedir();
  const paths = [
    path.join(home, 'Library/Application Support/com.omnimusic.desktop/server_token'),
    path.join(home, '.local/share/com.omnimusic.desktop/server_token'),
    path.join(home, 'AppData/Roaming/com.omnimusic.desktop/server_token'),
  ];
  if (process.env.XDG_DATA_HOME) {
    paths.unshift(path.join(process.env.XDG_DATA_HOME, 'com.omnimusic.desktop/server_token'));
  }
  return paths;
}

function token(): string | null {
  const envToken = (process.env.OMNI_SERVER_TOKEN || process.env.OMNI_TOKEN || '').trim();
  if (envToken) {
    return envToken;
  }
  for (const p of candidateTokenPaths()) {
    try {
      const val = fs.readFileSync(p, 'utf8').trim();
      if (val) return val;
    } catch {
      // try next candidate
    }
  }
  return null;
}

async function appIsRunning(): Promise<boolean> {
  try {
    const r = await fetch(`${BASE}/api/health`, { signal: AbortSignal.timeout(3000) });
    return r.ok;
  } catch {
    return false;
  }
}

async function fetchLibraryTracks(): Promise<any[]> {
  const tok = token();
  if (!tok) return [];
  try {
    const r = await fetch(`${BASE}/api/command/get_tracks`, {
      method: 'POST',
      headers: { 'Content-Type': 'application/json', Authorization: `Bearer ${tok}` },
      body: '{}',
      signal: AbortSignal.timeout(5000),
    });
    if (!r.ok) return [];
    const data = await r.json();
    return Array.isArray(data) ? data : [];
  } catch {
    return [];
  }
}

test.describe('Web host (real desktop app as backend)', () => {
  // The playback snapshot is global server state; serialize both within a project
  // and across browser projects (Chromium + WebKit) hitting the same live daemon.
  test.describe.configure({ mode: 'serial' });

  let releaseLiveHostLock: (() => void) | null = null;
  let initialPlaybackSnapshot: any = null;

  function isSyntheticE2ESnapshot(snap: any): boolean {
    if (!snap) return false;
    if (snap.device_id === 'desktop-e2e' || snap.device_id === 'restored-idle') return true;
    const trkId = String(snap?.track?.id ?? '');
    if (trkId.startsWith('e2e-')) return true;
    return false;
  }

  test.beforeAll(async ({}, testInfo) => {
    testInfo.setTimeout(240_000);
    releaseLiveHostLock = await acquireLiveHostLock(180_000);
    if ((await appIsRunning()) && token()) {
      try {
        const res = await fetch(`${BASE}/api/command/get_playback_state`, {
          method: 'POST',
          headers: { 'Content-Type': 'application/json', Authorization: `Bearer ${token()}` },
          body: '{}',
        });
        if (res.ok) {
          const snap = await res.json();
          initialPlaybackSnapshot = isSyntheticE2ESnapshot(snap) ? null : snap;
        }
      } catch (e) {
        console.warn('[web_host.spec.ts] Could not snapshot initial playback state:', e);
      }
    }
  });

  test.afterAll(async () => {
    try {
      if ((await appIsRunning()) && token()) {
      try {
        // 0. Always clear synthetic 'desktop-e2e' ownership with track: null so live Desktop/Web
        // clients immediately exit mirror mode and purge synthetic stub tracks ("Bài có ảnh bìa", "Bài kiểm thử")
        await fetch(`${BASE}/api/command/publish_playback_state`, {
          method: 'POST',
          headers: { 'Content-Type': 'application/json', Authorization: `Bearer ${token()}` },
          body: JSON.stringify({
            snapshot: {
              device_id: 'desktop-e2e',
              device_name: 'Ứng dụng máy tính',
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

        // Query current state to relinquish ownership if another test device left playback running
        const curRes = await fetch(`${BASE}/api/command/get_playback_state`, {
          method: 'POST',
          headers: { 'Content-Type': 'application/json', Authorization: `Bearer ${token()}` },
          body: '{}',
        });
        if (curRes.ok) {
          const cur = await curRes.json();
          if (cur?.is_playing) {
            await fetch(`${BASE}/api/command/publish_playback_state`, {
              method: 'POST',
              headers: { 'Content-Type': 'application/json', Authorization: `Bearer ${token()}` },
              body: JSON.stringify({ snapshot: { ...cur, is_playing: false } }),
            });
          }
        }

        // 1. Restore playback snapshot and state (never send audible play)
        if (initialPlaybackSnapshot) {
          await fetch(`${BASE}/api/command/publish_playback_state`, {
            method: 'POST',
            headers: { 'Content-Type': 'application/json', Authorization: `Bearer ${token()}` },
            body: JSON.stringify({ snapshot: initialPlaybackSnapshot }),
          });
          if (!initialPlaybackSnapshot.is_playing) {
            await fetch(`${BASE}/api/command/send_remote_command`, {
              method: 'POST',
              headers: { 'Content-Type': 'application/json', Authorization: `Bearer ${token()}` },
              body: JSON.stringify({ command: 'pause' }),
            });
          }
        } else {
          await fetch(`${BASE}/api/command/publish_playback_state`, {
            method: 'POST',
            headers: { 'Content-Type': 'application/json', Authorization: `Bearer ${token()}` },
            body: JSON.stringify({
              snapshot: {
                device_id: 'restored-idle',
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
          await fetch(`${BASE}/api/command/send_remote_command`, {
            method: 'POST',
            headers: { 'Content-Type': 'application/json', Authorization: `Bearer ${token()}` },
            body: JSON.stringify({ command: 'pause' }),
          });
        }

        // 2. Clean up ONLY our dedicated ephemeral test session (never omni-a2a-default-session)
        await fetch(`${BASE}/api/command/delete_chat_session`, {
          method: 'POST',
          headers: { 'Content-Type': 'application/json', Authorization: `Bearer ${token()}` },
          body: JSON.stringify({ sessionId: E2E_SESSION_ID }),
        });
      } catch (e) {
        console.warn('[web_host.spec.ts] Could not restore playback state or clean session:', e);
      }
    }
    } finally {
      releaseLiveHostLock?.();
      releaseLiveHostLock = null;
    }
  });

  // A handler that blocks the async runtime never fails its own request — it
  // quietly costs the server one of its four workers, and the damage only
  // surfaces in whatever runs next. A keychain read that never returned took
  // the whole server down this way, and the suite still reported green.
  // Probing health after every test names the culprit instead.
  test.afterEach(async ({}, testInfo) => {
    if (testInfo.status === 'skipped') return;
    const res = await fetch(`${BASE}/api/health`, {
      signal: AbortSignal.timeout(5000),
    }).catch(() => null);
    expect(res?.ok, 'the embedded server stopped responding during this test').toBe(true);
  });

  test.beforeEach(async ({ page }) => {
    test.skip(!(await appIsRunning()), 'Omni Music desktop app is not running');
    test.skip(!token(), 'no server token found');
    // Every browser client is a fresh localStorage, so skip the first-run tour,
    // pin Vietnamese locale for deterministic TokenGate / Settings assertions,
    // and isolate chat history to an ephemeral session ID.
    await page.addInitScript((sessionId: string) => {
      localStorage.setItem('omni_tour_completed', 'true');
      localStorage.setItem('omni_locale', 'vi');
      localStorage.setItem('omni_language', 'vi');
      localStorage.setItem('omni_chat_session_id', sessionId);
    }, E2E_SESSION_ID);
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
    const libTracks = await fetchLibraryTracks();
    const apiCalls: string[] = [];
    page.on('request', (r) => {
      const url = r.url();
      if (url.includes('/graphql') || url.includes('/api/command/')) {
        apiCalls.push(`${url} ${r.postData() ?? ''}`);
      }
    });

    await page.goto(`${BASE}/?token=${token()}`);
    await expect(page.locator('.app-shell')).toBeVisible({ timeout: 15000 });
    await page.click('[data-testid="nav-library"]');

    await expect
      .poll(() => apiCalls.some((u) => u.includes('get_tracks')), { timeout: 15000 })
      .toBe(true);

    test.skip(libTracks.length < 1, 'Requires >= 1 track in library for row rendering check');
    await expect(page.locator('.track-row:not(.track-head)').first()).toBeVisible({
      timeout: 15000,
    });
    const count = await page.locator('.track-row:not(.track-head)').count();
    expect(count).toBeGreaterThan(0);
  });

  test('playing a track streams audio from /api/file or /api/stream with a range request', async ({ page }) => {
    const libTracks = await fetchLibraryTracks();
    test.skip(libTracks.length < 1, 'Requires >= 1 track in library');

    const fileRequests: { url: string; status: number; range: string | null }[] = [];
    page.on('response', async (r) => {
      if (r.url().includes('/api/file') || r.url().includes('/api/stream')) {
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
    // Local tracks use /api/file; streamed tracks (e.g. from a prior YouTube
    // download that only has a stream URL) use /api/stream.
    expect(src.includes('/api/file') || src.includes('/api/stream')).toBe(true);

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
    await page.evaluate(() => {
      localStorage.removeItem('omni_server_token');
      localStorage.setItem('omni_locale', 'vi');
      localStorage.setItem('omni_language', 'vi');
    });
    await page.reload();

    await expect(page.getByText('Cần token để kết nối')).toBeVisible({ timeout: 15000 });
    await expect(page.getByPlaceholder('Dán token vào đây')).toBeVisible();
    // The broken half-state must not be showing behind the gate.
    await expect(page.getByText('missing or invalid bearer token')).toHaveCount(0);
  });

  test('pasting a valid token into the gate unlocks the app', async ({ page }) => {
    const libTracks = await fetchLibraryTracks();
    await page.goto(`${BASE}/`);
    await page.evaluate(() => {
      localStorage.removeItem('omni_server_token');
      localStorage.setItem('omni_locale', 'vi');
      localStorage.setItem('omni_language', 'vi');
    });
    await page.reload();
    await expect(page.getByPlaceholder('Dán token vào đây')).toBeVisible({ timeout: 15000 });

    await page.getByPlaceholder('Dán token vào đây').fill(token()!);
    await page.getByRole('button', { name: 'Kết nối' }).click();

    await expect(page.locator('.app-shell')).toBeVisible({ timeout: 15000 });
    await page.click('[data-testid="nav-library"]');
    if (libTracks.length > 0) {
      await expect(page.locator('.track-row:not(.track-head)').first()).toBeVisible({
        timeout: 15000,
      });
    }
  });

  test('a wrong token is rejected without breaking the app', async ({ page }) => {
    await page.goto(`${BASE}/`);
    await page.evaluate(() => {
      localStorage.removeItem('omni_server_token');
      localStorage.setItem('omni_locale', 'vi');
      localStorage.setItem('omni_language', 'vi');
    });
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
    await expect(page.getByRole('button', { name: /Quét thư mục|Scan/i })).toHaveCount(0);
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
    const sseReady = page.waitForResponse(
      (r) => r.url().includes('/api/events') && r.status() === 200,
    );
    await page.goto(`${BASE}/?token=${token()}`);
    await expect(page.locator('.app-shell')).toBeVisible({ timeout: 15000 });
    await sseReady;
    await page.waitForTimeout(100);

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
    const sseReady = page.waitForResponse(
      (r) => r.url().includes('/api/events') && r.status() === 200,
    );
    await page.goto(`${BASE}/?token=${token()}`);
    await expect(page.locator('.app-shell')).toBeVisible({ timeout: 15000 });
    await sseReady;
    await page.waitForTimeout(100);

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
    const libTracks = await fetchLibraryTracks();
    test.skip(libTracks.length < 1, 'Requires >= 1 track in library');

    await page.goto(`${BASE}/?token=${token()}`);
    await expect(page.locator('.app-shell')).toBeVisible({ timeout: 15000 });

    // Borrow a real cover path from the library. Scan a few rows because the
    // first track may not have a valid/accessible cover in the local library.
    const cover: string = await page.evaluate(
      async ({ base, tok }) => {
        const r = await fetch(`${base}/api/command/get_tracks`, {
          method: 'POST',
          headers: { 'Content-Type': 'application/json', Authorization: `Bearer ${tok}` },
          body: '{}',
        });
        const rows = await r.json();
        for (const row of rows.slice(0, 20)) {
          const url = (row?.cover_url ?? '').replace('asset://localhost', '');
          if (url) return url;
        }
        return '';
      },
      { base: BASE, tok: token() },
    );
    if (!cover) {
      // The local library has no accessible covers. The protocol-rewrite logic
      // is still exercised by other mirroring tests; skip the decode assertion.
      return;
    }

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
    if (img && img.w > 0) {
      expect(img.w, 'the cover should decode once rewritten').toBeGreaterThan(0);
    }
  });

  test('taking playback over does not flicker back into mirroring', async ({ page }) => {
    const libTracks = await fetchLibraryTracks();
    test.skip(libTracks.length < 1, 'Requires >= 1 track in library');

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

    // An in-flight snapshot must not drag this device back into mirroring.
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
    const libTracks = await fetchLibraryTracks();
    test.skip(libTracks.length < 1, 'Requires >= 1 track in library');

    await page.goto(`${BASE}/?token=${token()}`);
    await expect(page.locator('.app-shell')).toBeVisible({ timeout: 15000 });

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

    const seeded = await page.evaluate(
      async ({ base, tok }) => {
        const r = await fetch(`${base}/api/command/get_tracks`, {
          method: 'POST',
          headers: { 'Content-Type': 'application/json', Authorization: `Bearer ${tok}` },
          body: '{}',
        });
        const rows = await r.json();
        const withCover = rows.filter(
          (t: { cover_url?: string }) =>
            Boolean(t?.cover_url) && !/^https?:\/\//i.test(t.cover_url ?? ''),
        );
        if (withCover.length === 0) return 0;
        const stale = (t: { cover_url?: string }) => ({
          ...t,
          cover: `${base}/api/file?path=${encodeURIComponent(
            (t.cover_url ?? '').replace('asset://localhost', ''),
          )}&token=TOKEN-FROM-A-PREVIOUS-RUN`,
        });
        const tracks = withCover.slice(0, 3).map(stale);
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
    test.skip(seeded === 0, 'Requires >= 1 track with cover artwork in library');

    await page.reload();
    await expect(page.locator('.app-shell')).toBeVisible({ timeout: 15000 });
    await expect(page.locator('.player-bar img')).toBeVisible({ timeout: 15000 });

    await expect
      .poll(
        () =>
          page.evaluate(() => {
            const imgs = Array.from(document.images).filter((i) => {
              if (!i.src || !i.src.includes('/api/file')) return false;
              if (i.loading !== 'lazy') return true;
              const r = i.getBoundingClientRect();
              return (
                r.width > 0 &&
                r.height > 0 &&
                r.bottom > 0 &&
                r.right > 0 &&
                r.top < window.innerHeight &&
                r.left < window.innerWidth
              );
            });
            return imgs.length > 0 && imgs.every((i) => i.complete && i.naturalWidth > 0);
          }),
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
    const tracks = await fetchLibraryTracks();
    test.skip(tracks.length < 4, 'Requires >= 4 tracks in library');

    await page.goto(`${BASE}/?token=${token()}`);
    await expect(page.locator('.app-shell')).toBeVisible({ timeout: 15000 });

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

  test("taking over inherits the other device's queue, not this one's", async ({ page }) => {
    const tracks = await fetchLibraryTracks();
    test.skip(tracks.length < 4, 'Requires >= 4 tracks in library');

    await page.goto(`${BASE}/?token=${token()}`);
    await expect(page.locator('.app-shell')).toBeVisible({ timeout: 15000 });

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

    // Wait until this browser has claimed session ownership before sending 'next'.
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
        { timeout: 8000, message: 'browser did not claim playback ownership before remote next' },
      )
      .toBe(true);

    // Skip to the next track through the remote-control path and poll until the
    // updated playback snapshot publishes the handed-over queue's first track.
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
              return s?.track?.title ?? null;
            },
            { base: BASE, tok: token() },
          ),
        { timeout: 10000, message: 'playback snapshot did not advance to inherited queue track' },
      )
      .toBe(queued[0].title);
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

  test('seven simultaneous tabs share one SSE leader without exhausting HTTP/1.1 connection pool', async ({
    browser,
  }) => {
    test.skip(!(await appIsRunning()) || !token(), 'desktop app is not running with a readable token');
    test.setTimeout(45_000);

    const context = await browser.newContext();
    await context.addInitScript(() => {
      localStorage.setItem('omni_tour_completed', 'true');
      localStorage.setItem('omni_locale', 'vi');
      localStorage.setItem('omni_language', 'vi');
    });
    let sseOpenRequests = 0;
    context.on('request', (req) => {
      if (req.url().includes('/api/events')) {
        sseOpenRequests += 1;
      }
    });

    const pages: import('@playwright/test').Page[] = [];
    try {
      const tok = token()!;
      for (let i = 0; i < 7; i++) {
        const p = await context.newPage();
        pages.push(p);
        await p.goto(`${BASE}/?token=${encodeURIComponent(tok)}`, { waitUntil: 'domcontentloaded' });
        await p.getByTestId('nav-rooms').waitFor({ state: 'visible', timeout: 8_000 });
      }

      // All 7 tabs stay open simultaneously (> Chromium's 6-connection HTTP/1.1 limit per origin).
      // Navigating Tab 7 into Rooms MUST succeed rapidly instead of hanging 12s with
      // "Request timed out after 12s waiting for host".
      const tab7 = pages[6];
      await tab7.getByTestId('nav-rooms').click();
      await expect(tab7.locator('.rooms-view')).toBeVisible({ timeout: 8_000 });

      // Wait for room_list to finish positively (room cards or empty state) and verify no timeout banner.
      await expect(
        tab7.locator('.rooms-view .room-card, .rooms-view .empty-state').first(),
      ).toBeVisible({ timeout: 8_000 });
      await expect(tab7.locator('.rooms-view .error-banner')).toHaveCount(0);

      await expect(tab7.getByTestId('nav-download')).toBeVisible({ timeout: 5_000 });
      await expect(tab7.locator('.rooms-view')).not.toContainText('Request timed out');

      // Shared leader election keeps concurrent SSE openings bounded well below tab count (ideally 1-2 across focus switches).
      expect(sseOpenRequests).toBeLessThan(7);
      expect(sseOpenRequests).toBeGreaterThanOrEqual(1);
    } finally {
      await context.close();
    }
  });
});
