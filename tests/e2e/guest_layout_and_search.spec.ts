import { test, expect, type Page } from '@playwright/test'

function createSilentWavBuffer(durationSecs = 6, sampleRate = 22050): Buffer {
  const numChannels = 1
  const bitsPerSample = 16
  const numSamples = durationSecs * sampleRate
  const dataSize = numSamples * numChannels * (bitsPerSample / 8)
  const buf = Buffer.alloc(44 + dataSize)
  buf.write('RIFF', 0)
  buf.writeUInt32LE(36 + dataSize, 4)
  buf.write('WAVE', 8)
  buf.write('fmt ', 12)
  buf.writeUInt32LE(16, 16)
  buf.writeUInt16LE(1, 20)
  buf.writeUInt16LE(numChannels, 22)
  buf.writeUInt32LE(sampleRate, 24)
  buf.writeUInt32LE(sampleRate * numChannels * (bitsPerSample / 8), 28)
  buf.writeUInt16LE(numChannels * (bitsPerSample / 8), 32)
  buf.writeUInt16LE(bitsPerSample, 34)
  buf.write('data', 36)
  buf.writeUInt32LE(dataSize, 40)
  return buf
}

function buildSampleLyrics(): { syncedLyrics: string; plainLyrics: string } {
  const sample = [
    "Although loneliness has always been a friend of mine",
    "I'm leavin' my life in your hands",
    "People say I'm crazy and that I am blind",
    "Risking it all in a glance",
    "And how you got me blind is still a mystery",
    "I can't get you out of my head",
    "Don't care what is written in your history",
    "As long as you're here with me",
    "I don't care who you are",
    "Where you're from",
    "What you did",
    "As long as you love me",
    "Who you are",
    "Where you're from",
    "Don't care what you did",
    "As long as you love me",
    "Every little thing that you have said and done",
    "Feels like it's deep within me",
    "Doesn't really matter if you're on the run",
    "It seems like we're meant to be",
    "What you did, as long as you love me",
    "Who you are (who you are)",
    "Where you're from (where you're from)",
    "Don't care what you did (yeah-eh-eh)",
    "As long as you love me (as long as you love me)",
    "Who you are (who you are)",
    "Where you're from, what you did",
    "As long as you love me",
    "Who you are (who you are)",
    "Where you're from (where you're from)",
    "As long as you love me",
  ]
  const synced = sample.map((line, i) => {
    const secs = i * 0.15
    const mm = String(Math.floor(secs / 60)).padStart(2, '0')
    const ss = (secs % 60).toFixed(2).padStart(5, '0')
    return `[${mm}:${ss}] ${line}`
  })
  return {
    syncedLyrics: synced.join('\n'),
    plainLyrics: sample.join('\n'),
  }
}

