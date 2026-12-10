import { test, expect, chromium } from '@playwright/test';
import { execFileSync, spawn, type ChildProcess } from 'node:child_process';
import fs from 'node:fs';
import net from 'node:net';
import os from 'node:os';
import path from 'node:path';
import { buildGapRequest, extractGapEnvelopeError } from '../../src/lib/gapClient';

let daemonPort = 38788;
let DAEMON_BASE = `http://127.0.0.1:${daemonPort}`;

const macChromeChannel =
  process.platform === 'darwin' &&
  !process.env.CI &&
  fs.existsSync('/Applications/Google Chrome.app/Contents/MacOS/Google Chrome')
    ? 'chrome'
    : undefined;

function getFreePort(): Promise<number> {
  return new Promise((resolve, reject) => {
    const srv = net.createServer();
    srv.unref();
    srv.on('error', reject);
    srv.listen(0, '127.0.0.1', () => {
      const addr = srv.address();
      const p = typeof addr === 'object' && addr ? addr.port : 0;
      srv.close((err) => (err ? reject(err) : resolve(p)));
    });
  });
}

/** Build a valid 6-second 8kHz mono 16-bit PCM WAV buffer with a gentle 440Hz sine tone. */
function generatePlayableWavBuffer(durationSec = 6, sampleRate = 8000): Buffer {
  const numSamples = durationSec * sampleRate;
  const dataSize = numSamples * 2;
  const buf = Buffer.alloc(44 + dataSize);

  buf.write('RIFF', 0);
  buf.writeUInt32LE(36 + dataSize, 4);
  buf.write('WAVE', 8);
  buf.write('fmt ', 12);
  buf.writeUInt32LE(16, 16); // PCM chunk size
  buf.writeUInt16LE(1, 20); // AudioFormat = PCM
  buf.writeUInt16LE(1, 22); // NumChannels = 1
  buf.writeUInt32LE(sampleRate, 24);
  buf.writeUInt32LE(sampleRate * 2, 28); // ByteRate
  buf.writeUInt16LE(2, 32); // BlockAlign
  buf.writeUInt16LE(16, 34); // BitsPerSample
  buf.write('data', 36);
  buf.writeUInt32LE(dataSize, 40);

  for (let i = 0; i < numSamples; i++) {
    const sample = Math.round(Math.sin((2 * Math.PI * 440 * i) / sampleRate) * 6000);
    buf.writeInt16LE(sample, 44 + i * 2);
  }
  return buf;
}

async function apiCall(
  tok: string,
  cmd: string,
  body: Record<string, unknown> = {},
): Promise<{ status: number; ok: boolean; data: any }> {
  const gapReq = buildGapRequest(cmd, body);
  const res = await fetch(`${DAEMON_BASE}/graphql?op=${encodeURIComponent(cmd)}`, {
    method: 'POST',
    headers: {
      'Content-Type': 'application/json',
      Authorization: `Bearer ${tok}`,
      ...(gapReq.idempotencyKey ? { 'Idempotency-Key': gapReq.idempotencyKey } : {}),
    },
    body: JSON.stringify({
      query: gapReq.query,
      operationName: gapReq.operationName,
      variables: gapReq.variables,
    }),
  });
  const text = await res.text();
  let parsed: any = null;
  try {
    parsed = text ? JSON.parse(text) : null;
  } catch {
    return { status: res.status, ok: false, data: text };
  }
  const gapErr = extractGapEnvelopeError(parsed, res.ok ? 400 : res.status);
  if (
    gapErr &&
    (!parsed?.data || parsed.data.res === undefined || parsed.data.res === null)
  ) {
    return {
      status: res.ok ? gapErr.status : res.status,
      ok: false,
      data: { error: gapErr.message, errors: parsed?.errors },
    };
  }
  const data =
    parsed && typeof parsed === 'object' && 'data' in parsed
      ? gapReq.normalizeResult(parsed.data?.res)
      : parsed;
  return { status: res.status, ok: res.ok, data };
}

