import { test, expect } from '@playwright/test';
import { spawn, type ChildProcess } from 'node:child_process';
import fs from 'node:fs';
import http from 'node:http';
import net from 'node:net';
import os from 'node:os';
import path from 'node:path';
import { buildGapRequest, extractGapEnvelopeError } from '../../src/lib/gapClient';

let daemonPort = 38799;
let DAEMON_BASE = `http://127.0.0.1:${daemonPort}`;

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

interface RecordedLlmCall {
  prompt: string;
  toolNames: string[];
  systemPrompt: string;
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
      Accept: 'application/graphql-response+json, application/json',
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

test.describe('Live Isolated Daemon (:38799): Guest Personal/Room AI Parity & Verified Room Moderation', () => {
  test.describe.configure({ mode: 'serial' });

  let tempDataDir = '';
  let daemonProc: ChildProcess | null = null;
  let mockLlmServer: http.Server | null = null;
  let adminToken = '';
  let guestToken = '';
  let seededTrack1Id = '';
  let seededTrack2Id = '';
  const recordedLlmCalls: RecordedLlmCall[] = [];

  test.beforeAll(async () => {
    test.setTimeout(90_000);
    daemonPort = await getFreePort();
    DAEMON_BASE = `http://127.0.0.1:${daemonPort}`;

    // 1. Start deterministic local mock Ollama server (/api/chat) — requires zero API key
    mockLlmServer = http.createServer((req, res) => {
      if (req.url?.startsWith('/api/tags')) {
        res.writeHead(200, { 'Content-Type': 'application/json' });
        res.end(JSON.stringify({ models: [{ name: 'mock-gpt:latest' }] }));
        return;
      }
      if (req.method === 'POST' && req.url?.startsWith('/api/chat')) {
        let raw = '';
        req.on('data', (chunk) => {
          raw += chunk;
        });
        req.on('end', () => {
          try {
            const parsed = JSON.parse(raw || '{}');
            const messages: any[] = Array.isArray(parsed.messages) ? parsed.messages : [];
            const tools: any[] = Array.isArray(parsed.tools) ? parsed.tools : [];
            const toolNames = tools.map((t) => t?.function?.name).filter(Boolean);
            const lastMsg = messages[messages.length - 1] || {};
            const lastUser = [...messages].reverse().find((m) => m.role === 'user')?.content || '';
            const systemPrompt = String(messages.find((m) => m.role === 'system')?.content || '');

            if (lastMsg.role !== 'tool') {
              recordedLlmCalls.push({ prompt: String(lastUser), toolNames, systemPrompt });
            }

            let responsePayload: any;
            if (lastMsg.role === 'tool') {
              responsePayload = {
                message: {
                  role: 'assistant',
                  content: `Đã thực hiện xong: ${String(lastMsg.content || '')}`,
                },
              };
            } else if (String(lastUser).includes('EQ Acoustic')) {
              responsePayload = {
                message: {
                  role: 'assistant',
                  content: '',
                  tool_calls: [
                    {
                      id: 'call_eq_1',
                      type: 'function',
                      function: {
                        name: 'gap_mutate',
                        arguments: {
                          query:
                            'mutation { clientPlaybackAction(action: "apply_preset", preset: "Acoustic") { ok targetDeviceId action target } }',
                        },
                      },
                    },
                  ],
                },
              };
            } else if (String(lastUser).includes('Tạo phòng AI Bàn 9')) {
              responsePayload = {
                message: {
                  role: 'assistant',
                  content: '',
                  tool_calls: [
                    {
                      id: 'call_rm_create_1',
                      type: 'function',
                      function: {
                        name: 'gap_mutate',
                        arguments: {
                          query:
                            'mutation { roomCreate(name: "Phòng AI Bàn 9", visibility: "public", playbackMode: "sync") { room { meta { id name } } member_token } }',
                        },
                      },
                    },
                  ],
                },
              };
            } else {
              responsePayload = {
                message: {
                  role: 'assistant',
                  content: 'Xin chào quý khách!',
                },
              };
            }

            res.writeHead(200, { 'Content-Type': 'application/json' });
            res.end(JSON.stringify(responsePayload));
          } catch (err) {
            res.writeHead(500, { 'Content-Type': 'application/json' });
            res.end(JSON.stringify({ error: String(err) }));
          }
        });
        return;
      }
      res.writeHead(404);
      res.end('not found');
    });

    await new Promise<void>((resolve) => {
      mockLlmServer!.listen(0, '127.0.0.1', () => resolve());
    });
    const addr = mockLlmServer.address();
    const mockLlmPort = typeof addr === 'object' && addr ? addr.port : 0;
    expect(mockLlmPort).toBeGreaterThan(0);

    // 2. Prepare isolated OMNI_DATA_DIR with pre-seeded settings.json
    tempDataDir = fs.mkdtempSync(path.join(os.tmpdir(), `omni-e2e-${daemonPort}-`));
    fs.writeFileSync(
      path.join(tempDataDir, 'settings.json'),
      JSON.stringify(
        {
          agent_model: 'ollama/mock-gpt',
          api_base_url: `http://127.0.0.1:${mockLlmPort}`,
          lan_access: false,
          use_system_one: false,
          guest_access_enabled: true,
        },
        null,
        2,
      ),
      'utf8',
    );

    // 3. Spawn isolated headless omni_music binary on isolated port (prefer optimized release binary)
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

    // Wait for /api/health on isolated daemonPort
    let healthy = false;
    for (let i = 0; i < 120; i++) {
      try {
        const r = await fetch(`${DAEMON_BASE}/api/health`, { signal: AbortSignal.timeout(1000) });
        if (r.ok) {
          healthy = true;
          break;
        }
      } catch {
        // retry
      }
      await new Promise((r) => setTimeout(r, 250));
    }
    expect(healthy, `Isolated omni_music daemon on :${daemonPort} failed to become healthy`).toBe(
      true,
    );

    adminToken = fs.readFileSync(path.join(tempDataDir, 'server_token'), 'utf8').trim();
    guestToken = fs.readFileSync(path.join(tempDataDir, 'guest_token'), 'utf8').trim();
    expect(adminToken).toBeTruthy();
    expect(guestToken).toBeTruthy();
    expect(adminToken).not.toBe(guestToken);

    // Seed 2 catalog tracks
    const t1 = await apiCall(adminToken, 'insert_stream_track', {
      track: {
        video_id: 'dQw4w9WgXcQ',
        title: 'Nắng Ấm Xa Dần Acoustic',
        artist: 'Sơn Tùng M-TP',
        duration: 195,
        thumbnail_url: '',
      },
    });
    expect(t1.ok).toBe(true);
    seededTrack1Id = t1.data;
    await apiCall(adminToken, 'increment_play_count', { trackId: seededTrack1Id });

    const t2 = await apiCall(adminToken, 'insert_stream_track', {
      track: {
        video_id: '3JZ_D3ELwOQ',
        title: 'Cà Phê Một Mình Live',
        artist: 'Ngọt Band',
        duration: 215,
        thumbnail_url: '',
      },
    });
    expect(t2.ok).toBe(true);
    seededTrack2Id = t2.data;
    await apiCall(adminToken, 'increment_play_count', { trackId: seededTrack2Id });
  });

  test.afterAll(async () => {
    if (daemonProc && !daemonProc.killed) {
      daemonProc.kill('SIGTERM');
      await new Promise((r) => setTimeout(r, 400));
      if (!daemonProc.killed) {
        daemonProc.kill('SIGKILL');
      }
    }
    if (mockLlmServer) {
      await new Promise<void>((resolve) => mockLlmServer!.close(() => resolve()));
    }
    if (tempDataDir && fs.existsSync(tempDataDir)) {
      fs.rmSync(tempDataDir, { recursive: true, force: true });
    }
  });

  test('Online Guest enjoys personal player + AI Chat parity + one-time room token claim while isolated from Host/Desktop', async ({
    browser,
  }) => {
    test.setTimeout(60_000);

    // 1. Verify Guest HTTP RBAC: insert_stream_track allowed, host mutations strictly forbidden
    const guestInsert = await apiCall(guestToken, 'insert_stream_track', {
      track: {
        video_id: 'kJQP7kiw5Fk',
        title: 'Guest Streamed Ballad',
        artist: 'Guest Artist',
        duration: 180,
        thumbnail_url: '',
      },
    });
    expect(guestInsert.ok).toBe(true);

    const guestPlaylistAttempt = await apiCall(guestToken, 'create_playlist', {
      name: 'Should Fail',
    });
    expect([400, 403]).toContain(guestPlaylistAttempt.status);
    const playlistCodes = (guestPlaylistAttempt.data?.errors ?? []).map(
      (e: any) => e?.extensions?.code,
    );
    expect(
      playlistCodes.some((c: unknown) => c === 'GAP_UNKNOWN_FIELD' || c === 'GAP_FORBIDDEN'),
    ).toBe(true);

    const guestPublishAttempt = await apiCall(guestToken, 'publish_playback_state', {
      snapshot: {
        device_id: 'guest-spoof',
        device_name: 'Spoof',
        track: null,
        position_seconds: 0,
        duration_seconds: 0,
        is_playing: true,
        volume: 100,
        shuffle: false,
        repeat_mode: 'off',
        updated_at: Math.floor(Date.now() / 1000),
      },
    });
    expect([400, 403]).toContain(guestPublishAttempt.status);
    const publishCodes = (guestPublishAttempt.data?.errors ?? []).map(
      (e: any) => e?.extensions?.code,
    );
    expect(
      publishCodes.some((c: unknown) => c === 'GAP_UNKNOWN_FIELD' || c === 'GAP_FORBIDDEN'),
    ).toBe(true);

    // Create an Admin chat session so we can prove Guest cannot read/delete Admin's session
    const adminChatRes = await apiCall(adminToken, 'agent_chat', {
      prompt: 'Xin chào admin',
      sessionId: 'admin-private-session-1',
      deviceId: 'admin-web-browser-1',
    });
    expect(adminChatRes.ok, `adminChatRes failed: ${JSON.stringify(adminChatRes.data)}`).toBe(true);

    const guestDeleteAdminChat = await apiCall(guestToken, 'delete_chat_session', {
      sessionId: 'admin-private-session-1',
      deviceId: 'guest-e2e-personal-1',
    });
    expect(guestDeleteAdminChat.ok).toBe(false);

    // 2. Open Guest Browser Context on wide desktop viewport (OmniContextPane visible)
    const guestCtx = await browser.newContext({ viewport: { width: 1360, height: 860 } });
    const guestPage = await guestCtx.newPage();
    const guestDevId = 'guest-e2e-personal-1';

    await guestPage.addInitScript((devId: string) => {
      localStorage.setItem('omni_tour_completed', 'true');
      localStorage.setItem('omni_locale', 'vi');
      localStorage.setItem('omni_language', 'vi');
      localStorage.setItem('omni_device_id', devId);
      localStorage.setItem('omni_device_name', 'Khách Online Bàn 9');
    }, guestDevId);

    await guestPage.goto(`${DAEMON_BASE}/?token=${encodeURIComponent(guestToken)}`);
    await expect(guestPage.locator('.app-shell')).toBeVisible({ timeout: 15_000 });

    // 3. Guest uses ContextMenu ("Thêm vào hàng đợi") on Library track for personal player
    await guestPage.getByTestId('nav-library').click();
    const firstRow = guestPage.locator('.track-row:not(.track-head)').first();
    await expect(firstRow).toBeVisible();
    await firstRow.click({ button: 'right' });
    const contextMenu = guestPage.locator('[role="menu"]');
    await expect(contextMenu).toBeVisible();
    // Guest should see Play Next / Add to Queue, and NOT Delete Track
    await expect(contextMenu).toContainText('Phát tiếp theo');
    await expect(contextMenu).not.toContainText('Xoá khỏi thư viện');
    await guestPage.keyboard.press('Escape');

    // 4. Guest uses AI Chat to apply personal EQ preset ("Chỉnh EQ Acoustic")
    recordedLlmCalls.length = 0;
    const chatTextarea = guestPage.locator('.context-pane .chat-input-wrapper textarea');
    await expect(chatTextarea).toBeVisible();
    await chatTextarea.fill('Chỉnh EQ Acoustic');
    await chatTextarea.press('Enter');

    await expect(guestPage.locator('.context-pane .chat-messages')).toContainText(
      'Đã thực hiện xong',
      { timeout: 15_000 },
    );
    await expect(guestPage.locator('.context-pane .chat-messages')).toContainText('Acoustic');

    // Verify GAP meta-tools exposed to online Guest enforce Cedar guest boundaries
    // (excludes gap_task per Rule 13) and never expose host-destructive operations in schema discovery.
    expect(recordedLlmCalls.length).toBeGreaterThanOrEqual(1);
    const guestOfferedTools = recordedLlmCalls[0].toolNames;
    expect(guestOfferedTools).toContain('gap_search');
    expect(guestOfferedTools).toContain('gap_describe');
    expect(guestOfferedTools).toContain('gap_query');
    expect(guestOfferedTools).toContain('gap_mutate');
    expect(guestOfferedTools).not.toContain('gap_task');
    const schemaSection = recordedLlmCalls[0].systemPrompt.split('[GAP_RELEVANT_SCHEMA')[1] || '';
    expect(schemaSection.length).toBeGreaterThan(0);
    expect(schemaSection).not.toContain('deleteTrack');
    expect(schemaSection).not.toContain('downloadYoutube');
    expect(schemaSection).not.toContain('createPlaylist');

    // Verify Desktop/Host PlaybackSyncState was NOT mutated by Guest's personal actions
    const hostPlaybackState = await apiCall(adminToken, 'get_playback_state');
    expect(hostPlaybackState.data).toBeNull();

    // 5. Guest uses AI Chat to create a Room ("Tạo phòng AI Bàn 9") and auto-claims one-time member_token via room_heartbeat!
    await chatTextarea.fill('Tạo phòng AI Bàn 9');
    await chatTextarea.press('Enter');

    await expect(guestPage.locator('.context-pane .chat-messages')).toContainText(
      'Phòng AI Bàn 9',
      { timeout: 15_000 },
    );

    // Wait for handleAgentRoomAction -> room_heartbeat token grant claim to populate localStorage
    await expect
      .poll(
        async () => {
          const map = await guestPage.evaluate(() =>
            JSON.parse(localStorage.getItem('omni_room_member_tokens') || '{}'),
          );
          return Object.keys(map).length;
        },
        { timeout: 10_000 },
      )
      .toBeGreaterThan(0);

    // Verify Guest is now active Owner of "Phòng AI Bàn 9" and can add a track to the room queue!
    const roomListRes = await apiCall(guestToken, 'room_list');
    const aiRoom = (roomListRes.data as any[]).find((r) => r.name === 'Phòng AI Bàn 9');
    expect(aiRoom?.id).toBeTruthy();

    const claimedMemberTok = await guestPage.evaluate(
      (rid) => JSON.parse(localStorage.getItem('omni_room_member_tokens') || '{}')[rid] || '',
      aiRoom.id,
    );
    expect(claimedMemberTok.length).toBeGreaterThan(10);

    const guestQueueAdd = await apiCall(guestToken, 'room_queue_add', {
      roomId: aiRoom.id,
      deviceId: guestDevId,
      memberToken: claimedMemberTok,
      trackId: seededTrack1Id,
    });
    expect(guestQueueAdd.ok).toBe(true);

    // 6. Guest deletes their own AI Chat session via UI button
    const deleteChatBtn = guestPage.locator('.context-pane .chat-toolbar-actions .chat-icon-btn.danger');
    await expect(deleteChatBtn).toBeVisible();
    await deleteChatBtn.click();
    // Confirm dialog if shown
    const confirmBtn = guestPage.locator('[role="alertdialog"] .confirm-actions .btn-primary');
    const dialogShown = await confirmBtn
      .waitFor({ state: 'visible', timeout: 3000 })
      .then(() => true)
      .catch(() => false);
    if (dialogShown) {
      await confirmBtn.click();
    }
    await expect(guestPage.locator('.context-pane .chat-bubble')).toHaveCount(0, {
      timeout: 8000,
    });

    // Cleanup AI room
    await apiCall(guestToken, 'room_delete', {
      roomId: aiRoom.id,
      deviceId: guestDevId,
      memberToken: claimedMemberTok,
    });
    await guestCtx.close();
  });

  test('Private Patron Room: Guest Report -> Admin Password Bypass -> Non-Interference -> Verified Dissolution', async ({
    browser,
  }) => {
    test.setTimeout(60_000);

    const patron1Ctx = await browser.newContext({ viewport: { width: 1280, height: 820 } });
    const patron2Ctx = await browser.newContext({ viewport: { width: 1280, height: 820 } });
    const adminCtx = await browser.newContext({ viewport: { width: 1280, height: 820 } });

    const patron1Page = await patron1Ctx.newPage();
    const patron2Page = await patron2Ctx.newPage();
    const adminPage = await adminCtx.newPage();

    const patron1Dev = `patron-owner-${Date.now()}`;
    const patron2Dev = `patron-reporter-${Date.now()}`;
    const adminDev = `admin-moderator-${Date.now()}`;

    for (const [pg, devId, devName] of [
      [patron1Page, patron1Dev, 'Khách Chủ Phòng VIP'],
      [patron2Page, patron2Dev, 'Khách Bàn Bên'],
      [adminPage, adminDev, 'Quản Lý Quán'],
    ] as const) {
      await pg.addInitScript(
        ([id, name]) => {
          localStorage.setItem('omni_tour_completed', 'true');
          localStorage.setItem('omni_locale', 'vi');
          localStorage.setItem('omni_language', 'vi');
          localStorage.setItem('omni_device_id', id);
          localStorage.setItem('omni_device_name', name);
        },
        [devId, devName],
      );
    }

    await patron1Page.goto(`${DAEMON_BASE}/?token=${encodeURIComponent(guestToken)}`);
    await patron2Page.goto(`${DAEMON_BASE}/?token=${encodeURIComponent(guestToken)}`);
    await adminPage.goto(`${DAEMON_BASE}/?token=${encodeURIComponent(adminToken)}`);

    await expect(patron1Page.locator('.app-shell')).toBeVisible({ timeout: 15_000 });
    await expect(patron2Page.locator('.app-shell')).toBeVisible({ timeout: 15_000 });
    await expect(adminPage.locator('.app-shell')).toBeVisible({ timeout: 15_000 });

    // 1. Patron 1 creates a Private Password-Protected Room via API and opens it in UI
    const privCreate = await apiCall(guestToken, 'room_create', {
      name: 'Phòng Riêng Bàn 12',
      description: 'Nhóm bạn tự nghe',
      visibility: 'private',
      password: 'secret-password-12',
      playbackMode: 'sync',
      ownerDeviceId: patron1Dev,
      ownerName: 'Khách Chủ Phòng VIP',
    });
    expect(privCreate.ok).toBe(true);
    const privRoomId = privCreate.data.meta.id as string;
    const patron1MemTok = privCreate.data.member_token as string;
    expect(privRoomId).toBeTruthy();

    await patron1Page.evaluate(
      ([rid, mtok]) => {
        const m = JSON.parse(localStorage.getItem('omni_room_member_tokens') || '{}');
        m[rid] = mtok;
        localStorage.setItem('omni_room_member_tokens', JSON.stringify(m));
      },
      [privRoomId, patron1MemTok],
    );

    // Add a track and start playback as Patron 1 (Owner)
    await apiCall(guestToken, 'room_queue_add', {
      roomId: privRoomId,
      deviceId: patron1Dev,
      memberToken: patron1MemTok,
      trackId: seededTrack2Id,
    });
    await apiCall(guestToken, 'room_play', {
      roomId: privRoomId,
      deviceId: patron1Dev,
      memberToken: patron1MemTok,
    });

    // 2. Patron 2 joins the Private Room using the password in UI, then submits a Report via <dialog>!
    await patron2Page.getByTestId('nav-rooms').click();
    const p2Card = patron2Page.locator('.room-card', { hasText: 'Phòng Riêng Bàn 12' });
    await expect(p2Card).toBeVisible({ timeout: 10_000 });
    await p2Card.locator('button').last().click();

    // Patron 2 MUST be prompted for the private room password
    const pwdInput = patron2Page.locator('input[type="password"]');
    await expect(pwdInput).toBeVisible();
    await pwdInput.fill('secret-password-12');
    await patron2Page.locator('[role="dialog"] button[type="submit"]').click();
    await expect(patron2Page.locator('.room-view')).toBeVisible({ timeout: 10_000 });

    // Patron 2 clicks Report Room button -> native <dialog> opens -> submits reason
    await patron2Page.getByTestId('report-room-btn').click();
    const reportDialog = patron2Page.getByTestId('report-room-dialog');
    await expect(reportDialog).toBeVisible();
    await reportDialog.locator('#report-room-reason').fill('Phát nội dung phản cảm âm lượng lớn');
    await patron2Page.getByTestId('submit-room-report-btn').click();
    await expect(reportDialog).toBeHidden();

    // 3. Verify Admin CANNOT dissolve the patron room BEFORE joining to verify!
    const prematureDissolve = await apiCall(adminToken, 'room_delete', {
      roomId: privRoomId,
      deviceId: adminDev,
      adminBypass: true,
      reason: 'Chưa vào kiểm tra',
    });
    expect(prematureDissolve.ok).toBe(false);
    expect(JSON.stringify(prematureDissolve.data)).toContain(
      'Admin must join the room to verify content before dissolving it',
    );

    // 4. Admin opens RoomsView -> sees Report Badge -> clicks "Vào kiểm tra" -> bypasses Private Password!
    await adminPage.getByTestId('nav-rooms').click();
    const adminCard = adminPage.locator('.room-card', { hasText: 'Phòng Riêng Bàn 12' });
    await expect(adminCard).toBeVisible({ timeout: 10_000 });
    await expect(adminCard.getByTestId('room-card-report-badge')).toContainText('1');

    // Click Join ("Vào kiểm tra") — NO password modal should appear for Admin!
    await adminCard.locator('button').last().click();
    await expect(adminPage.locator('input[type="password"]')).toHaveCount(0);
    await expect(adminPage.locator('.room-view')).toBeVisible({ timeout: 10_000 });

    // 5. Verify Non-Interference: Admin joined as Listener, transport play/pause button is disabled, and room_pause over HTTP fails!
    await expect(adminPage.locator('.room-view .role-badge.listener')).toBeVisible();
    await expect(adminPage.locator('.room-view .play-btn')).toBeDisabled();

    const adminMemTok = await adminPage.evaluate(
      (rid) => JSON.parse(localStorage.getItem('omni_room_member_tokens') || '{}')[rid] || '',
      privRoomId,
    );
    const adminInterfereAttempt = await apiCall(adminToken, 'room_pause', {
      roomId: privRoomId,
      deviceId: adminDev,
      memberToken: adminMemTok,
    });
    expect(adminInterfereAttempt.ok).toBe(false);

    // 6. Verify Moderation Banner displays Patron 2's report, and Admin dissolves room after verification!
    const modBanner = adminPage.getByTestId('admin-moderation-banner');
    await expect(modBanner).toBeVisible();
    await expect(modBanner).toContainText('Phát nội dung phản cảm âm lượng lớn');

    await adminPage.getByTestId('admin-dissolve-room-btn').click();
    const confirmModalBtn = adminPage.locator('[role="alertdialog"] .confirm-actions .btn-primary');
    await expect(confirmModalBtn).toBeVisible();
    await confirmModalBtn.click();

    // Room is dissolved: Admin and Patron 2 are both evicted from RoomView, and room_list no longer contains it
    await expect(adminPage.locator('.room-view')).toHaveCount(0, { timeout: 10_000 });
    await expect(patron2Page.locator('.room-view')).toHaveCount(0, { timeout: 10_000 });

    const listAfter = await apiCall(adminToken, 'room_list');
    expect((listAfter.data as any[]).some((r) => r.id === privRoomId)).toBe(false);

    await patron1Ctx.close();
    await patron2Ctx.close();
    await adminCtx.close();
  });

  test('Café Pinned Room: Admin retains full high-level authority across any Admin device', async () => {
    const cafeCreate = await apiCall(adminToken, 'room_create', {
      name: 'Không Gian Acoustic Tầng 1',
      description: 'Phòng nhạc chính thức của quán',
      visibility: 'public',
      playbackMode: 'sync',
      isPinned: true,
      ownerDeviceId: 'cafe-main-counter',
      ownerName: 'Quầy Thu Ngân',
    });
    expect(cafeCreate.ok).toBe(true);
    const cafeRoomId = cafeCreate.data.meta.id as string;
    expect(cafeCreate.data.meta.is_pinned).toBe(true);

    try {
      // A different Admin browser/device ("admin-manager-ipad") can directly manage queue, transport & settings on the Café's pinned room!
      const qAdd = await apiCall(adminToken, 'room_queue_add', {
        roomId: cafeRoomId,
        deviceId: 'admin-manager-ipad',
        trackId: seededTrack1Id,
      });
      expect(qAdd.ok).toBe(true);

      const playRes = await apiCall(adminToken, 'room_play', {
        roomId: cafeRoomId,
        deviceId: 'admin-manager-ipad',
      });
      expect(playRes.ok).toBe(true);

      const updateRes = await apiCall(adminToken, 'room_update', {
        roomId: cafeRoomId,
        deviceId: 'admin-manager-ipad',
        description: 'Cập nhật bởi quản lý ca tối',
      });
      expect(updateRes.ok).toBe(true);

      // Meanwhile, Guests cannot report the Café's own pinned room
      const reportPinnedAttempt = await apiCall(guestToken, 'room_report', {
        roomId: cafeRoomId,
        deviceId: 'guest-patron-x',
        reason: 'Thử report phòng của quán',
      });
      expect(reportPinnedAttempt.ok).toBe(false);
    } finally {
      await apiCall(adminToken, 'room_delete', {
        roomId: cafeRoomId,
        deviceId: 'admin-manager-ipad',
        adminBypass: true,
      });
    }
  });
});