async function setupGuestMockApi(
  page: Page,
  opts: {
    roomId: string
    failGlobalSearch: () => boolean
    recordedCommands: Array<{ cmd: string; args: Record<string, any> }>
    httpErrors: Array<{ cmd: string; status: number }>
  },
) {
  const lyricsPayload = buildSampleLyrics()
  const playingTrack = {
    id: 'yt_aslong11',
    title: 'Backstreet Boys - As Long As You Love Me (Official HD Video)',
    artist: 'Backstreet Boys',
    album: 'YouTube',
    duration: 218,
    cover_url: '',
    file_path: 'yt:4fndeDfaWCg',
    source_type: 'stream',
    video_id: '4fndeDfaWCg',
  }

  const nowSec = Math.floor(Date.now() / 1000)
  const roomState = {
    meta: {
      id: opts.roomId,
      name: 'Mike',
      description: 'Phong test khach',
      owner_device_id: 'host-dev',
      owner_name: 'Host',
      visibility: 'public',
      playback_mode: 'sync',
      repeat_mode: 'off',
      max_members: 20,
      created_at: nowSec - 60,
      is_pinned: false,
      request_policy: 'approval',
      sync_volume: false,
    },
    members: {
      'host-dev': {
        device_id: 'host-dev',
        device_name: 'Host',
        role: 'owner',
        joined_at: nowSec - 60,
        last_seen_at: nowSec,
      },
      'guest-dev': {
        device_id: 'guest-dev',
        device_name: 'Guest',
        role: 'listener',
        joined_at: nowSec,
        last_seen_at: nowSec,
      },
    } as Record<string, any>,
    queue: [
      {
        id: 'qi-1',
        track: playingTrack,
        added_by_device_id: 'host-dev',
        added_by_name: 'Host',
        added_at: nowSec - 30,
      },
    ],
    requests: [],
    playback: {
      current_index: 0,
      track: playingTrack,
      is_playing: true,
      position_seconds: 3.6,
      duration_seconds: 6,
      volume: 80,
      updated_at: nowSec,
      sequence: 1,
    },
  }

  const silentWav = createSilentWavBuffer(6)
  await page.route((url) => url.pathname === '/api/stream' || url.pathname === '/api/file', async (route) => {
    await route.fulfill({
      status: 200,
      contentType: 'audio/wav',
      headers: {
        'Accept-Ranges': 'bytes',
        'Content-Length': String(silentWav.length),
      },
      body: silentWav,
    })
  })

  await page.route('**/api/events**', async (route) => {
    await route.fulfill({
      status: 200,
      contentType: 'text/event-stream',
      body: ': ok\n\n',
    })
  })

  const handleGuestCommand = async (
    route: import('@playwright/test').Route,
    cmd: string,
    args: Record<string, any>,
    isGraphql: boolean,
  ) => {
    opts.recordedCommands.push({ cmd, args })

    const jsonOk = async (body: unknown) => {
      await route.fulfill({
        status: 200,
        contentType: 'application/json',
        body: JSON.stringify(isGraphql ? { data: { res: body }, errors: [] } : body),
      })
    }

    const jsonErr = async (status: number, message: string) => {
      await route.fulfill({
        status,
        contentType: 'application/json',
        body: JSON.stringify(
          isGraphql
            ? {
                data: null,
                errors: [
                  {
                    message,
                    extensions: {
                      code: status === 403 ? 'GAP_FORBIDDEN' : 'GAP_INTERNAL',
                    },
                  },
                ],
              }
            : { error: message },
        ),
      })
    }

    if (cmd === 'publish_playback_state') {
      opts.httpErrors.push({ cmd, status: 403 })
      await jsonErr(
        403,
        "command 'publish_playback_state' requires 'playback' permission, have 'read'",
      )
      return
    }

    if (cmd === 'get_auth_info') {
      // Delay slightly so boot-order commands race with get_auth_info like on real LAN
      await new Promise((r) => setTimeout(r, 120))
      await jsonOk({ permission: 'read', is_guest: true })
      return
    }
    if (cmd === 'get_tracks') {
      await jsonOk([playingTrack])
      return
    }
    if (
      cmd === 'get_playlists' ||
      cmd === 'get_albums' ||
      cmd === 'get_artists' ||
      cmd === 'get_favorites' ||
      cmd === 'get_favorite_tracks' ||
      cmd === 'get_genres' ||
      cmd === 'get_playback_history' ||
      cmd === 'get_eq_presets' ||
      cmd === 'get_daily_mix' ||
      cmd === 'get_focus_space' ||
      cmd === 'get_workout_space' ||
      cmd === 'get_relax_space'
    ) {
      await jsonOk([])
      return
    }
    if (cmd === 'get_settings' || cmd === 'get_agent_settings') {
      await jsonOk({ lan_access: true, guest_access_enabled: true })
      return
    }
    if (cmd === 'get_ai_analysis') {
      await jsonOk({
        track_id: playingTrack.id,
        mood: 'Nostalgic Pop',
        energy: 78,
        summary: 'Ca khúc pop ballad thập niên 90 kinh điển của Backstreet Boys.',
        context: 'Phát hành năm 1997 trong album Backstreet’s Back.',
      })
      return
    }
    if (
      cmd === 'get_chat_sessions' ||
      cmd === 'list_chat_sessions' ||
      cmd === 'get_chat_history' ||
      cmd === 'get_chat_session' ||
      cmd === 'get_chat_memories' ||
      cmd === 'get_agent_memories'
    ) {
      await jsonOk([])
      return
    }
    if (cmd === 'get_stream_url') {
      await jsonOk({ url: '/mock-silent.wav', direct_url: '' })
      return
    }
    if (cmd === 'fetch_lyrics') {
      await jsonOk(lyricsPayload)
      return
    }
    if (cmd === 'room_list') {
      await jsonOk([roomState.meta])
      return
    }
    if (cmd === 'room_list_presets') {
      await jsonOk([])
      return
    }
    if (cmd === 'room_join') {
      const joinedDevId = String(args.deviceId || args.device_id || 'guest-dev')
      roomState.members[joinedDevId] = {
        device_id: joinedDevId,
        device_name: String(args.deviceName || args.device_name || 'Guest'),
        role: 'listener',
        joined_at: nowSec,
        last_seen_at: nowSec,
      }
      await jsonOk({
        room: roomState,
        role: 'listener',
        member_token: 'mock-member-token',
      })
      return
    }
    if (cmd === 'room_get_state' || cmd === 'room_get') {
      await jsonOk(roomState)
      return
    }
    if (cmd === 'room_request_list') {
      await jsonOk([])
      return
    }
    if (cmd === 'get_playback_state') {
      await jsonOk(null)
      return
    }
    if (cmd === 'room_heartbeat') {
      await jsonOk(null)
      return
    }
    if (cmd === 'global_search') {
      if (opts.failGlobalSearch()) {
        opts.httpErrors.push({ cmd, status: 500 })
        await jsonErr(500, 'YouTube search unavailable: timed out')
        return
      }
      await jsonOk({
        library_tracks: [],
        youtube_tracks: [
          {
            id: 'yt_chucbe1',
            title: 'Chúc Bé Ngủ Ngon - Nhạc Ru Ngủ Hay Nhất',
            artist: 'Thiếu Nhi Channel',
            album: 'YouTube',
            duration: 185,
            cover_url: '',
            file_path: 'yt:dQw4w9WgXcQ',
            source_type: 'stream',
            video_id: 'dQw4w9WgXcQ',
          },
        ],
      })
      return
    }

    await jsonOk({})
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
    await handleGuestCommand(route, cmd, args, true)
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
    await handleGuestCommand(route, cmd, args, false)
  })
}

