import { test, expect, webkit, type Page } from '@playwright/test'

const UUID_V4_RE = /^[0-9a-f]{8}-[0-9a-f]{4}-4[0-9a-f]{3}-[89ab][0-9a-f]{3}-[0-9a-f]{12}$/

interface MockOptions {
  roomId: string
  roomName: string
  isServerUp: () => boolean
}

async function simulateNonSecureLanContext(page: Page) {
  await page.addInitScript(() => {
    try {
      delete (Crypto.prototype as any).randomUUID
    } catch {
      // ignore if non-configurable
    }
    try {
      Object.defineProperty(window.crypto, 'randomUUID', {
        value: undefined,
        configurable: true,
      })
    } catch {
      // ignore if non-configurable
    }
    try {
      Object.defineProperty(window, 'isSecureContext', {
        value: false,
        configurable: true,
      })
    } catch {
      // ignore if non-configurable
    }
  })
}

async function installMockLanApi(page: Page, opts: MockOptions) {
  await page.route('**/api/events**', async (route) => {
    if (!opts.isServerUp()) {
      await route.abort('failed')
      return
    }
    await route.fulfill({
      status: 200,
      contentType: 'text/event-stream',
      body: ': ok\n\n',
    })
  })

  const handleLanCommand = async (
    route: import('@playwright/test').Route,
    cmd: string,
    args: Record<string, any>,
    isGraphql: boolean,
  ) => {
    if (!opts.isServerUp()) {
      await route.abort('failed')
      return
    }

    const nowSec = Math.floor(Date.now() / 1000)
    const roomMeta = {
      id: opts.roomId,
      name: opts.roomName,
      description: 'Non-secure HTTP LAN test room',
      visibility: 'public',
      has_password: false,
      owner_device_id: 'host-desktop-1',
      owner_name: 'Host Mac',
      cover_url: '',
      max_members: 0,
      playback_mode: 'sync',
      created_at: nowSec - 60,
      is_pinned: true,
      repeat_mode: 'off',
      request_policy: 'approval',
      sync_volume: false,
      member_count: 2,
      report_count: 0,
    }
    const roomData = {
      meta: roomMeta,
      members: {
        'host-desktop-1': {
          device_id: 'host-desktop-1',
          device_name: 'Host Mac',
          role: 'owner',
          joined_at: nowSec - 60,
          last_seen_at: nowSec,
        },
        ...(args.deviceId || args.device_id
          ? {
              [String(args.deviceId || args.device_id)]: {
                device_id: String(args.deviceId || args.device_id),
                device_name: String(args.deviceName || args.device_name || 'Guest Browser'),
                role: 'listener',
                joined_at: nowSec,
                last_seen_at: nowSec,
              },
            }
          : {}),
      },
      playback: {
        track: null,
        position_seconds: 0,
        is_playing: false,
        volume: 80,
        queue: [],
      },
      requests: [],
      reports: [],
    }

    const respond = (data: unknown) =>
      route.fulfill({
        status: 200,
        contentType: 'application/json',
        body: JSON.stringify(isGraphql ? { data: { res: data }, errors: [] } : data),
      })

    switch (cmd) {
      case 'get_auth_info':
        return respond({
          permission: 'read',
          is_guest: true,
          can_write: false,
          can_playback: false,
          guest_access_enabled: true,
        })
      case 'room_list':
        return respond([roomMeta])
      case 'room_join':
      case 'room_get':
      case 'room_heartbeat':
        return respond(roomData)
      case 'get_tracks':
      case 'get_playlists':
      case 'get_favorites':
      case 'get_favorite_tracks':
      case 'get_play_history':
      case 'get_playback_history':
      case 'get_folders':
      case 'get_library_folders':
      case 'list_eq_presets':
      case 'get_eq_presets':
      case 'list_chat_sessions':
      case 'get_agent_memories':
      case 'room_request_list':
        return respond([])
      case 'get_all_settings':
      case 'get_agent_settings':
        return respond({})
      case 'get_playback_state':
        return respond(null)
      default:
        return respond(null)
    }
  }

  await page.route('**/graphql**', async (route) => {
    const reqUrl = new URL(route.request().url())
    let body: Record<string, any> = {}
    try {
      body = route.request().postDataJSON() || {}
    } catch {
      body = {}
    }
    const cmd = String(reqUrl.searchParams.get('op') || body.operationName || '').trim()
    const args = (body.variables && typeof body.variables === 'object' ? body.variables : {}) as Record<string, any>
    await handleLanCommand(route, cmd, args, true)
  })

  await page.route('**/api/command/**', async (route) => {
    const url = route.request().url()
    const cmd = decodeURIComponent(url.split('/api/command/')[1]?.split('?')[0] || '')
    let args: Record<string, any> = {}
    try {
      args = route.request().postDataJSON() || {}
    } catch {
      args = {}
    }
    await handleLanCommand(route, cmd, args, false)
  })
}