test.describe('Live Isolated Daemon (:38788): Shared Room Invite Link Autoplay Policy & Single-Gesture Audio Unlock', () => {
  test.describe.configure({ mode: 'serial' });

  let tempDataDir = '';
  let daemonProc: ChildProcess | null = null;
  let adminToken = '';
  let guestToken = '';
  let roomId = '';

  test.beforeAll(async () => {
    test.setTimeout(90_000);
    daemonPort = await getFreePort();
    DAEMON_BASE = `http://127.0.0.1:${daemonPort}`;
    tempDataDir = fs.realpathSync(
      fs.mkdtempSync(path.join(os.tmpdir(), 'omni-e2e-shared-invite-')),
    );
    const musicDir = path.join(tempDataDir, 'music');
    fs.mkdirSync(musicDir, { recursive: true });

    const wavPath = path.join(musicDir, 'Cafe_Jazz_Shared_Test.wav');
    fs.writeFileSync(wavPath, generatePlayableWavBuffer(120));

    fs.writeFileSync(
      path.join(tempDataDir, 'settings.json'),
      JSON.stringify(
        {
          lan_access: false,
          use_system_one: false,
          guest_access_enabled: true,
        },
        null,
        2,
      ),
      'utf8',
    );

    const releaseBinPath = path.resolve(process.cwd(), 'src-tauri/target/release/omni_music');
    const debugBinPath = path.resolve(process.cwd(), 'src-tauri/target/debug/omni_music');
    const binPath = fs.existsSync(releaseBinPath) ? releaseBinPath : debugBinPath;
    expect(fs.existsSync(binPath), `Missing omni_music binary at ${binPath}`).toBe(true);

    daemonProc = spawn(binPath, [], {
      env: {
        ...process.env,
        OMNI_PORT: String(daemonPort),
        OMNI_DATA_DIR: tempDataDir,
        OMNI_HEADLESS: '1',
        OMNI_DISABLE_KEYCHAIN: '1',
      },
      stdio: 'ignore',
    });

    let healthy = false;
    for (let i = 0; i < 120; i++) {
      try {
        const r = await fetch(`${DAEMON_BASE}/api/health`, { signal: AbortSignal.timeout(1000) });
        if (r.ok) {
          healthy = true;
          break;
        }
      } catch {}
      await new Promise((r) => setTimeout(r, 250));
    }
    expect(healthy, `Isolated omni_music daemon on :${daemonPort} failed to start`).toBe(true);

    adminToken = fs.readFileSync(path.join(tempDataDir, 'server_token'), 'utf8').trim();
    guestToken = fs.readFileSync(path.join(tempDataDir, 'guest_token'), 'utf8').trim();

    // Seed real playable WAV file directly into the daemon's SQLite library.db
    // (`import_files` is intentionally desktop-only and blocked over HTTP).
    const dbPath = path.join(tempDataDir, 'library.db');
    const escapedWav = wavPath.replace(/'/g, "''");
    execFileSync('sqlite3', [
      dbPath,
      `
        INSERT INTO artists (id, name) VALUES ('art-shared-1', 'Omni Acoustic Trio');
        INSERT INTO albums (id, title, artist_id, year, cover_url)
          VALUES ('alb-shared-1', 'LAN Sessions', 'art-shared-1', 2026, '');
        INSERT INTO tracks (id, title, album_id, duration, file_path, cover_url, genre, source_type)
          VALUES ('trk-shared-wav-1', 'Cafe Jazz Shared Test', 'alb-shared-1', 120, '${escapedWav}', '', 'Jazz', 'file');
        INSERT INTO track_sources (track_id, file_path)
          VALUES ('trk-shared-wav-1', '${escapedWav}');
        INSERT INTO track_artists (track_id, artist_id)
          VALUES ('trk-shared-wav-1', 'art-shared-1');
      `,
    ]);

    const tracksRes = await apiCall(adminToken, 'get_tracks');
    expect(tracksRes.ok).toBe(true);
    expect(Array.isArray(tracksRes.data) && tracksRes.data.length > 0).toBe(true);
    const trackId = tracksRes.data[0].id;

    // Create room as Host, set repeat=all so 8s WAV loops continuously, queue track, and start playback
    const created = await apiCall(adminToken, 'room_create', {
      name: 'Phòng Chia Sẻ LAN',
      description: 'Kiểm thử mở link trực tiếp từ máy khách',
      visibility: 'public',
      playback_mode: 'sync',
      repeat_mode: 'all',
      owner_device_id: 'host-desktop-mac',
      owner_name: 'Host Mac',
    });
    expect(created.ok).toBe(true);
    const createdRoom = created.data?.room || created.data;
    const ownerMemberToken = created.data?.member_token;
    roomId = createdRoom.meta.id;

    const qAdd = await apiCall(adminToken, 'room_queue_add', {
      room_id: roomId,
      track_id: trackId,
      device_id: 'host-desktop-mac',
      member_token: ownerMemberToken,
    });
    expect(qAdd.ok).toBe(true);

    const playRes = await apiCall(adminToken, 'room_play', {
      room_id: roomId,
      device_id: 'host-desktop-mac',
      member_token: ownerMemberToken,
    });
    expect(playRes.ok).toBe(true);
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

  test('Client browser with strict autoplay policy opens shared ?token=...&room=... URL, never hangs joinRoom, and starts synced audio on first click without leaving room', async () => {
    test.setTimeout(90_000);

    const strictBrowser = await chromium.launch({
      headless: true,
      ...(macChromeChannel ? { channel: macChromeChannel } : {}),
      args: [
        '--autoplay-policy=document-user-activation-required',
        '--disable-features=PreloadMediaEngagementData,MediaEngagementBypassAutoplayPolicies',
      ],
    });

    try {
      const context = await strictBrowser.newContext();
      const page = await context.newPage();

      let roomJoinCalls = 0;
      let roomLeaveCalls = 0;
      const consoleLogs1: string[] = [];
      const apiStatuses1: string[] = [];
      page.on('console', (msg) => consoleLogs1.push(`[${msg.type()}] ${msg.text()}`));
      page.on('pageerror', (err) => consoleLogs1.push(`[pageerror] ${err.message}`));
      page.on('response', (res) => {
        if (res.url().includes('/api/')) {
          apiStatuses1.push(`${res.status()} ${res.url().replace(DAEMON_BASE, '')}`);
        }
      });
      page.on('request', (req) => {
        const url = req.url();
        const post = req.postData() ?? '';
        if (
          url.includes('/graphql') &&
          (url.includes('op=room_join') || post.includes('roomJoin') || post.includes('room_join'))
        ) {
          roomJoinCalls++;
        }
        if (
          url.includes('/graphql') &&
          (url.includes('op=room_leave') || post.includes('roomLeave') || post.includes('room_leave'))
        ) {
          roomLeaveCalls++;
        }
      });

      const sharedUrl = `${DAEMON_BASE}/?token=${encodeURIComponent(guestToken)}&room=${encodeURIComponent(roomId)}`;
      // IMPORTANT: Playwright's locator assertions (`expect(locator)...`) evaluate via CDP
      // `Runtime.callFunctionOn({ userGesture: true })`, which artificially flips Chromium's
      // `navigator.userActivation.isActive = true`! Wait via pure passive CDP network/console
      // events first so `room_join` + `webAudio.play()` run with genuine `userActivation = false`.
      const initialAutoplayBlocked1 = Promise.all([
        page.waitForResponse(
          (res) =>
            res.status() === 200 &&
            res.url().includes('/graphql') &&
            (res.url().includes('op=room_join') ||
              (res.request().postData() ?? '').includes('roomJoin')),
          { timeout: 25_000 },
        ),
        page.waitForEvent('console', {
          predicate: (msg) =>
            msg.text().includes('AudioContext was not allowed to start') ||
            msg.text().includes('AudioContext is'),
          timeout: 25_000,
        }),
      ]);
      await page.goto(sharedUrl);
      await initialAutoplayBlocked1;
      await new Promise((r) => setTimeout(r, 250));

      // 1. Client auto-joins the room cleanly without hanging on suspended AudioContext!
      await expect(page.locator('.room-view h1')).toHaveText('Phòng Chia Sẻ LAN', {
        timeout: 10_000,
      });
      expect(roomJoinCalls).toBe(1);
      expect(roomLeaveCalls).toBe(0);

      // 2. Because strict browser autoplay blocked non-gesture playback, the explicit unlock pill is visible
      const unlockBtn = page.getByTestId('room-unlock-audio-btn');
      try {
        await expect(unlockBtn).toBeVisible({ timeout: 10_000 });
      } catch (e) {
        const audioDiag1 = await page.evaluate(() => {
          const audios = Array.from(document.querySelectorAll('audio')) as HTMLAudioElement[];
          return audios.map((a) => ({
            src: a.src,
            paused: a.paused,
            ended: a.ended,
            readyState: a.readyState,
            networkState: a.networkState,
            currentTime: a.currentTime,
            duration: a.duration,
            err: a.error ? { code: a.error.code, message: a.error.message } : null,
          }));
        });
        throw new Error(
          `unlockBtn1 not visible!\naudioDiag=${JSON.stringify(audioDiag1)}\napiStatuses=${JSON.stringify(apiStatuses1)}\nconsoleLogs=${JSON.stringify(consoleLogs1)}\norig=${e}`,
        );
      }
      await expect(page.getByTestId('playerbar-unlock-audio-btn')).toBeVisible({ timeout: 10_000 });

      // Media element already preloaded the room audio source
      const preloadedState = await page.evaluate(() => {
        const audios = Array.from(document.querySelectorAll('audio[data-omni-player]')) as HTMLAudioElement[];
        const roomAudio = audios.find((a) => a.src.includes('/api/file'));
        return roomAudio ? { hasSrc: Boolean(roomAudio.src), paused: roomAudio.paused } : null;
      });
      expect(preloadedState).not.toBeNull();
      expect(preloadedState?.hasSrc).toBe(true);
      expect(preloadedState?.paused).toBe(true);

      // 3. Single click anywhere (or on the unlock pill) immediately unlocks AudioContext + starts synced audio — ZERO room leave/re-join!
      await unlockBtn.click();
      await expect(unlockBtn).toHaveCount(0);
      await expect(page.getByTestId('playerbar-unlock-audio-btn')).toHaveCount(0);

      await expect
        .poll(
          async () =>
            page.evaluate(() => {
              const audios = Array.from(
                document.querySelectorAll('audio[data-omni-player]'),
              ) as HTMLAudioElement[];
              const roomAudio = audios.find((a) => a.src.includes('/api/file'));
              return roomAudio ? !roomAudio.paused && roomAudio.currentTime > 0.05 : false;
            }),
          { timeout: 8_000 },
        )
        .toBe(true);

      expect(roomJoinCalls).toBe(1);
      expect(roomLeaveCalls).toBe(0);

      await context.close();
    } finally {
      await strictBrowser.close();
    }
  });

  test('Client browser with stale localStorage token recovers transparently via ?token= fallback and unlocks audio on any neutral page click', async () => {
    test.setTimeout(90_000);

    const strictBrowser = await chromium.launch({
      headless: true,
      ...(macChromeChannel ? { channel: macChromeChannel } : {}),
      args: [
        '--autoplay-policy=document-user-activation-required',
        '--disable-features=PreloadMediaEngagementData,MediaEngagementBypassAutoplayPolicies',
      ],
    });

    try {
      const context = await strictBrowser.newContext();
      await context.addInitScript(() => {
        // Seed a stale expired token only on initial load before the app runs
        if (!sessionStorage.getItem('seeded_stale')) {
          sessionStorage.setItem('seeded_stale', '1');
          localStorage.setItem('omni_server_token', 'stale-expired-token-000000');
        }
      });
      const page = await context.newPage();

      const consoleLogs: string[] = [];
      page.on('console', (msg) => consoleLogs.push(`[${msg.type()}] ${msg.text()}`));
      page.on('pageerror', (err) => consoleLogs.push(`[pageerror] ${err.message}`));

      let roomLeaveCalls = 0;
      const apiStatuses: string[] = [];
      page.on('response', (res) => {
        if (res.url().includes('/api/')) {
          apiStatuses.push(`${res.status()} ${res.url().replace(DAEMON_BASE, '')}`);
        }
      });
      page.on('request', (req) => {
        const url = req.url();
        const post = req.postData() ?? '';
        if (
          url.includes('/graphql') &&
          (url.includes('op=room_leave') || post.includes('roomLeave') || post.includes('room_leave'))
        ) {
          roomLeaveCalls++;
        }
      });

      const sharedUrl = `${DAEMON_BASE}/?token=${encodeURIComponent(guestToken)}&room=${encodeURIComponent(roomId)}`;
      // Wait passively via CDP network/console events before any Playwright locator evaluation
      // so the 401 -> ?token= fallback -> room_join -> webAudio.play() pipeline executes with
      // genuine `navigator.userActivation.isActive === false`.
      const initialAutoplayBlocked2 = Promise.all([
        page.waitForResponse(
          (res) =>
            res.status() === 200 &&
            res.url().includes('/graphql') &&
            (res.url().includes('op=room_join') ||
              (res.request().postData() ?? '').includes('roomJoin')),
          { timeout: 25_000 },
        ),
        page.waitForEvent('console', {
          predicate: (msg) =>
            msg.text().includes('AudioContext was not allowed to start') ||
            msg.text().includes('AudioContext is'),
          timeout: 25_000,
        }),
      ]);
      await page.goto(sharedUrl);
      await initialAutoplayBlocked2;
      await new Promise((r) => setTimeout(r, 250));

      // Transparent 401 -> fallback ?token= promotion allows auto-join on first load!
      const heading = page.locator('.room-view h1');
      await expect(heading).toHaveText('Phòng Chia Sẻ LAN', { timeout: 10_000 });
      const unlockBtn2 = page.getByTestId('room-unlock-audio-btn');
      try {
        await expect(unlockBtn2).toBeVisible({ timeout: 10_000 });
      } catch (e) {
        const audioDiag = await page.evaluate(() => {
          const audios = Array.from(document.querySelectorAll('audio')) as HTMLAudioElement[];
          return audios.map((a) => ({
            src: a.src,
            paused: a.paused,
            ended: a.ended,
            readyState: a.readyState,
            networkState: a.networkState,
            currentTime: a.currentTime,
            duration: a.duration,
            err: a.error ? { code: a.error.code, message: a.error.message } : null,
          }));
        });
        throw new Error(
          `unlockBtn2 not visible!\naudioDiag=${JSON.stringify(audioDiag)}\napiStatuses=${JSON.stringify(apiStatuses)}\nconsoleLogs=${JSON.stringify(consoleLogs)}\norig=${e}`,
        );
      }

      // Clicking a neutral element (the room title heading) unlocks audio immediately via capture-phase gesture listener!
      await heading.click();
      await expect(page.getByTestId('room-unlock-audio-btn')).toHaveCount(0);

      await expect
        .poll(
          async () =>
            page.evaluate(() => {
              const audios = Array.from(
                document.querySelectorAll('audio[data-omni-player]'),
              ) as HTMLAudioElement[];
              const roomAudio = audios.find((a) => a.src.includes('/api/file'));
              return roomAudio ? !roomAudio.paused && roomAudio.currentTime > 0.05 : false;
            }),
          { timeout: 8_000 },
        )
        .toBe(true);

      expect(roomLeaveCalls).toBe(0);
      await context.close();
    } finally {
      await strictBrowser.close();
    }
  });
});