test.describe('Guest Web Client Layout Containment & Request Song Search', () => {
  test('never shifts .app-body on Lyrics scroll, skips guest publish_playback_state 403, and surfaces Retry on YouTube error', async ({
    page,
  }) => {
    await page.setViewportSize({ width: 1440, height: 820 })
    let failSearch = true
    const recordedCommands: Array<{ cmd: string; args: Record<string, any> }> = []
    const httpErrors: Array<{ cmd: string; status: number }> = []

    await setupGuestMockApi(page, {
      roomId: 'room-guest-e2e',
      failGlobalSearch: () => failSearch,
      recordedCommands,
      httpErrors,
    })

    await page.goto('/?token=guest-token-e2e&room=room-guest-e2e')
    await expect(page.getByRole('heading', { name: 'Mike' })).toBeVisible({ timeout: 10_000 })

    // 1. Navigating to Lyrics & letting active synced line scroll MUST NOT shift .app-body or detach from .player-bar
    await page.locator('[data-testid="nav-lyrics"]').click()
    await expect(page.locator('.lyrics-container .synced-lyrics .active')).toBeVisible({ timeout: 8_000 })
    await page.locator('.chat-input-wrapper textarea').first().focus()
    await expect
      .poll(
        () =>
          page.evaluate(
            () => (document.querySelector('.lyrics-container .content') as HTMLElement | null)?.scrollTop ?? 0,
          ),
        { timeout: 5_000 },
      )
      .toBeGreaterThan(0)

    const metrics = await page.evaluate(() => {
      const appBody = document.querySelector('.app-body') as HTMLElement
      const appShell = document.querySelector('.app-shell') as HTMLElement
      const appMain = document.querySelector('.app-main') as HTMLElement
      const playerBar = document.querySelector('.player-bar') as HTMLElement
      const lyricsHeader = document.querySelector('.lyrics-container h1') as HTMLElement
      const lyricsContent = document.querySelector('.lyrics-container .content') as HTMLElement
      const contextPane = document.querySelector('.context-pane') as HTMLElement | null
      const coverPlaceholder = document.querySelector('.context-pane .cover-placeholder, .context-pane .large-cover') as HTMLElement | null

      const bodyRect = appBody.getBoundingClientRect()
      const playerRect = playerBar.getBoundingClientRect()
      const h1Rect = lyricsHeader.getBoundingClientRect()
      const ctxRect = contextPane?.getBoundingClientRect() ?? null
      const coverRect = coverPlaceholder?.getBoundingClientRect() ?? null

      return {
        htmlScrollTop: document.documentElement.scrollTop,
        bodyScrollTop: document.body.scrollTop,
        appShellScrollTop: appShell.scrollTop,
        appBodyScrollTop: appBody.scrollTop,
        appMainScrollTop: appMain.scrollTop,
        lyricsContentScrollTop: lyricsContent.scrollTop,
        gapBetweenBodyAndPlayerBar: Math.abs(playerRect.top - bodyRect.bottom),
        lyricsHeaderTop: h1Rect.top,
        contextPaneGapAbovePlayerBar: ctxRect ? Math.abs(playerRect.top - ctxRect.bottom) : 0,
        coverHeight: coverRect ? coverRect.height : 0,
      }
    })

    expect(metrics.htmlScrollTop).toBe(0)
    expect(metrics.bodyScrollTop).toBe(0)
    expect(metrics.appShellScrollTop).toBe(0)
    expect(metrics.appBodyScrollTop).toBe(0)
    expect(metrics.appMainScrollTop).toBe(0)
    expect(metrics.lyricsContentScrollTop).toBeGreaterThan(0)
    expect(metrics.gapBetweenBodyAndPlayerBar).toBeLessThanOrEqual(1)
    expect(metrics.contextPaneGapAbovePlayerBar).toBeLessThanOrEqual(1)
    expect(metrics.lyricsHeaderTop).toBeGreaterThanOrEqual(0)
    expect(metrics.coverHeight).toBeLessThanOrEqual(225)

    // Zero publish_playback_state 403s must have been issued by read-only guest during boot
    expect(recordedCommands.filter((c) => c.cmd === 'publish_playback_state')).toEqual([])
    expect(httpErrors.filter((e) => e.cmd === 'publish_playback_state')).toEqual([])

    // 2. Request Song modal -> YouTube error displays error banner + Retry (never false "No matching songs found")
    await page.locator('[data-testid="nav-rooms"]').click()
    await page.locator('button.tab-btn', { hasText: /Đề xuất|Requests|点歌/i }).first().click()
    await page.locator('.requests-section button.btn-primary').first().click()
    await page.locator('[data-testid="room-request-source-youtube"]').click()

    const searchInput = page.locator('[data-testid="room-request-song-search-input"]')
    await searchInput.fill('chúc bé ngủ ngon')

    await expect(page.locator('[data-testid="room-request-error"]')).toBeVisible({ timeout: 6_000 })
    await expect(page.locator('.modal .picker-empty')).toHaveCount(0)

    // 3. Recover backend search and click Retry -> displays results cleanly
    failSearch = false
    await page.locator('[data-testid="room-request-retry"]').click()
    await expect(page.getByText('Chúc Bé Ngủ Ngon - Nhạc Ru Ngủ Hay Nhất')).toBeVisible({ timeout: 6_000 })
    await expect(page.locator('[data-testid="room-request-error"]')).toHaveCount(0)
  })
})
