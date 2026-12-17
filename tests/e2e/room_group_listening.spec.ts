import { test, expect } from '@playwright/test';
import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import { setupTauriMock } from './utils/mockTauri';
import { acquireLiveHostLock } from './utils/liveHostLock';
import { buildGapRequest, extractGapEnvelopeError } from '../../src/lib/gapClient';

const HOST = process.env.OMNI_HOST || '127.0.0.1';
const PORT = process.env.OMNI_PORT || '37711';
const BASE = `http://${HOST}:${PORT}`;

const UI_EMOJI_RE = /[\u{1F300}-\u{1FAFF}\u{2728}\u{2726}\u{26A0}\u{23F3}\u{2705}\u{274C}]/u;

function candidateTokenPaths(): string[] {
  const omniDir = (process.env.OMNI_DATA_DIR || '').trim();
  if (omniDir) {
    return [path.join(omniDir, 'server_token')];
  }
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

function guestToken(): string | null {
  const omniDir = (process.env.OMNI_DATA_DIR || '').trim();
  if (omniDir) {
    try {
      const val = fs.readFileSync(path.join(omniDir, 'guest_token'), 'utf8').trim();
      if (val) return val;
    } catch {
      return null;
    }
  }
  const home = os.homedir();
  const paths = [
    path.join(home, 'Library/Application Support/com.omnimusic.desktop/guest_token'),
    path.join(home, '.local/share/com.omnimusic.desktop/guest_token'),
    path.join(home, 'AppData/Roaming/com.omnimusic.desktop/guest_token'),
  ];
  if (process.env.XDG_DATA_HOME) {
    paths.unshift(path.join(process.env.XDG_DATA_HOME, 'com.omnimusic.desktop/guest_token'));
  }
  for (const p of paths) {
    try {
      const val = fs.readFileSync(p, 'utf8').trim();
      if (val) return val;
    } catch {
      // try next
    }
  }
  return null;
}

function token(): string | null {
  const envToken = (process.env.OMNI_SERVER_TOKEN || process.env.OMNI_TOKEN || '').trim();
  if (envToken) return envToken;
  for (const p of candidateTokenPaths()) {
    try {
      const val = fs.readFileSync(p, 'utf8').trim();
      if (val) return val;
    } catch {
      // try next
    }
  }
  return null;
}

async function appIsRunning(): Promise<boolean> {
  try {
    const r = await fetch(`${BASE}/api/health`, { signal: AbortSignal.timeout(2500) });
    return r.ok;
  } catch {
    return false;
  }
}

async function apiPost(tok: string, cmd: string, body: Record<string, unknown> = {}) {
  const gapReq = buildGapRequest(cmd, body);
  const res = await fetch(`${BASE}/graphql?op=${encodeURIComponent(cmd)}`, {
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

test.describe('App Mode (Mocked Tauri): UI/UX SVG Icons, IME Safety, Mobile Café & Room Creation', () => {
  test('renders zero UI emoji icons across Home, Library, Rooms, RoomView, Settings & AI Context', async ({
    page,
  }) => {
    await setupTauriMock(page);
    await page.goto('/');
    await expect(page.locator('.app-shell')).toBeVisible();

    for (const navId of ['nav-home', 'nav-library', 'nav-rooms', 'nav-eq', 'nav-settings']) {
      await page.click(`[data-testid="${navId}"]`);
      await page.waitForTimeout(150);
      const visibleText = await page.locator('main, .sidebar, .context-pane').first().innerText();
      expect(
        UI_EMOJI_RE.test(visibleText),
        `Found forbidden UI emoji pictograph on ${navId}: ${visibleText.match(UI_EMOJI_RE)?.[0]}`,
      ).toBe(false);
    }

    // Open Create Room modal, verify Escape closes it, then create room with single RPC (no double room_join)
    await page.click('[data-testid="nav-rooms"]');
    await page.locator('.rooms-view .btn-primary').first().click();
    await expect(page.locator('[role="dialog"][aria-modal="true"]')).toBeVisible();

    const modalText = await page.locator('[role="dialog"][aria-modal="true"]').innerText();
    expect(UI_EMOJI_RE.test(modalText)).toBe(false);

    await page.keyboard.press('Escape');
    await expect(page.locator('[role="dialog"][aria-modal="true"]')).toHaveCount(0);

    // Re-open and create room
    await page.locator('.rooms-view .btn-primary').first().click();
    await page.locator('[role="dialog"] input[type="text"]').first().fill('Phòng Café Acoustic');
    await page.locator('[role="dialog"] button[type="submit"]').click();

    await expect(page.locator('.room-view')).toBeVisible({ timeout: 8000 });
    const roomViewText = await page.locator('.room-view').innerText();
    expect(UI_EMOJI_RE.test(roomViewText)).toBe(false);

    const joinCalls = await page.evaluate(() =>
      (window as any).__mockState.invokedCommands.filter((c: any) => c.cmd === 'room_join').length,
    );
    expect(joinCalls, 'room creation should hydrate directly without a redundant room_join RPC').toBe(
      0,
    );

    // Owner can edit room name & description (and clear description) via native <dialog>
    await expect(page.getByTestId('room-add-desc-btn')).toBeVisible();
    await page.getByTestId('room-add-desc-btn').click();
    const editDialog = page.getByTestId('edit-room-dialog');
    await expect(editDialog).toBeVisible();
    expect(UI_EMOJI_RE.test(await editDialog.innerText())).toBe(false);

    await page.getByTestId('edit-room-name-input').fill('Phòng Jazz Đêm Khuya');
    await page.getByTestId('edit-room-desc-input').fill('Nhạc Jazz thư giãn tầng 2');
    await page.getByTestId('edit-room-save-btn').click();

    await expect(page.locator('.room-view h1')).toHaveText('Phòng Jazz Đêm Khuya');
    await expect(page.locator('.room-view .description')).toHaveText('Nhạc Jazz thư giãn tầng 2');

    // Clear description back to empty
    await page.getByTestId('room-edit-btn').click();
    await page.getByTestId('edit-room-desc-input').fill('');
    await page.getByTestId('edit-room-save-btn').click();
    await expect(page.locator('.room-view .description')).toHaveCount(0);
    await expect(page.getByTestId('room-add-desc-btn')).toBeVisible();
  });

  test('Mobile Café viewport (390x844) & IME-safe Enter composition work cleanly', async ({
    browser,
  }) => {
    const context = await browser.newContext({ viewport: { width: 390, height: 844 } });
    const page = await context.newPage();
    await setupTauriMock(page);
    await page.goto('/');
    await expect(page.locator('.app-shell')).toBeVisible();

    // Context pane must default to closed on narrow mobile viewports (< 1100px)
    await expect(page.locator('.context-pane')).toHaveCount(0);

    // Horizontal mobile sidebar nav must reach Rooms & Download without clipping
    const roomsNav = page.locator('[data-testid="nav-rooms"]');
    await roomsNav.scrollIntoViewIfNeeded();
    await roomsNav.click();
    await expect(page.locator('.rooms-view')).toBeVisible();

    // Enter a room on 390px phone and verify zero horizontal document overflow
    await page.locator('.rooms-view .btn-primary').first().click();
    await page.locator('[role="dialog"] input[type="text"]').first().fill('Mobile Café Room');
    await page.locator('[role="dialog"] button[type="submit"]').click();
    await expect(page.locator('.room-view')).toBeVisible();

    const overflowPx = await page.evaluate(
      () => document.documentElement.scrollWidth - document.documentElement.clientWidth,
    );
    expect(overflowPx, `Horizontal viewport overflow detected on 390px mobile: +${overflowPx}px`).toBeLessThanOrEqual(2);

    // IME-safe Enter check on Download input: keyCode 229 (Vietnamese/CJK IME confirm) must NOT trigger search/download
    const dlNav = page.locator('[data-testid="nav-download"]');
    await dlNav.scrollIntoViewIfNeeded();
    await dlNav.click();
    const dlInput = page.locator('input[type="text"]').first();
    await expect(dlInput).toBeVisible();
    await dlInput.fill('https://www.youtube.com/watch?v=dQw4w9WgXcQ');

    await dlInput.evaluate((el) => {
      const ev = new KeyboardEvent('keydown', {
        key: 'Enter',
        keyCode: 229,
        bubbles: true,
        cancelable: true,
      });
      el.dispatchEvent(ev);
    });
    await page.waitForTimeout(150);

    const downloadInvocationsAfterIme = await page.evaluate(() =>
      (window as any).__mockState.invokedCommands.filter((c: any) => c.cmd === 'download_youtube')
        .length,
    );
    expect(downloadInvocationsAfterIme, 'IME confirming Enter (229) must not submit Download').toBe(
      0,
    );

    await context.close();
  });
});

test.describe('Live Web host: Multi-Client Group Listening Rooms (Host + Café Guest)', () => {
  test.describe.configure({ mode: 'serial' });

  test('Host & Café Mobile Guest sync real-time room playback, private password gate, song requests, ownership transfer & empty-room auto-pause', async ({
    browser,
  }) => {
    test.setTimeout(240_000);
    test.skip(!(await appIsRunning()), 'Omni Music backend is not running');
    const adminTok = token();
    test.skip(!adminTok, 'No server token found');

    const createdRoomIds: string[] = [];
    const createdPlaylistIds: string[] = [];
    const releaseLiveHostLock = await acquireLiveHostLock(180_000);

    try {
      // Seed or fetch at least 2 tracks in the backend DB
      let tracksRes = await apiPost(adminTok!, 'get_tracks');
      let tracks: any[] = Array.isArray(tracksRes.data) ? tracksRes.data : [];
      if (tracks.length < 2) {
        const ins1 = await apiPost(adminTok!, 'insert_stream_track', {
          track: {
            video_id: 'dQw4w9WgXcQ',
            title: 'E2E Café Acoustic Track 1',
            artist: 'Omni Band',
            duration: 185,
            thumbnail_url: '',
          },
        });
        if (ins1.data) await apiPost(adminTok!, 'increment_play_count', { trackId: ins1.data });
        const ins2 = await apiPost(adminTok!, 'insert_stream_track', {
          track: {
            video_id: '3JZ_D3ELwOQ',
            title: 'E2E Café Jazz Request Track 2',
            artist: 'Omni Quartet',
            duration: 210,
            thumbnail_url: '',
          },
        });
        if (ins2.data) await apiPost(adminTok!, 'increment_play_count', { trackId: ins2.data });
        tracksRes = await apiPost(adminTok!, 'get_tracks');
        tracks = Array.isArray(tracksRes.data) ? tracksRes.data : [];
      }
      expect(tracks.length).toBeGreaterThanOrEqual(2);
      const track1 = tracks[0];
      const track2 = tracks[1];

      // 1. Private Password-Protected Room Verification
      const privCreate = await apiPost(adminTok!, 'room_create', {
        name: 'VIP Private Table',
        description: 'Password protected room',
        visibility: 'private',
        password: 'cafe-secret-password',
        playbackMode: 'sync',
        ownerDeviceId: 'e2e-host-priv',
        ownerName: 'Café Host',
      });
      expect(privCreate.ok).toBe(true);
      const privRoomId = (privCreate.data?.room ?? privCreate.data)?.meta?.id;
      expect(privRoomId).toBeTruthy();
      createdRoomIds.push(privRoomId);

      // Read guest_token from app data dir so password gate is verified for actual guests (while admin bypasses passwords for moderation)
      const guestTok = guestToken();
      expect(guestTok).toBeTruthy();

      // Guest with wrong password must fail
      const wrongJoin = await apiPost(guestTok!, 'room_join', {
        roomId: privRoomId,
        deviceId: 'e2e-guest-priv',
        deviceName: 'Guest Phone',
        password: 'wrong-password',
      });
      expect(wrongJoin.ok).toBe(false);

      // Guest with correct password must succeed
      const rightJoin = await apiPost(guestTok!, 'room_join', {
        roomId: privRoomId,
        deviceId: 'e2e-guest-priv',
        deviceName: 'Guest Phone',
        password: 'cafe-secret-password',
      });
      expect(rightJoin.ok).toBe(true);
      expect(rightJoin.data?.role).toBe('listener');

      // Admin bypasses private room password for moderation inspection
      const adminBypassJoin = await apiPost(adminTok!, 'room_join', {
        roomId: privRoomId,
        deviceId: 'e2e-admin-mod',
        deviceName: 'Admin Moderator',
        password: 'wrong-password',
      });
      expect(adminBypassJoin.ok).toBe(true);
      expect(adminBypassJoin.data?.role).toBe('listener');

      // 2. Live Two-Browser-Context Real-Time Group Sync (Desktop Web Host + Mobile Guest)
      const hostCtx = await browser.newContext({ viewport: { width: 1280, height: 820 } });
      const guestCtx = await browser.newContext({ viewport: { width: 390, height: 844 } });
      const hostPage = await hostCtx.newPage();
      const guestPage = await guestCtx.newPage();

      const hostDevId = `e2e-host-${Date.now()}`;
      const guestDevId = `e2e-guest-${Date.now()}`;

      await hostPage.addInitScript((devId: string) => {
        localStorage.setItem('omni_tour_completed', 'true');
        localStorage.setItem('omni_locale', 'vi');
        localStorage.setItem('omni_language', 'vi');
        localStorage.setItem('omni_device_id', devId);
        localStorage.setItem('omni_device_name', 'Quầy Bar Chủ Quán');
      }, hostDevId);

      await guestPage.addInitScript((devId: string) => {
        localStorage.setItem('omni_tour_completed', 'true');
        localStorage.setItem('omni_locale', 'vi');
        localStorage.setItem('omni_language', 'vi');
        localStorage.setItem('omni_device_id', devId);
        localStorage.setItem('omni_device_name', 'Điện Thoại Khách Bàn 3');
      }, guestDevId);

      await hostPage.goto(`${BASE}/?token=${adminTok}`);
      await guestPage.goto(`${BASE}/?token=${adminTok}`);
      await expect(hostPage.locator('.app-shell')).toBeVisible({ timeout: 15000 });
      await expect(guestPage.locator('.app-shell')).toBeVisible({ timeout: 15000 });

      // Host opens Rooms and creates a Public Café Room via UI
      await hostPage.click('[data-testid="nav-rooms"]');
      await hostPage.locator('.rooms-view .btn-primary').first().click();
      const pubRoomName = `Café Chill Live ${Date.now()}`;
      await hostPage.locator('[role="dialog"] input[type="text"]').first().fill(pubRoomName);
      await hostPage.locator('[role="dialog"] button[type="submit"]').click();
      await expect(hostPage.locator('.room-view')).toBeVisible({ timeout: 10000 });
      await expect(hostPage.locator('.room-view')).toContainText(pubRoomName);

      // Lookup the created room ID
      const listRes = await apiPost(adminTok!, 'room_list');
      const pubRoom = (listRes.data as any[]).find((r) => r.name === pubRoomName);
      expect(pubRoom?.id).toBeTruthy();
      const pubRoomId = pubRoom.id as string;
      createdRoomIds.push(pubRoomId);

      // Mobile Guest navigates to Rooms via scrollable mobile nav and joins the Public Room via UI
      const guestRoomsBtn = guestPage.locator('[data-testid="nav-rooms"]');
      await guestRoomsBtn.scrollIntoViewIfNeeded();
      await guestRoomsBtn.click();
      await expect(guestPage.locator('.rooms-view')).toContainText(pubRoomName, { timeout: 10000 });
      await guestPage.locator('.room-card', { hasText: pubRoomName }).locator('button').last().click();
      await expect(guestPage.locator('.room-view')).toBeVisible({ timeout: 10000 });

      // Mobile Guest (listener) must NOT see owner-only edit buttons; Host edits room name & description -> Guest sees live SSE update!
      await expect(guestPage.getByTestId('room-edit-btn')).toHaveCount(0);
      await expect(guestPage.getByTestId('room-inline-edit-btn')).toHaveCount(0);

      const renamedRoomTitle = `${pubRoomName} — Live Acoustic`;
      await hostPage.getByTestId('room-edit-btn').click();
      await expect(hostPage.getByTestId('edit-room-dialog')).toBeVisible();
      await hostPage.getByTestId('edit-room-name-input').fill(renamedRoomTitle);
      await hostPage.getByTestId('edit-room-desc-input').fill('Đêm nhạc Acoustic tầng thượng');
      await hostPage.getByTestId('edit-room-save-btn').click();

      await expect(hostPage.locator('.room-view h1')).toHaveText(renamedRoomTitle, { timeout: 8000 });
      await expect(guestPage.locator('.room-view h1')).toHaveText(renamedRoomTitle, { timeout: 8000 });
      await expect(guestPage.locator('.room-view .description')).toHaveText(
        'Đêm nhạc Acoustic tầng thượng',
        { timeout: 8000 },
      );

      // Host adds Track 1 to room queue & starts playback; Guest UI must update live over SSE!
      const hostMemberTok = await hostPage.evaluate(
        (rid) => JSON.parse(localStorage.getItem('omni_room_member_tokens') || '{}')[rid] || '',
        pubRoomId,
      );
      const guestMemberTok = await guestPage.evaluate(
        (rid) => JSON.parse(localStorage.getItem('omni_room_member_tokens') || '{}')[rid] || '',
        pubRoomId,
      );

      const qAdd = await apiPost(adminTok!, 'room_queue_add', {
        roomId: pubRoomId,
        deviceId: hostDevId,
        memberToken: hostMemberTok,
        trackId: track1.id,
      });
      expect(qAdd.ok).toBe(true);

      const playRes = await apiPost(adminTok!, 'room_play', {
        roomId: pubRoomId,
        deviceId: hostDevId,
        memberToken: hostMemberTok,
      });
      expect(playRes.ok).toBe(true);

      // Both Host and Mobile Guest must display Track 1 live in .room-view via SSE!
      await expect(hostPage.locator('.room-view')).toContainText(track1.title, { timeout: 10000 });
      await expect(guestPage.locator('.room-view')).toContainText(track1.title, { timeout: 10000 });

      // Guest submits a Song Request for Track 2; Host approves -> enters shared queue on both clients!
      const reqAdd = await apiPost(adminTok!, 'room_request_add', {
        roomId: pubRoomId,
        deviceId: guestDevId,
        memberToken: guestMemberTok,
        trackId: track2.id,
        note: 'Cho bàn 3 xin bài này nhé!',
      });
      expect(reqAdd.ok).toBe(true);
      const reqId = reqAdd.data?.request_id ?? reqAdd.data?.id ?? reqAdd.data?.request?.id;
      expect(reqId).toBeTruthy();

      const approveRes = await apiPost(adminTok!, 'room_request_approve', {
        roomId: pubRoomId,
        deviceId: hostDevId,
        memberToken: hostMemberTok,
        requestId: reqId,
      });
      expect(approveRes.ok).toBe(true);

      await expect(guestPage.locator('.room-view')).toContainText(track2.title, { timeout: 10000 });

      // Save room queue as playlist
      const savePl = await apiPost(adminTok!, 'room_save_as_playlist', {
        roomId: pubRoomId,
        deviceId: hostDevId,
        memberToken: hostMemberTok,
        playlistName: `Playlist ${pubRoomName}`,
      });
      expect(savePl.ok).toBe(true);
      const savedPlId = savePl.data?.playlist_id ?? savePl.data?.id;
      if (savedPlId) createdPlaylistIds.push(savedPlId);

      // Host transfers ownership to Guest -> Guest becomes Owner!
      const transferRes = await apiPost(adminTok!, 'room_transfer_ownership', {
        roomId: pubRoomId,
        deviceId: hostDevId,
        memberToken: hostMemberTok,
        newOwnerDeviceId: guestDevId,
        targetDeviceId: guestDevId,
      });
      expect(transferRes.ok).toBe(true);

      const afterTransfer = await apiPost(adminTok!, 'room_get', { roomId: pubRoomId });
      expect(afterTransfer.data?.meta?.owner_device_id).toBe(guestDevId);

      // Both Host and Guest leave the room -> Empty room must auto-pause (zero ghost audio!)
      await apiPost(adminTok!, 'room_leave', {
        roomId: pubRoomId,
        deviceId: hostDevId,
        memberToken: hostMemberTok,
      });
      await apiPost(adminTok!, 'room_leave', {
        roomId: pubRoomId,
        deviceId: guestDevId,
        memberToken: guestMemberTok,
      });

      const emptyRoomState = await apiPost(adminTok!, 'room_get', { roomId: pubRoomId });
      expect(
        emptyRoomState.data?.playback?.is_playing,
        'Empty room with 0 members must auto-pause so ghost audio never burns CPU',
      ).toBe(false);

      await hostCtx.close();
      await guestCtx.close();
    } finally {
      for (const rid of createdRoomIds) {
        try {
          const info = await apiPost(adminTok!, 'room_get', { roomId: rid, room_id: rid });
          const ownerDev = info.data?.meta?.owner_device_id || 'desktop';
          await apiPost(adminTok!, 'room_delete', {
            roomId: rid,
            room_id: rid,
            deviceId: ownerDev,
            device_id: ownerDev,
          });
        } catch {}
      }
      for (const pid of createdPlaylistIds) {
        await apiPost(adminTok!, 'delete_playlist', { id: pid, playlistId: pid }).catch(() => {});
      }
      releaseLiveHostLock();
    }
  });
});
