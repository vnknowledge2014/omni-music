// @vitest-environment jsdom
import { describe, it, expect, vi, beforeEach } from 'vitest'
import fs from 'node:fs'
import path from 'node:path'
import QRCode from 'qrcode'
import { sanitizeQrSvg } from '../lib/security'

const mockCall = vi.fn()

vi.mock('../lib/backend', async (importOriginal) => {
  const actual = await importOriginal<typeof import('../lib/backend')>()
  return {
    ...actual,
    call: (...args: any[]) => mockCall(...args),
    subscribe: () => Promise.resolve(() => {}),
    isTauri: () => true,
    fileUrl: (p: string) => `http://127.0.0.1:37711/api/file?path=${encodeURIComponent(p)}`,
    apiBaseUrl: () => 'http://127.0.0.1:37711',
    authToken: () => 'admin-secret-token',
    parseRoomIdFromInput: (raw: string) => {
      const trimmed = raw.trim()
      if (!trimmed) return null
      try {
        return new URL(trimmed).searchParams.get('room') || null
      } catch {
        return trimmed
      }
    },
  }
})

describe('RoomView Share QR Button & Exact Share Link Parity', () => {
  beforeEach(() => {
    mockCall.mockReset()
  })

  it('places room-qr-btn alongside room-share-btn in header-right and shares resolveRoomShareText() with native closedby="any" dialog', () => {
    const src = fs.readFileSync(
      path.resolve(process.cwd(), 'src/lib/components/RoomView.svelte'),
      'utf8',
    )

    // Verify header-right button placement right next to room-share-btn
    const headerRightMatch = src.match(/<div class="header-right">([\s\S]*?)<\/div>/)
    expect(headerRightMatch).not.toBeNull()
    const headerRight = headerRightMatch![1]
    const shareIdx = headerRight.indexOf('data-testid="room-share-btn"')
    const qrIdx = headerRight.indexOf('data-testid="room-qr-btn"')
    expect(shareIdx).toBeGreaterThan(-1)
    expect(qrIdx).toBeGreaterThan(shareIdx)
    const between = headerRight.slice(shareIdx, qrIdx)
    expect((between.match(/<button/g) || []).length).toBe(1)

    // Verify single source-of-truth helper used by both copyInvite() and openQrModal()
    expect(src).toContain('async function resolveRoomShareText()')
    const copyInviteBlock = src.slice(
      src.indexOf('async function copyInvite()'),
      src.indexOf('async function openQrModal()'),
    )
    const openQrBlock = src.slice(
      src.indexOf('async function openQrModal()'),
      src.indexOf('function closeQrModal()'),
    )
    expect(copyInviteBlock).toContain('await resolveRoomShareText()')
    expect(openQrBlock).toContain('await resolveRoomShareText()')
    expect(openQrBlock).toContain('sanitizeQrSvg(svg)')

    // Verify native modal dialog conventions (no role="dialog" / aria-modal, closedby: 'any')
    const qrDialogMatch = src.match(/<dialog[\s\S]*?data-testid="room-qr-dialog"[\s\S]*?>/)
    expect(qrDialogMatch).not.toBeNull()
    const qrDialogTag = qrDialogMatch![0]
    expect(qrDialogTag).toContain("closedby: 'any'")
    expect(qrDialogTag).not.toContain('role="dialog"')
    expect(qrDialogTag).not.toContain('aria-modal')
    expect(qrDialogTag).toContain('aria-labelledby="room-qr-dialog-title"')
  })

  it('encodes the exact roomSync.buildShareUrl string (without leaking admin token) into a sanitized QR SVG', async () => {
    const { roomSync } = await import('../lib/roomSync.svelte')

    mockCall.mockImplementation(async (cmd: string) => {
      if (cmd === 'get_room_share_info') {
        return {
          baseUrl: 'http://192.168.1.42:37711',
          port: 37711,
          lan: true,
          lanIp: '192.168.1.42',
          guestEnabled: true,
          guestToken: 'guest-xyz',
          adminToken: 'admin-secret-token',
          token: 'admin-secret-token',
        }
      }
      return { ok: true }
    })

    const shareUrl = await roomSync.buildShareUrl('room-cafe-1')
    expect(shareUrl).toBe('http://192.168.1.42:37711/?token=guest-xyz&room=room-cafe-1')
    expect(shareUrl).not.toContain('admin-secret-token')

    const rawSvg = await QRCode.toString(shareUrl, {
      type: 'svg',
      width: 220,
      margin: 2,
      errorCorrectionLevel: 'M',
    })
    const cleanSvg = sanitizeQrSvg(rawSvg)

    expect(cleanSvg).toContain('<svg')
    expect(cleanSvg).toContain('<path')
    expect(cleanSvg).toContain('viewBox=')
    expect(cleanSvg).not.toMatch(/<script/i)
    expect(cleanSvg).not.toMatch(/\bon[a-z]+\s*=/i)
  })

  it('adds inline Hero QR dock and full-screen TV Mode dialog sharing resolveRoomShareText() and scoped [open] display', async () => {
    const src = fs.readFileSync(
      path.resolve(process.cwd(), 'src/lib/components/RoomView.svelte'),
      'utf8',
    )

    // Inline Hero QR dock + collapse/expand + TV Mode button inside .now-playing-hero
    const heroStart = src.indexOf('<!-- Now Playing Hero Widget -->')
    const heroEnd = src.indexOf('<!-- Owner Controls Bar -->')
    expect(heroStart).toBeGreaterThan(-1)
    expect(heroEnd).toBeGreaterThan(heroStart)
    const heroBlock = src.slice(heroStart, heroEnd)
    expect(heroBlock).toContain('data-testid="room-hero-qr-dock"')
    expect(heroBlock).toContain('data-testid="room-hero-qr-collapse-btn"')
    expect(heroBlock).toContain('data-testid="room-hero-qr-expand-btn"')
    expect(heroBlock).toContain('data-testid="room-tv-mode-btn"')
    expect(heroBlock).toContain('{@html sanitizeQrSvg(inlineQrSvg)}')

    // Shared resolveRoomShareText() in both refreshInlineQr() and openTvMode()
    const inlineQrBlock = src.slice(
      src.indexOf('async function refreshInlineQr()'),
      src.indexOf('function toggleInlineQrCollapsed()'),
    )
    const openTvBlock = src.slice(
      src.indexOf('async function openTvMode()'),
      src.indexOf('function closeTvMode()'),
    )
    expect(inlineQrBlock).toContain('await resolveRoomShareText()')
    expect(openTvBlock).toContain('await resolveRoomShareText()')

    // Native full-screen TV Mode dialog conventions (no role="dialog" / aria-modal, closedby: 'any')
    const tvDialogMatch = src.match(/<dialog[\s\S]*?data-testid="room-tv-dialog"[\s\S]*?>/)
    expect(tvDialogMatch).not.toBeNull()
    const tvDialogTag = tvDialogMatch![0]
    expect(tvDialogTag).toContain("closedby: 'any'")
    expect(tvDialogTag).toContain('aria-labelledby="room-tv-dialog-title"')
    expect(tvDialogTag).not.toContain('role="dialog"')
    expect(tvDialogTag).not.toContain('aria-modal')

    // CSS MUST scope display strictly under .room-tv-dialog[open]
    const tvBaseCss = src.match(/\.room-tv-dialog\s*\{([^}]*)\}/)
    expect(tvBaseCss).not.toBeNull()
    expect(tvBaseCss![1]).not.toMatch(/\bdisplay\s*:/)
    expect(src).toMatch(/\.room-tv-dialog\[open\]\s*\{[^}]*display\s*:\s*flex/)

    // Real high-res 360px TV Mode QR SVG from exact roomSync.buildShareUrl output
    const { roomSync } = await import('../lib/roomSync.svelte')
    mockCall.mockImplementation(async (cmd: string) => {
      if (cmd === 'get_room_share_info') {
        return {
          baseUrl: 'http://192.168.1.42:37711',
          port: 37711,
          lan: true,
          lanIp: '192.168.1.42',
          guestEnabled: true,
          guestToken: 'guest-tv-99',
        }
      }
      return { ok: true }
    })
    const tvShareUrl = await roomSync.buildShareUrl('room-cafe-tv')
    expect(tvShareUrl).toBe('http://192.168.1.42:37711/?token=guest-tv-99&room=room-cafe-tv')
    const tvSvg = sanitizeQrSvg(
      await QRCode.toString(tvShareUrl, {
        type: 'svg',
        width: 360,
        margin: 2,
        errorCorrectionLevel: 'M',
      }),
    )
    expect(tvSvg).toContain('<svg')
    expect(tvSvg).toContain('width="360"')
    expect(tvSvg).toContain('height="360"')
    expect(tvSvg).toContain('<path')
    expect(tvSvg).not.toMatch(/<script/i)
    expect(tvSvg).not.toMatch(/\bon[a-z]+\s*=/i)
  })

  it('renders song request notes and requesters in Now Playing, Queue, and TV Mode and selects them in gapOperations', () => {
    const viewSrc = fs.readFileSync(
      path.resolve(process.cwd(), 'src/lib/components/RoomView.svelte'),
      'utf8',
    )
    expect(viewSrc).toContain('data-testid="room-now-playing-note"')
    expect(viewSrc).toContain('data-testid="room-queue-item-note"')
    expect(viewSrc).toContain('data-testid="room-tv-now-playing-note"')
    expect(viewSrc).toContain('data-testid="room-tv-next-note"')
    expect(viewSrc).toContain("i18n.t('rooms.dedication_from'")
    expect(viewSrc).toContain('entry.requester_name || entry.added_by')

    const opsSrc = fs.readFileSync(
      path.resolve(process.cwd(), 'src/lib/gapOperations.ts'),
      'utf8',
    )
    expect(opsSrc).toContain('requester_name note')
    expect(opsSrc).toContain('current_track_note current_track_requester_name')
    expect(opsSrc).toContain('is_playing current_track_id current_track_title current_track_artist')
    expect(opsSrc).toContain("a('roomName', 'String', camelAliases('roomName'))")
  })
})