test.describe('LAN Guest Invite in Non-Secure HTTP Context', () => {
  test('joins invited room directly with empty storage and missing crypto.randomUUID (Chromium)', async ({
    page,
  }) => {
    const pageErrors: string[] = []
    page.on('pageerror', (err) => pageErrors.push(err.message))

    await simulateNonSecureLanContext(page)
    await installMockLanApi(page, {
      roomId: 'room-lan-1',
      roomName: 'Phòng Chung Test',
      isServerUp: () => true,
    })

    await page.goto('/?token=guest-lan-token&room=room-lan-1')
    await expect(page.locator('.app-shell')).toBeVisible({ timeout: 15_000 })

    // Verify simulation actually removed crypto.randomUUID
    const hasRandomUuid = await page.evaluate(() => typeof window.crypto?.randomUUID === 'function')
    expect(hasRandomUuid).toBe(false)

    // Lands straight inside the invited RoomView without onboarding or empty-home stall
    await expect(page.getByText('Phòng Chung Test')).toBeVisible({ timeout: 10_000 })
    await expect(page.locator('[data-testid="nav-rooms"]')).toHaveClass(/active/)
    await expect(page.locator('[data-testid="nav-download"]')).toHaveCount(0)

    // URL credentials must be stripped
    expect(page.url()).not.toContain('token=')
    expect(page.url()).not.toContain('room=')

    // Clicking "+" New Chat in OmniContextPane must generate a valid UUID v4 cleanly
    const initialChatId = await page.evaluate(() => localStorage.getItem('omni_chat_session_id'))
    expect(initialChatId).toMatch(UUID_V4_RE)

    const newChatBtn = page.locator('.context-pane .chat-toolbar-actions button.chat-icon-btn').first()
    await expect(newChatBtn).toBeVisible()
    await newChatBtn.click()

    const rotatedChatId = await page.evaluate(() => localStorage.getItem('omni_chat_session_id'))
    expect(rotatedChatId).toMatch(UUID_V4_RE)
    expect(rotatedChatId).not.toBe(initialChatId)

    expect(pageErrors).toEqual([])
  })

  test('stays on Rooms with Retry banner on network abort and recovers pending invite on Retry', async ({
    page,
  }) => {
    const pageErrors: string[] = []
    page.on('pageerror', (err) => pageErrors.push(err.message))

    let serverUp = false
    await simulateNonSecureLanContext(page)
    await installMockLanApi(page, {
      roomId: 'room-lan-retry',
      roomName: 'Phòng Retry Thành Công',
      isServerUp: () => serverUp,
    })

    await page.goto('/?token=guest-lan-token&room=room-lan-retry')
    await expect(page.locator('.app-shell')).toBeVisible({ timeout: 15_000 })

    // Even when backend calls fail on cold boot, guest is routed to Rooms (never Home empty state)
    // and Download admin nav item is never leaked prior to get_auth_info confirmation.
    await expect(page.locator('[data-testid="nav-rooms"]')).toHaveClass(/active/)
    await expect(page.locator('[data-testid="nav-download"]')).toHaveCount(0)

    const inviteAlert = page.locator('.rooms-view [role="alert"]')
    await expect(inviteAlert).toBeVisible({ timeout: 10_000 })

    // HomeView also distinguishes connection failure + Retry rather than "No tracks found"
    await page.locator('[data-testid="nav-home"]').click()
    const retryBtn = page.locator('.empty-state-box button.btn-secondary')
    await expect(retryBtn).toBeVisible({ timeout: 5_000 })

    // Recover host reachability and click Retry — preserved pendingRoomId auto-joins the room
    // (if sse-resync auto-recovers the pending invite just before the click lands, both paths succeed).
    serverUp = true
    await Promise.race([
      retryBtn.click({ timeout: 5_000 }).catch(() => {}),
      page.getByText('Phòng Retry Thành Công').waitFor({ state: 'visible', timeout: 10_000 }),
    ])

    await expect(page.getByText('Phòng Retry Thành Công')).toBeVisible({ timeout: 10_000 })
    await expect(page.locator('[data-testid="nav-download"]')).toHaveCount(0)
    expect(pageErrors).toEqual([])
  })

  test('joins invited room cleanly without crypto.randomUUID on WebKit engine', async ({
    baseURL,
  }) => {
    test.setTimeout(60_000)
    const browser = await webkit.launch({ channel: undefined })
    const context = await browser.newContext({ viewport: { width: 1360, height: 860 } })
    const page = await context.newPage()
    const pageErrors: string[] = []
    page.on('pageerror', (err) => pageErrors.push(err.message))

    try {
      await simulateNonSecureLanContext(page)
      await installMockLanApi(page, {
        roomId: 'room-webkit-1',
        roomName: 'Phòng WebKit Safari',
        isServerUp: () => true,
      })

      await page.goto(`${baseURL}/?token=guest-lan-token&room=room-webkit-1`)
      await expect(page.locator('.app-shell')).toBeVisible({ timeout: 15_000 })
      await expect(page.getByText('Phòng WebKit Safari')).toBeVisible({ timeout: 10_000 })
      await expect(page.locator('[data-testid="nav-download"]')).toHaveCount(0)

      const newChatBtn = page.locator('.context-pane .chat-toolbar-actions button.chat-icon-btn').first()
      await expect(newChatBtn).toBeVisible()
      await newChatBtn.click()

      const chatId = await page.evaluate(() => localStorage.getItem('omni_chat_session_id'))
      expect(chatId).toMatch(UUID_V4_RE)
      expect(pageErrors).toEqual([])
    } finally {
      await context.close()
      await browser.close()
    }
  })
})
