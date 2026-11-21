import { test, expect, type Page } from '@playwright/test';
import fs from 'node:fs';
import path from 'node:path';
import { setupTauriMock } from './utils/mockTauri';

const AUDIT_DIR = process.env.OMNI_UI_AUDIT_DIR || '';
const DIAGNOSTIC_ONLY = process.env.OMNI_UI_AUDIT_DIAGNOSTIC === '1';

interface AuditIssue {
  screen: string;
  kind:
    | 'unstyled_button'
    | 'unstyled_input'
    | 'missing_flex_icon_btn'
    | 'horizontal_overflow'
    | 'dialog_off_center'
    | 'heavy_input_shadow'
    | 'sibling_overlap'
    | 'transparent_modal'
    | 'crushed_text'
    | 'modal_clipped'
    | 'native_select_forbidden'
    | 'unstyled_native_checkbox'
    | 'playerbar_off_center';
  selector: string;
  detail: string;
}

async function saveShot(page: Page, name: string) {
  if (!AUDIT_DIR) return;
  fs.mkdirSync(AUDIT_DIR, { recursive: true });
  await page.screenshot({ path: path.join(AUDIT_DIR, `${name}.png`), fullPage: false });
}

async function scanScreenDom(page: Page, screen: string): Promise<AuditIssue[]> {
  return await page.evaluate((screenName) => {
    const issues: AuditIssue[] = [];

    const describeEl = (el: Element): string => {
      const tag = el.tagName.toLowerCase();
      const id = el.id ? `#${el.id}` : '';
      const cls =
        typeof (el as HTMLElement).className === 'string' && (el as HTMLElement).className.trim()
          ? '.' + (el as HTMLElement).className.trim().split(/\s+/).slice(0, 3).join('.')
          : '';
      const text = (el.textContent || '').trim().replace(/\s+/g, ' ').slice(0, 28);
      return `${tag}${id}${cls}${text ? `[${text}]` : ''}`;
    };

    const isVisible = (el: Element): boolean => {
      const rect = el.getBoundingClientRect();
      if (rect.width <= 0 || rect.height <= 0) return false;
      const cs = window.getComputedStyle(el);
      return cs.display !== 'none' && cs.visibility !== 'hidden' && Number(cs.opacity) > 0.02;
    };

    // 1. Check visible buttons for browser-default light gray background / outset border or missing flex alignment with SVG+text
    for (const btn of Array.from(document.querySelectorAll('button'))) {
      if (!isVisible(btn)) continue;
      const cs = window.getComputedStyle(btn);
      const bg = cs.backgroundColor;
      const borderStyle = cs.borderTopStyle;

      // Browser default button in Chromium light/dark mode has rgb(239,239,239) or rgb(107,107,107) / buttonface border
      if (
        bg === 'rgb(239, 239, 239)' ||
        bg === 'rgb(240, 240, 240)' ||
        bg === 'rgb(107, 107, 107)' ||
        bg === 'rgb(85, 85, 85)' ||
        borderStyle === 'outset' ||
        cs.borderTopColor === 'rgb(133, 133, 133)' ||
        cs.borderTopColor === 'rgb(118, 118, 118)'
      ) {
        issues.push({
          screen: screenName,
          kind: 'unstyled_button',
          selector: describeEl(btn),
          detail: `bg=${bg}, border=${cs.borderTopWidth} ${borderStyle} ${cs.borderTopColor}`,
        });
      }

      // Check buttons that contain BOTH an <svg> and non-empty text node/span without flex/inline-flex/grid
      const hasSvg = Boolean(btn.querySelector('svg'));
      const textLen = (btn.textContent || '').trim().length;
      if (
        hasSvg &&
        textLen > 0 &&
        !cs.display.includes('flex') &&
        !cs.display.includes('grid')
      ) {
        issues.push({
          screen: screenName,
          kind: 'missing_flex_icon_btn',
          selector: describeEl(btn),
          detail: `display=${cs.display} on button containing both SVG icon and text`,
        });
      }
    }

    // 2. Forbid native <select> elements (invokes OS-level blue popup menu on macOS WKWebView)
    for (const sel of Array.from(document.querySelectorAll('select'))) {
      if (!isVisible(sel)) continue;
      issues.push({
        screen: screenName,
        kind: 'native_select_forbidden',
        selector: describeEl(sel),
        detail: 'Native <select> invokes OS popup menus on macOS WKWebView; use OmniSelect.svelte',
      });
    }

    // 2b. Forbid unstyled native checkboxes/radios (must use .toggle-switch or appearance:none dark-glass control)
    for (const cb of Array.from(document.querySelectorAll('input[type="checkbox"], input[type="radio"]'))) {
      if (!isVisible(cb)) continue;
      const cs = window.getComputedStyle(cb);
      if (cs.appearance !== 'none' && (cs as any).webkitAppearance !== 'none') {
        issues.push({
          screen: screenName,
          kind: 'unstyled_native_checkbox',
          selector: describeEl(cb),
          detail: `appearance=${cs.appearance} on visible checkbox/radio`,
        });
      }
    }

    // 2c. Check visible text/password/number inputs & textareas for browser-default white bg or heavy outer glass shadow
    for (const inp of Array.from(
      document.querySelectorAll(
        'input:not([type="range"]):not([type="checkbox"]):not([type="radio"]):not([type="file"]):not([type="hidden"]), textarea',
      ),
    )) {
      if (!isVisible(inp)) continue;
      const cs = window.getComputedStyle(inp);
      const bg = cs.backgroundColor;
      if (bg === 'rgb(255, 255, 255)' || cs.borderTopStyle === 'inset') {
        issues.push({
          screen: screenName,
          kind: 'unstyled_input',
          selector: describeEl(inp),
          detail: `bg=${bg}, border=${cs.borderTopWidth} ${cs.borderTopStyle} ${cs.borderTopColor}, padding=${cs.padding}`,
        });
      }
      if (cs.boxShadow && cs.boxShadow.includes('60px')) {
        issues.push({
          screen: screenName,
          kind: 'heavy_input_shadow',
          selector: describeEl(inp),
          detail: `boxShadow=${cs.boxShadow}`,
        });
      }
    }

    // 3. Check root / layout containers for unexpected horizontal overflow
    const rootOverflow = document.documentElement.scrollWidth - document.documentElement.clientWidth;
    if (rootOverflow > 2) {
      issues.push({
        screen: screenName,
        kind: 'horizontal_overflow',
        selector: 'html',
        detail: `scrollWidth=${document.documentElement.scrollWidth} > clientWidth=${document.documentElement.clientWidth}`,
      });
    }
    for (const sel of [
      '.app-main',
      '.main-view',
      '.track-table',
      '.track-row',
      '.favorites-view',
      '.playlists-view',
      '.albums-view',
      '.artists-view',
      '.queue-view',
      '.settings-view',
      '.lyrics-container',
      '.shazam-view',
      '.download-container',
      '.player-bar',
      '.room-header',
      '.rooms-view',
      '.room-view',
      '.moderation-banner',
      '.picker-row',
      '.modal-content',
      '.modal',
      '.welcome-modal',
      '.confirm-modal',
    ]) {
      for (const el of Array.from(document.querySelectorAll(sel))) {
        if (!isVisible(el)) continue;
        const diff = (el as HTMLElement).scrollWidth - (el as HTMLElement).clientWidth;
        if (diff > 4) {
          issues.push({
            screen: screenName,
            kind: 'horizontal_overflow',
            selector: describeEl(el),
            detail: `scrollWidth=${(el as HTMLElement).scrollWidth} > clientWidth=${(el as HTMLElement).clientWidth}`,
          });
        }
      }
    }

    // 4. Check open <dialog> centering
    for (const dlg of Array.from(document.querySelectorAll('dialog[open]'))) {
      if (!isVisible(dlg)) continue;
      const r = dlg.getBoundingClientRect();
      const cx = r.left + r.width / 2;
      const cy = r.top + r.height / 2;
      const vx = window.innerWidth / 2;
      const vy = window.innerHeight / 2;
      if (Math.abs(cx - vx) > 24 || Math.abs(cy - vy) > 48) {
        issues.push({
          screen: screenName,
          kind: 'dialog_off_center',
          selector: describeEl(dlg),
          detail: `dialog center (${Math.round(cx)}, ${Math.round(cy)}) vs viewport center (${Math.round(vx)}, ${Math.round(vy)})`,
        });
      }
    }

    // 5. Check PlayerBar major zones for horizontal bounding-box overlap
    const pbNow = document.querySelector('.player-bar .now-playing');
    const pbControls = document.querySelector('.player-bar .buttons');
    const pbExtra = document.querySelector('.player-bar .extra-controls');
    const pbSwitcher = document.querySelector('.player-bar .desktop-source-switcher');
    const rectsOverlap = (a: Element | null, b: Element | null) => {
      if (!a || !b || !isVisible(a) || !isVisible(b)) return false;
      const ra = a.getBoundingClientRect();
      const rb = b.getBoundingClientRect();
      return (
        ra.left < rb.right - 2 &&
        ra.right > rb.left + 2 &&
        ra.top < rb.bottom - 2 &&
        ra.bottom > rb.top + 2
      );
    };
    if (rectsOverlap(pbControls, pbSwitcher)) {
      issues.push({
        screen: screenName,
        kind: 'sibling_overlap',
        selector: '.player-bar .buttons vs .desktop-source-switcher',
        detail: 'PlayerBar transport buttons overlap with Room/Personal source switcher',
      });
    }
    if (rectsOverlap(pbNow, pbControls)) {
      issues.push({
        screen: screenName,
        kind: 'sibling_overlap',
        selector: '.player-bar .now-playing vs .buttons',
        detail: 'PlayerBar now-playing overlaps with transport buttons',
      });
    }
    if (rectsOverlap(pbControls, pbExtra)) {
      issues.push({
        screen: screenName,
        kind: 'sibling_overlap',
        selector: '.player-bar .buttons vs .extra-controls',
        detail: 'PlayerBar transport buttons overlap with extra-controls',
      });
    }
    const pbBar = document.querySelector('.player-bar');
    if (window.innerWidth > 520 && pbBar && pbControls && isVisible(pbBar) && isVisible(pbControls)) {
      const barRect = pbBar.getBoundingClientRect();
      const ctrlRect = pbControls.getBoundingClientRect();
      const barCenterX = (barRect.left + barRect.right) / 2;
      const ctrlCenterX = (ctrlRect.left + ctrlRect.right) / 2;
      if (Math.abs(ctrlCenterX - barCenterX) > 6) {
        issues.push({
          screen: screenName,
          kind: 'playerbar_off_center',
          selector: '.player-bar .buttons',
          detail: `PlayerBar transport center (${Math.round(ctrlCenterX)}px) drifted from bar center (${Math.round(barCenterX)}px) at width=${window.innerWidth}px`,
        });
      }
    }

    // 6. Check modal & menu surfaces are not near-transparent (alpha < 0.88) and fit strictly inside viewport
    for (const modal of Array.from(
      document.querySelectorAll('.modal-content, .modal, .confirm-modal, .welcome-modal, .context-menu, dialog[open]'),
    )) {
      if (!isVisible(modal)) continue;
      const bg = window.getComputedStyle(modal).backgroundColor;
      const m = bg.match(/rgba\([^,]+,[^,]+,[^,]+,\s*([0-9.]+)\)/);
      if (m && parseFloat(m[1]) < 0.88) {
        issues.push({
          screen: screenName,
          kind: 'transparent_modal',
          selector: describeEl(modal),
          detail: `elevated surface background is too transparent (${bg}), causing background bleed-through`,
        });
      }
      if (!modal.classList.contains('context-menu')) {
        const r = modal.getBoundingClientRect();
        if (
          r.left < -2 ||
          r.top < -2 ||
          r.right > window.innerWidth + 2 ||
          r.bottom > window.innerHeight + 2
        ) {
          issues.push({
            screen: screenName,
            kind: 'modal_clipped',
            selector: describeEl(modal),
            detail: `modal rect (${Math.round(r.left)}, ${Math.round(r.top)}, ${Math.round(r.right)}, ${Math.round(r.bottom)}) exceeds viewport (${window.innerWidth}x${window.innerHeight})`,
          });
        }
        const parent = modal.parentElement;
        if (
          parent &&
          (parent.classList.contains('modal-backdrop') || parent.classList.contains('backdrop'))
        ) {
          const pr = parent.getBoundingClientRect();
          if (
            r.left < pr.left - 2 ||
            r.top < pr.top - 2 ||
            r.right > pr.right + 2 ||
            r.bottom > pr.bottom + 2
          ) {
            issues.push({
              screen: screenName,
              kind: 'modal_clipped',
              selector: describeEl(modal),
              detail: `modal rect (${Math.round(r.left)}, ${Math.round(r.top)}, ${Math.round(r.right)}, ${Math.round(r.bottom)}) clipped by backdrop (${Math.round(pr.left)}, ${Math.round(pr.top)}, ${Math.round(pr.right)}, ${Math.round(pr.bottom)})`,
            });
          }
        }
      }
    }

    // 7. Check text columns (.member-info, .title-meta, .track-title-col, .title-artist, .picker-track-main) not crushed
    for (const info of Array.from(document.querySelectorAll('.member-info'))) {
      if (!isVisible(info)) continue;
      const w = info.getBoundingClientRect().width;
      if (w < 60) {
        issues.push({
          screen: screenName,
          kind: 'crushed_text',
          selector: describeEl(info),
          detail: `.member-info crushed to ${Math.round(w)}px width`,
        });
      }
    }
    for (const sel of [
      '.title-meta',
      '.track-title-col',
      '.title-artist',
      '.picker-track-main',
      '.player-bar .now-playing .track-info',
    ]) {
      for (const col of Array.from(document.querySelectorAll(sel))) {
        if (!isVisible(col)) continue;
        const w = col.getBoundingClientRect().width;
        if (w < 72) {
          issues.push({
            screen: screenName,
            kind: 'crushed_text',
            selector: describeEl(col),
            detail: `${sel} crushed to ${Math.round(w)}px width`,
          });
        }
      }
    }

    return issues;
  }, screen);
}

async function seedRichMockData(page: Page, opts?: { isGuest?: boolean; selfDeviceId?: string }) {
  const isGuest = Boolean(opts?.isGuest);
  const selfId = opts?.selfDeviceId ?? (isGuest ? 'guest-phone-1' : 'desktop');
  await page.addInitScript(
    ({ guest, devId }) => {
      if (guest) {
        localStorage.setItem('omni_guest_mode', '1');
        localStorage.setItem('omni_device_id', devId);
        localStorage.setItem('omni_device_name', 'Khách Bàn 3');
      } else {
        localStorage.removeItem('omni_guest_mode');
        localStorage.setItem('omni_device_id', devId);
      }
      localStorage.setItem(
        'omni_saved_room_presets_v1',
        JSON.stringify([
          {
            id: 'preset-1',
            name: 'Quán Café Sáng Chill',
            description: 'Nhạc Acoustic & Lo-Fi nhẹ nhàng buổi sáng',
            visibility: 'public',
            playback_mode: 'sync',
            request_policy: 'approval',
            repeat_mode: 'all',
            is_pinned: true,
            sync_volume: false,
            max_members: 50,
            tracks: [{ id: '1', title: 'Nàng Thơ', artist: 'Hoàng Dũng', duration: 254 }],
            saved_at: Math.floor(Date.now() / 1000) - 3600,
          },
        ]),
      );

      const bootCheck = setInterval(() => {
        const ms = (window as any).__mockState;
        if (!ms) return;
        clearInterval(bootCheck);

        ms.tracks = [
          {
            id: '1',
            title: 'Nàng Thơ (Acoustic Live Session)',
            artist: 'Hoàng Dũng',
            album: '25',
            file_path: '/music/nang_tho.flac',
            duration: 254,
            source_type: 'local',
          },
          {
            id: '2',
            title: 'Waiting For You',
            artist: 'MONO',
            album: '22',
            file_path: 'yt://waiting4u',
            duration: 266,
            source_type: 'stream',
          },
          {
            id: '3',
            title: 'Chúng Ta Của Hiện Tại',
            artist: 'Sơn Tùng M-TP',
            album: 'Sky Tour',
            file_path: '/music/ctcht.mp3',
            duration: 301,
            source_type: 'local',
          },
        ];

        const now = Math.floor(Date.now() / 1000);
        const ownerRoom = {
          meta: {
            id: 'room-cafe-main',
            name: 'Không Gian Acoustic Tầng 1',
            description: 'Phòng nhạc chính thức của quán — đề xuất bài hát tự do!',
            visibility: 'public',
            has_password: false,
            owner_device_id: 'desktop',
            owner_name: 'Quầy Bar Omni',
            cover_url: '',
            max_members: 30,
            member_count: 3,
            playback_mode: 'sync',
            request_policy: 'approval',
            repeat_mode: 'all',
            is_pinned: true,
            sync_volume: false,
            report_count: 0,
            created_at: now - 1800,
          },
          members: {
            desktop: {
              device_id: 'desktop',
              device_name: 'Quầy Bar Omni',
              role: 'owner',
              joined_at: now - 1800,
              last_seen_at: now,
            },
            'guest-dj-2': {
              device_id: 'guest-dj-2',
              device_name: 'Minh Anh (DJ)',
              role: 'dj',
              joined_at: now - 900,
              last_seen_at: now,
            },
            'guest-phone-1': {
              device_id: 'guest-phone-1',
              device_name: 'Khách Bàn 3',
              role: 'listener',
              joined_at: now - 600,
              last_seen_at: now,
            },
          },
          playback: {
            track: {
              id: '1',
              title: 'Nàng Thơ (Acoustic Live Session)',
              artist: 'Hoàng Dũng',
              duration: 254,
              cover_url: '',
              file_path: '/music/nang_tho.flac',
            },
            position_seconds: 68,
            is_playing: true,
            volume: 82,
            repeat_mode: 'all',
            queue: [
              {
                id: 'qe-1',
                track_id: '2',
                position: 0,
                added_by: 'Minh Anh (DJ)',
                added_at: now - 300,
                title: 'Waiting For You',
                artist: 'MONO',
                duration: 266,
                cover_url: '',
                file_path: 'yt://waiting4u',
              },
              {
                id: 'qe-2',
                track_id: '3',
                position: 1,
                added_by: 'Quầy Bar Omni',
                added_at: now - 120,
                title: 'Chúng Ta Của Hiện Tại',
                artist: 'Sơn Tùng M-TP',
                duration: 301,
                cover_url: '',
                file_path: '/music/ctcht.mp3',
              },
            ],
          },
          reports: [],
          requests: [
            {
              id: 'req-1',
              track_id: '2',
              title: 'Waiting For You',
              artist: 'MONO',
              duration: 266,
              cover_url: '',
              requested_by: 'guest-phone-1',
              requester_name: 'Khách Bàn 3',
              note: 'Tặng bàn số 3 sinh nhật vui vẻ ạ!',
              upvotes: ['guest-phone-1', 'guest-dj-2'],
              status: 'pending',
              created_at: now - 200,
            },
            {
              id: 'req-2',
              track_id: '3',
              title: 'Chúng Ta Của Hiện Tại',
              artist: 'Sơn Tùng M-TP',
              duration: 301,
              cover_url: '',
              requested_by: 'guest-dj-2',
              requester_name: 'Minh Anh',
              note: '',
              upvotes: ['guest-dj-2'],
              status: 'approved',
              created_at: now - 500,
            },
          ],
        };

        const reportedPatronRoom = {
          meta: {
            id: 'room-patron-reported',
            name: 'Phòng Riêng Nhóm Bàn 8',
            description: 'Nhạc remix riêng của nhóm bạn',
            visibility: 'private',
            has_password: true,
            owner_device_id: 'patron-host-8',
            owner_name: 'Tuấn Bàn 8',
            cover_url: '',
            max_members: 10,
            member_count: 2,
            playback_mode: 'sync',
            request_policy: 'approval',
            repeat_mode: 'off',
            is_pinned: false,
            sync_volume: false,
            report_count: 2,
            created_at: now - 1200,
          },
          members: {
            'patron-host-8': {
              device_id: 'patron-host-8',
              device_name: 'Tuấn Bàn 8',
              role: 'owner',
              joined_at: now - 1200,
              last_seen_at: now,
            },
            'guest-phone-1': {
              device_id: 'guest-phone-1',
              device_name: 'Khách Bàn 3',
              role: 'listener',
              joined_at: now - 400,
              last_seen_at: now,
            },
          },
          playback: {
            track: {
              id: '2',
              title: 'Track Ồn Ào Không Phù Hợp',
              artist: 'Unknown Remix',
              duration: 210,
              cover_url: '',
              file_path: '/music/loud.mp3',
            },
            position_seconds: 42,
            is_playing: true,
            volume: 95,
            repeat_mode: 'off',
            queue: [],
          },
          reports: [
            {
              id: 'rep-1',
              reporter_device_id: 'guest-phone-1',
              reporter_name: 'Khách Bàn 3',
              reason: 'Nhạc có ngôn từ phản cảm, bật quá lớn trong quán',
              created_at: now - 120,
            },
            {
              id: 'rep-2',
              reporter_device_id: 'guest-phone-5',
              reporter_name: 'Khách Bàn 5',
              reason: 'Nội dung audio không phù hợp không gian chung',
              created_at: now - 60,
            },
          ],
        };

        const publicPatronRoom = {
          meta: {
            id: 'room-patron-public',
            name: 'Góc Học Tập Bàn 4',
            description: 'Nhạc Lo-Fi tập trung làm việc',
            visibility: 'public',
            has_password: false,
            owner_device_id: 'patron-host-4',
            owner_name: 'Lan Bàn 4',
            cover_url: '',
            max_members: 12,
            member_count: 2,
            playback_mode: 'sync',
            request_policy: 'approval',
            repeat_mode: 'off',
            is_pinned: false,
            sync_volume: false,
            report_count: 0,
            created_at: now - 800,
          },
          members: {
            'patron-host-4': {
              device_id: 'patron-host-4',
              device_name: 'Lan Bàn 4',
              role: 'owner',
              joined_at: now - 800,
              last_seen_at: now,
            },
          },
          playback: {
            track: {
              id: '1',
              title: 'Nàng Thơ (Acoustic Live Session)',
              artist: 'Hoàng Dũng',
              duration: 254,
              cover_url: '',
              file_path: '/music/nang_tho.flac',
            },
            position_seconds: 30,
            is_playing: true,
            volume: 75,
            repeat_mode: 'off',
            queue: [],
          },
          reports: [],
          requests: [
            {
              id: 'req-1',
              track_id: '2',
              title: 'Waiting For You',
              artist: 'MONO',
              duration: 266,
              cover_url: '',
              requested_by: 'guest-phone-1',
              requester_name: 'Khách Bàn 3',
              note: 'Tặng bàn số 3 sinh nhật vui vẻ ạ!',
              upvotes: ['guest-phone-1', 'guest-dj-2'],
              status: 'pending',
              created_at: now - 200,
            },
            {
              id: 'req-2',
              track_id: '3',
              title: 'Chúng Ta Của Hiện Tại',
              artist: 'Sơn Tùng M-TP',
              duration: 301,
              cover_url: '',
              requested_by: 'guest-dj-2',
              requester_name: 'Minh Anh',
              note: '',
              upvotes: ['guest-dj-2'],
              status: 'approved',
              created_at: now - 500,
            },
          ],
        };

        ms.rooms = [ownerRoom.meta, reportedPatronRoom.meta, publicPatronRoom.meta];
        ms.roomsData = {
          'room-cafe-main': ownerRoom,
          'room-patron-reported': reportedPatronRoom,
          'room-patron-public': publicPatronRoom,
        };
        ms.roomRequests = {
          'room-cafe-main': [
            {
              id: 'req-1',
              track_id: '2',
              title: 'Waiting For You',
              artist: 'MONO',
              duration: 266,
              cover_url: '',
              requested_by: 'guest-phone-1',
              requester_name: 'Khách Bàn 3',
              note: 'Tặng bàn số 3 sinh nhật vui vẻ ạ!',
              upvotes: ['guest-phone-1', 'guest-dj-2'],
              status: 'pending',
              created_at: now - 200,
            },
            {
              id: 'req-2',
              track_id: '3',
              title: 'Chúng Ta Của Hiện Tại',
              artist: 'Sơn Tùng M-TP',
              duration: 301,
              cover_url: '',
              requested_by: 'guest-dj-2',
              requester_name: 'Minh Anh',
              note: '',
              upvotes: ['guest-dj-2'],
              status: 'approved',
              created_at: now - 500,
            },
          ],
          'room-patron-reported': [],
        };

        const origInvoke = (window as any).__TAURI_INTERNALS__.invoke;
        (window as any).__TAURI_INTERNALS__.invoke = async function (rawCmd: string, rawArgs: any) {
          const isGap = rawCmd === 'gap_execute';
          const cmd = isGap
            ? String(rawArgs?.operationName ?? rawArgs?.operation_name ?? '').trim()
            : rawCmd;
          const args = isGap ? (rawArgs?.variables ?? {}) : rawArgs;
          const wrap = (val: any) => (isGap ? { data: { res: val }, errors: [] } : val);

          if (cmd === 'get_auth_info') {
            return wrap(
              guest
                ? { permission: 'guest', is_guest: true }
                : { permission: 'write', is_guest: false },
            );
          }
          if (cmd === 'room_join') {
            const rid = args?.roomId ?? args?.room_id;
            const r = ms.roomsData[rid];
            if (r) {
              const role =
                r.meta.owner_device_id === devId
                  ? 'owner'
                  : r.members[devId]?.role || 'listener';
              r.members[devId] = {
                device_id: devId,
                device_name: guest ? 'Khách Bàn 3' : 'Admin Quán',
                role,
                joined_at: now,
                last_seen_at: now,
              };
              return wrap({ role, member_token: 'mock-tok-' + devId, room: r });
            }
          }
          if (cmd === 'get_chat_session') {
            return wrap([
              { role: 'user', content: 'Phát nhạc acoustic nhẹ nhàng cho phòng nhé' },
              {
                role: 'agent',
                content: 'Đã chuyển sang danh sách Acoustic Chill và đồng bộ âm lượng dễ chịu cho phòng nghe.',
                source: 'llm',
              },
            ]);
          }
          if (cmd === 'global_search') {
            return wrap({
              library_tracks: ms.tracks,
              youtube_tracks: [
                {
                  id: 'yt-demo-1',
                  video_id: 'dQw4w9WgXcQ',
                  title: 'Lạ Lùng (Live Acoustic)',
                  artist: 'Vũ.',
                  duration: 262,
                  thumbnail_url: '',
                },
              ],
            });
          }
          return origInvoke.call(this, rawCmd, rawArgs);
        };
      }, 5);
    },
    { guest: isGuest, devId: selfId },
  );
}

async function setupWebGuestMock(page: Page, selfId = 'guest-phone-1') {
  const now = Math.floor(Date.now() / 1000);
  const publicPatronRoom = {
    meta: {
      id: 'room-patron-public',
      name: 'Góc Học Tập Bàn 4',
      description: 'Nhạc Lo-Fi tập trung làm việc',
      visibility: 'public',
      has_password: false,
      owner_device_id: 'patron-host-4',
      owner_name: 'Lan Bàn 4',
      cover_url: '',
      max_members: 12,
      member_count: 2,
      playback_mode: 'sync',
      request_policy: 'approval',
      repeat_mode: 'off',
      is_pinned: false,
      sync_volume: false,
      report_count: 0,
      created_at: now - 800,
    },
    members: {
      'patron-host-4': {
        device_id: 'patron-host-4',
        device_name: 'Lan Bàn 4',
        role: 'owner',
        joined_at: now - 800,
        last_seen_at: now,
      },
      [selfId]: {
        device_id: selfId,
        device_name: 'Khách Bàn 3',
        role: 'listener',
        joined_at: now - 60,
        last_seen_at: now,
      },
    },
    playback: {
      track: {
        id: '1',
        title: 'Nàng Thơ (Acoustic Live Session)',
        artist: 'Hoàng Dũng',
        duration: 254,
        cover_url: '',
        file_path: '/music/nang_tho.flac',
      },
      position_seconds: 30,
      is_playing: true,
      volume: 75,
      repeat_mode: 'off',
      queue: [
        {
          id: 'qe-g1',
          track_id: '2',
          position: 0,
          added_by: 'Lan Bàn 4',
          added_at: now - 180,
          title: 'Waiting For You',
          artist: 'MONO',
          duration: 266,
          cover_url: '',
          file_path: 'yt://waiting4u',
        },
      ],
    },
    reports: [],
    requests: [],
  };

  await page.addInitScript(
    ({ devId }) => {
      localStorage.setItem('omni_tour_completed', 'true');
      localStorage.setItem('omni_server_token', 'mock-guest-token');
      localStorage.setItem('omni_guest_mode', '1');
      localStorage.setItem('omni_device_id', devId);
      localStorage.setItem('omni_device_name', 'Khách Bàn 3');
    },
    { devId: selfId },
  );

  await page.route('**/api/events**', async (route) => {
    await route.fulfill({
      status: 200,
      headers: {
        'Content-Type': 'text/event-stream',
        'Cache-Control': 'no-cache',
      },
      body: ': connected\n\n',
    });
  });

  await page.route('**/api/stream/**', async (route) => {
    await route.fulfill({ status: 204, body: '' });
  });

  const resolveGuestHttpMock = (cmd: string) => {
    switch (cmd) {
      case 'get_auth_info':
        return { permission: 'playback', is_guest: true };
      case 'get_tracks':
      case 'search_tracks':
        return [
          {
            id: '1',
            title: 'Nàng Thơ (Acoustic Live Session)',
            artist: 'Hoàng Dũng',
            album: '25',
            file_path: '/music/nang_tho.flac',
            duration: 254,
            source_type: 'local',
          },
          {
            id: '2',
            title: 'Waiting For You',
            artist: 'MONO',
            album: '22',
            file_path: 'yt://waiting4u',
            duration: 266,
            source_type: 'stream',
          },
        ];
      case 'room_list':
        return [publicPatronRoom.meta];
      case 'room_get':
        return publicPatronRoom;
      case 'room_join':
        return { role: 'listener', member_token: 'mock-guest-member', room: publicPatronRoom };
      case 'room_request_list':
        return [];
      case 'get_chat_session':
        return [
          { role: 'user', content: 'Đặt EQ Acoustic cho tai nghe cá nhân của mình' },
          { role: 'agent', content: 'Đã áp dụng preset Acoustic cho tai nghe của bạn.', source: 'llm' },
        ];
      case 'get_eq_presets':
      case 'get_playlists':
      case 'get_artists':
      case 'get_albums':
      case 'get_genres':
      case 'get_favorite_tracks':
      case 'get_daily_mix':
      case 'get_focus_space':
      case 'get_workout_space':
      case 'get_relax_space':
      case 'get_playback_history':
      case 'list_chat_sessions':
        return [];
      default:
        return { ok: true };
    }
  };

  await page.route('**/graphql**', async (route) => {
    const url = new URL(route.request().url());
    let body: any = {};
    try {
      body = route.request().postDataJSON() || {};
    } catch {
      body = {};
    }
    const cmd = String(url.searchParams.get('op') || body?.operationName || '').trim();
    const resp = resolveGuestHttpMock(cmd);
    await route.fulfill({
      status: 200,
      headers: { 'Content-Type': 'application/json' },
      body: JSON.stringify({ data: { res: resp }, errors: [] }),
    });
  });

  await page.route('**/api/command/**', async (route) => {
    const url = new URL(route.request().url());
    const cmd = url.pathname.split('/').pop() || '';
    const resp = resolveGuestHttpMock(cmd);
    await route.fulfill({
      status: 200,
      headers: { 'Content-Type': 'application/json' },
      body: JSON.stringify(resp),
    });
  });
}

test.describe('Full UI/UX Visual Polish & Computed CSS Geometry Audit', () => {
  test('Desktop (1440x900), Compact Laptop (1150x760), Guest & Mobile (390x844) have zero unstyled controls or layout collisions', async ({
    browser,
  }) => {
    test.setTimeout(90000);
    const allIssues: AuditIssue[] = [];

    // ── 1. Desktop Admin (1440x900) ──────────────────────────────────────────
    const adminCtx = await browser.newContext({ viewport: { width: 1440, height: 900 } });
    const page = await adminCtx.newPage();
    await setupTauriMock(page);
    await seedRichMockData(page, { isGuest: false, selfDeviceId: 'desktop' });
    await page.goto('/');
    await expect(page.locator('.app-shell')).toBeVisible();
    await page.waitForTimeout(300);

    await saveShot(page, '01-home-desktop-1440');
    allIssues.push(...(await scanScreenDom(page, '01-home-desktop-1440')));

    // Search view
    await page.click('[data-testid="nav-search"]');
    await page.waitForTimeout(150);
    const searchInput = page.locator('input[type="search"]').first();
    if (await searchInput.count()) {
      await searchInput.fill('Acoustic');
      await page.waitForTimeout(400);
      await saveShot(page, '02-search-desktop-1440');
      allIssues.push(...(await scanScreenDom(page, '02-search-desktop-1440')));
    }

    // Rooms list view (Admin seeing Pinned Café Room + Reported Private Patron Room + Presets)
    await page.click('[data-testid="nav-rooms"]');
    await expect(page.locator('.rooms-view')).toBeVisible();
    await page.waitForTimeout(250);
    await saveShot(page, '03-rooms-list-admin-1440');
    allIssues.push(...(await scanScreenDom(page, '03-rooms-list-admin-1440')));

    // Create Room modal (with Private toggled on)
    await page.locator('.rooms-view .header .btn-primary').click();
    await expect(page.locator('[role="dialog"][aria-modal="true"]')).toBeVisible();
    await page.locator('.segmented-control button').nth(1).click();
    await page.waitForTimeout(450);
    await saveShot(page, '04-rooms-create-modal-1440');
    allIssues.push(...(await scanScreenDom(page, '04-rooms-create-modal-1440')));
    await page.keyboard.press('Escape');

    // Join Owner Room -> Queue Tab
    await page.locator('.room-card').first().locator('.join-btn').click();
    await expect(page.locator('.room-view')).toBeVisible();
    await page.waitForTimeout(250);
    await saveShot(page, '05-roomview-owner-queue-1440');
    allIssues.push(...(await scanScreenDom(page, '05-roomview-owner-queue-1440')));

    // Verify internal pointer-drag & empty-path Tauri drag-enter NEVER freeze UI behind .drag-overlay,
    // and external file drag-enter -> Tauri v2 `tauri://drag-drop` dismisses cleanly with pointer-events: none
    await page.evaluate(() => {
      const fire = (event: string, payload: unknown) => {
        const handlers = (window as any).__mockListeners?.[event] || [];
        for (const h of handlers) {
          const fn = (window as any)['_' + h];
          if (typeof fn === 'function') fn({ event, id: 1, payload });
        }
      };
      fire('tauri://drag-enter', { paths: [], position: { x: 200, y: 200 } });
    });
    await expect(page.locator('.drag-overlay')).toHaveCount(0);

    const queueRows = page.locator('.room-view .queue-item');
    if ((await queueRows.count()) >= 2) {
      const box0 = await queueRows.nth(0).boundingBox();
      const box1 = await queueRows.nth(1).boundingBox();
      if (box0 && box1) {
        await page.mouse.move(box0.x + 18, box0.y + box0.height / 2);
        await page.mouse.down();
        await page.mouse.move(box1.x + 18, box1.y + box1.height / 2, { steps: 4 });
        await page.mouse.up();
      }
    }
    await expect(page.locator('.drag-overlay')).toHaveCount(0);

    await page.evaluate(() => {
      const fire = (event: string, payload: unknown) => {
        const handlers = (window as any).__mockListeners?.[event] || [];
        for (const h of handlers) {
          const fn = (window as any)['_' + h];
          if (typeof fn === 'function') fn({ event, id: 2, payload });
        }
      };
      fire('tauri://drag-enter', { paths: ['/tmp/sample.mp3'], position: { x: 300, y: 300 } });
    });
    await expect(page.locator('.drag-overlay')).toBeVisible();
    const overlayPe = await page
      .locator('.drag-overlay')
      .evaluate((el) => window.getComputedStyle(el).pointerEvents);
    expect(overlayPe).toBe('none');

    await page.evaluate(() => {
      const fire = (event: string, payload: unknown) => {
        const handlers = (window as any).__mockListeners?.[event] || [];
        for (const h of handlers) {
          const fn = (window as any)['_' + h];
          if (typeof fn === 'function') fn({ event, id: 3, payload });
        }
      };
      fire('tauri://drag-drop', { paths: [], position: { x: 300, y: 300 } });
    });
    await expect(page.locator('.drag-overlay')).toHaveCount(0);

    // Save Playlist Modal
    const savePlaylistBtn = page.locator('.owner-actions-row button').first();
    if (await savePlaylistBtn.isVisible()) {
      await savePlaylistBtn.click();
      await page.waitForTimeout(450);
      await saveShot(page, '06-roomview-save-playlist-modal-1440');
      allIssues.push(...(await scanScreenDom(page, '06-roomview-save-playlist-modal-1440')));
      await page.keyboard.press('Escape');
      await page.waitForTimeout(100);
    }

    // Requests Tab + Custom Dark-Glass Policy Selector + Request Song Modal
    await page.locator('.tabs-bar .tab-btn').nth(1).click();
    await page.waitForTimeout(200);
    await saveShot(page, '07-roomview-owner-requests-1440');
    allIssues.push(...(await scanScreenDom(page, '07-roomview-owner-requests-1440')));

    // Verify OmniSelect policy dropdown opens dark-glass listbox (zero native <select>) + keyboard navigation
    const policySelectTrigger = page.locator('[data-testid="room-policy-select"] .select-trigger');
    await expect(policySelectTrigger).toBeVisible();
    await policySelectTrigger.click();
    await expect(page.locator('[role="listbox"]')).toBeVisible();
    await page.waitForTimeout(150);
    await saveShot(page, '07b-roomview-policy-selector-open-1440');
    allIssues.push(...(await scanScreenDom(page, '07b-roomview-policy-selector-open-1440')));
    await page.keyboard.press('ArrowDown');
    await page.keyboard.press('Escape');
    await expect(page.locator('[role="listbox"]')).toHaveCount(0);

    await page.locator('.requests-section .section-actions .btn-primary').click();
    await page.waitForTimeout(450);
    await saveShot(page, '08-roomview-request-song-modal-1440');
    allIssues.push(...(await scanScreenDom(page, '08-roomview-request-song-modal-1440')));
    await page.keyboard.press('Escape');

    // Members Tab
    await page.locator('.tabs-bar .tab-btn').nth(2).click();
    await page.waitForTimeout(200);
    await saveShot(page, '09-roomview-owner-members-1440');
    allIssues.push(...(await scanScreenDom(page, '09-roomview-owner-members-1440')));

    // Compact Laptop squeeze test (1150x760) while in Room with AI Context Pane open!
    await page.setViewportSize({ width: 1150, height: 760 });
    await page.waitForTimeout(250);
    await saveShot(page, '10-compact-laptop-1150-in-room');
    allIssues.push(...(await scanScreenDom(page, '10-compact-laptop-1150-in-room')));
    await page.setViewportSize({ width: 1440, height: 900 });

    // Leave Owner Room -> Admin inspects Reported Private Patron Room
    await page.locator('.room-header .header-right .btn-secondary').click();
    await page.waitForTimeout(200);
    if (await page.locator('.confirm-modal').isVisible()) {
      await saveShot(page, '10b-confirm-dialog-1440');
      allIssues.push(...(await scanScreenDom(page, '10b-confirm-dialog-1440')));
      await page.locator('.confirm-modal .btn-primary').click();
    }
    await expect(page.locator('.rooms-view')).toBeVisible();
    await page.locator('.room-card').nth(1).locator('.join-btn').click();
    await expect(page.locator('[data-testid="admin-moderation-banner"]')).toBeVisible();
    await page.waitForTimeout(200);
    await saveShot(page, '11-roomview-admin-moderator-1440');
    allIssues.push(...(await scanScreenDom(page, '11-roomview-admin-moderator-1440')));

    // Settings View (Admin)
    await page.click('[data-testid="nav-settings"]');
    await page.waitForTimeout(250);
    await saveShot(page, '12-settings-admin-1440');
    allIssues.push(...(await scanScreenDom(page, '12-settings-admin-1440')));
    await adminCtx.close();

    // ── 2. Guest Desktop + Report Room Native <dialog> (1280x840) ────────────
    const guestCtx = await browser.newContext({ viewport: { width: 1280, height: 840 } });
    const guestPage = await guestCtx.newPage();
    await setupWebGuestMock(guestPage, 'guest-phone-1');
    await guestPage.goto('/');
    await expect(guestPage.locator('.app-shell')).toBeVisible();
    await guestPage.click('[data-testid="nav-rooms"]');
    await guestPage.locator('.room-card').filter({ hasText: 'Góc Học Tập Bàn 4' }).locator('.join-btn').click();
    await expect(guestPage.locator('[data-testid="report-room-btn"]')).toBeVisible();
    await guestPage.click('[data-testid="report-room-btn"]');
    await expect(guestPage.locator('[data-testid="report-room-dialog"]')).toBeVisible();
    await guestPage.waitForTimeout(200);
    await saveShot(guestPage, '13-guest-report-dialog-1280');
    allIssues.push(...(await scanScreenDom(guestPage, '13-guest-report-dialog-1280')));
    await guestPage.keyboard.press('Escape');

    await guestPage.click('[data-testid="nav-settings"]');
    await guestPage.waitForTimeout(250);
    await saveShot(guestPage, '14-settings-guest-1280');
    allIssues.push(...(await scanScreenDom(guestPage, '14-settings-guest-1280')));
    await guestCtx.close();

    // ── 3. Mobile Guest Viewport (390x844) ───────────────────────────────────
    const mobCtx = await browser.newContext({ viewport: { width: 390, height: 844 } });
    const mobPage = await mobCtx.newPage();
    await setupWebGuestMock(mobPage, 'guest-phone-1');
    await mobPage.goto('/');
    await expect(mobPage.locator('.app-shell')).toBeVisible();
    await mobPage.click('[data-testid="nav-rooms"]');
    await expect(mobPage.locator('.rooms-view')).toBeVisible();
    await mobPage.waitForTimeout(200);
    await saveShot(mobPage, '15-mobile-390-rooms-list');
    allIssues.push(...(await scanScreenDom(mobPage, '15-mobile-390-rooms-list')));

    await mobPage.locator('.room-card').filter({ hasText: 'Góc Học Tập Bàn 4' }).locator('.join-btn').click();
    await expect(mobPage.locator('.room-view')).toBeVisible();
    await mobPage.waitForTimeout(200);
    await saveShot(mobPage, '16-mobile-390-roomview-and-playerbar');
    allIssues.push(...(await scanScreenDom(mobPage, '16-mobile-390-roomview-and-playerbar')));

    await mobPage.click('[data-testid="report-room-btn"]');
    await expect(mobPage.locator('[data-testid="report-room-dialog"]')).toBeVisible();
    await mobPage.waitForTimeout(200);
    await saveShot(mobPage, '17-mobile-390-report-dialog');
    allIssues.push(...(await scanScreenDom(mobPage, '17-mobile-390-report-dialog')));
    await mobCtx.close();

    if (AUDIT_DIR) {
      fs.mkdirSync(AUDIT_DIR, { recursive: true });
      fs.writeFileSync(path.join(AUDIT_DIR, 'report.json'), JSON.stringify(allIssues, null, 2));
    }

    if (!DIAGNOSTIC_ONLY) {
      expect(allIssues, `Visual/CSS defects found:\n${JSON.stringify(allIssues, null, 2)}`).toEqual([]);
    }
  });

  test('Every Sidebar Tab, Detail View, Modal & Context Menu conforms to unified Omni Design System', async ({
    browser,
  }) => {
    test.setTimeout(90000);
    const allIssues: AuditIssue[] = [];
    const ctx = await browser.newContext({ viewport: { width: 1440, height: 900 } });
    const page = await ctx.newPage();
    await setupTauriMock(page);
    await seedRichMockData(page, { isGuest: false, selfDeviceId: 'desktop' });
    await page.addInitScript(() => {
      const boot = setInterval(() => {
        const ms = (window as any).__mockState;
        if (!ms) return;
        clearInterval(boot);
        ms.albums = [
          {
            id: 'alb-1',
            title: '25 (Acoustic Edition)',
            artist_id: 'art-1',
            artist_name: 'Hoàng Dũng',
            year: 2020,
            cover_url: '',
          },
          {
            id: 'alb-2',
            title: '22',
            artist_id: 'art-2',
            artist_name: 'MONO',
            year: 2022,
            cover_url: '',
          },
        ];
        ms.artists = [
          { id: 'art-1', name: 'Hoàng Dũng', cover_url: '' },
          { id: 'art-2', name: 'MONO', cover_url: '' },
          { id: 'art-3', name: 'Sơn Tùng M-TP', cover_url: '' },
        ];
        ms.favoriteTrackIds = ['1', '2'];
        const orig = (window as any).__TAURI_INTERNALS__.invoke;
        (window as any).__TAURI_INTERNALS__.invoke = async function (rawCmd: string, rawArgs: any) {
          const isGap = rawCmd === 'gap_execute';
          const cmd = isGap
            ? String(rawArgs?.operationName ?? rawArgs?.operation_name ?? '').trim()
            : rawCmd;
          const wrap = (val: any) => (isGap ? { data: { res: val }, errors: [] } : val);

          if (cmd === 'get_albums') return wrap(ms.albums);
          if (cmd === 'get_album_tracks') return wrap(ms.tracks.slice(0, 2));
          if (cmd === 'get_favorite_tracks') return wrap(ms.tracks.slice(0, 2));
          if (cmd === 'get_library_folders') return wrap([['f1', '/Users/mike/Music/Lossless']]);
          if (cmd === 'get_agent_memories') {
            return wrap([
              {
                id: 'mem-1',
                type: 'preference',
                content: 'Thích nhạc Acoustic, Indie Việt và Lo-Fi buổi sáng.',
                created_at: Math.floor(Date.now() / 1000) - 3600,
              },
            ]);
          }
          return orig.call(this, rawCmd, rawArgs);
        };
      }, 5);
    });

    await page.goto('/');
    await expect(page.locator('.app-shell')).toBeVisible();
    await page.waitForTimeout(250);

    const checkTopLevelH1 = async (viewLabel: string, h1Selector = '.app-main h1, .app-body > main h1') => {
      const metrics = await page.evaluate((sel) => {
        const h1 = document.querySelector(sel) as HTMLElement | null;
        if (!h1) return null;
        const cs = window.getComputedStyle(h1);
        const r = h1.getBoundingClientRect();
        const badButtons: string[] = [];
        for (const btn of Array.from(document.querySelectorAll('.btn-primary, .btn-secondary, .btn-danger'))) {
          const bcs = window.getComputedStyle(btn);
          const br = btn.getBoundingClientRect();
          if (br.width <= 0 || br.height <= 0 || bcs.display === 'none') continue;
          if (parseFloat(bcs.borderTopLeftRadius) < 16) {
            badButtons.push(`${btn.className} radius=${bcs.borderTopLeftRadius}`);
          }
        }
        return {
          text: (h1.textContent || '').trim(),
          fontSize: cs.fontSize,
          fontWeight: cs.fontWeight,
          textFill: cs.webkitTextFillColor,
          left: Math.round(r.left),
          top: Math.round(r.top),
          badButtons,
        };
      }, h1Selector);

      expect(metrics, `Missing h1 on ${viewLabel}`).not.toBeNull();
      expect(metrics!.fontSize, `${viewLabel} h1 fontSize`).toBe('30px');
      expect(metrics!.fontWeight, `${viewLabel} h1 fontWeight`).toBe('800');
      expect(metrics!.textFill, `${viewLabel} h1 should not have transparent text-fill`).not.toBe('rgba(0, 0, 0, 0)');
      expect(metrics!.left, `${viewLabel} h1 left x alignment`).toBeGreaterThanOrEqual(280);
      expect(metrics!.left, `${viewLabel} h1 left x alignment`).toBeLessThanOrEqual(284);
      expect(metrics!.badButtons, `${viewLabel} non-pill action buttons`).toEqual([]);
    };

    // 1. Home
    await checkTopLevelH1('Home', '.home-view h1');
    await saveShot(page, 'all-01-home');
    allIssues.push(...(await scanScreenDom(page, 'all-01-home')));

    // 2. Omni AI Space (Focus)
    await page.locator('.pill-filters .pill').nth(1).click();
    await page.waitForTimeout(200);
    await checkTopLevelH1('Space (Focus)', '.main-view h1');
    await saveShot(page, 'all-02-space-focus');
    allIssues.push(...(await scanScreenDom(page, 'all-02-space-focus')));

    // 3. Search
    await page.click('[data-testid="nav-search"]');
    await page.waitForTimeout(200);
    await checkTopLevelH1('Search', '.main-view h1');
    await saveShot(page, 'all-03-search');
    allIssues.push(...(await scanScreenDom(page, 'all-03-search')));

    // 4. Favorites (Hero card layout)
    await page.click('[data-testid="nav-favorites"]');
    await page.waitForTimeout(200);
    const favH1 = await page.evaluate(() => {
      const h1 = document.querySelector('.favorites-view h1') as HTMLElement | null;
      if (!h1) return null;
      const cs = window.getComputedStyle(h1);
      return { fontSize: cs.fontSize, fontWeight: cs.fontWeight };
    });
    expect(favH1).toEqual({ fontSize: '30px', fontWeight: '800' });
    await saveShot(page, 'all-04-favorites');
    allIssues.push(...(await scanScreenDom(page, 'all-04-favorites')));

    // 5. All Tracks (Library) + Integrated Scan Button + Batch Bar + Batch Modal + Context Menu
    await page.click('[data-testid="nav-library"]');
    await page.waitForTimeout(200);
    await checkTopLevelH1('All Tracks (Library)', '.main-view h1');
    await saveShot(page, 'all-05-library');
    allIssues.push(...(await scanScreenDom(page, 'all-05-library')));

    // Right-click first track row -> ContextMenu
    const firstTrack = page.locator('.main-view .track-row:not(.track-head)').first();
    await firstTrack.click({ button: 'right' });
    await expect(page.locator('.context-menu')).toBeVisible();
    await page.waitForTimeout(150);
    await saveShot(page, 'all-06-context-menu');
    allIssues.push(...(await scanScreenDom(page, 'all-06-context-menu')));
    await page.keyboard.press('Escape');

    // Select track checkbox -> Batch Bar + Batch Edit Modal
    await page.locator('.main-view .track-head input[type="checkbox"]').check();
    await page.waitForTimeout(150);
    await saveShot(page, 'all-07-library-batch-bar');
    allIssues.push(...(await scanScreenDom(page, 'all-07-library-batch-bar')));
    await page.locator('.batch-edit-btn').click();
    await expect(page.locator('.modal')).toBeVisible();
    await page.waitForTimeout(200);
    await saveShot(page, 'all-08-library-batch-modal');
    allIssues.push(...(await scanScreenDom(page, 'all-08-library-batch-modal')));
    await page.locator('.modal .modal-head .icon-btn').click();

    // 6. Playlists + Create Playlist Modal + Playlist Detail
    await page.click('[data-testid="nav-playlists"]');
    await page.waitForTimeout(200);
    await checkTopLevelH1('Playlists', '.playlists-view h1');
    await saveShot(page, 'all-09-playlists');
    allIssues.push(...(await scanScreenDom(page, 'all-09-playlists')));

    await page.locator('.playlists-view .header .btn-primary').click();
    await expect(page.locator('.modal-backdrop .modal-content')).toBeVisible();
    await page.waitForTimeout(200);
    await saveShot(page, 'all-10-playlists-create-modal');
    allIssues.push(...(await scanScreenDom(page, 'all-10-playlists-create-modal')));
    await page.keyboard.press('Escape');

    await page.locator('.playlist-card').first().click();
    await page.waitForTimeout(200);
    await saveShot(page, 'all-11-playlist-detail');
    allIssues.push(...(await scanScreenDom(page, 'all-11-playlist-detail')));

    // 7. Rooms
    await page.click('[data-testid="nav-rooms"]');
    await page.waitForTimeout(200);
    await checkTopLevelH1('Rooms', '.rooms-view h1');
    await saveShot(page, 'all-12-rooms');
    allIssues.push(...(await scanScreenDom(page, 'all-12-rooms')));

    // 8. Albums + Detail
    await page.click('[data-testid="nav-albums"]');
    await page.waitForTimeout(200);
    await checkTopLevelH1('Albums', '.albums-view h1');
    await saveShot(page, 'all-13-albums');
    allIssues.push(...(await scanScreenDom(page, 'all-13-albums')));
    if (await page.locator('.albums-view .album-card').count()) {
      await page.locator('.albums-view .album-card').first().click();
      await page.waitForTimeout(200);
      await saveShot(page, 'all-14-album-detail');
      allIssues.push(...(await scanScreenDom(page, 'all-14-album-detail')));
    }

    // 9. Artists + Detail
    await page.click('[data-testid="nav-artists"]');
    await page.waitForTimeout(200);
    await checkTopLevelH1('Artists', '.artists-view h1');
    await saveShot(page, 'all-15-artists');
    allIssues.push(...(await scanScreenDom(page, 'all-15-artists')));
    if (await page.locator('.artists-view .artist-card').count()) {
      await page.locator('.artists-view .artist-card').first().click();
      await page.waitForTimeout(200);
      await saveShot(page, 'all-16-artist-detail');
      allIssues.push(...(await scanScreenDom(page, 'all-16-artist-detail')));
    }

    // 10. Download (Flush-left h1 alignment!)
    await page.click('[data-testid="nav-download"]');
    await page.waitForTimeout(200);
    await checkTopLevelH1('Download', '.download-container h1');
    await saveShot(page, 'all-17-download');
    allIssues.push(...(await scanScreenDom(page, 'all-17-download')));

    // 11. Shazam (Flush-left h1 alignment!)
    await page.click('[data-testid="nav-shazam"]');
    await page.waitForTimeout(200);
    await checkTopLevelH1('Shazam', '.shazam-view h1');
    await saveShot(page, 'all-18-shazam');
    allIssues.push(...(await scanScreenDom(page, 'all-18-shazam')));

    // 12. Lyrics (Flush-left h1 alignment!)
    await page.click('[data-testid="nav-lyrics"]');
    await page.waitForTimeout(200);
    await checkTopLevelH1('Lyrics', '.lyrics-container h1');
    await saveShot(page, 'all-19-lyrics');
    allIssues.push(...(await scanScreenDom(page, 'all-19-lyrics')));

    // 13. Equalizer (Flush-left h1 alignment + toggle-switch!)
    await page.click('[data-testid="nav-eq"]');
    await page.waitForTimeout(200);
    await checkTopLevelH1('Equalizer', '.eq-view h1');
    await saveShot(page, 'all-20-equalizer');
    allIssues.push(...(await scanScreenDom(page, 'all-20-equalizer')));

    // 14. Queue (via PlayerBar .btn-queue)
    await page.locator('.player-bar .btn-queue').click();
    await expect(page.locator('.queue-view')).toBeVisible();
    await page.waitForTimeout(200);
    await checkTopLevelH1('Queue', '.queue-view h1');
    await saveShot(page, 'all-21-queue');
    allIssues.push(...(await scanScreenDom(page, 'all-21-queue')));

    // 15. Settings (Flush-left h1 alignment + AI Memories Trash2 icon-btn + pill buttons!)
    await page.click('[data-testid="nav-settings"]');
    await page.waitForTimeout(250);
    await checkTopLevelH1('Settings', '.settings-view h1');
    await saveShot(page, 'all-22-settings-top');
    allIssues.push(...(await scanScreenDom(page, 'all-22-settings-top')));
    await page.locator('.settings-view').evaluate((el) => {
      el.scrollTop = el.scrollHeight;
    });
    await page.waitForTimeout(200);
    await saveShot(page, 'all-23-settings-bottom');
    allIssues.push(...(await scanScreenDom(page, 'all-23-settings-bottom')));
    await ctx.close();

    // 16. WelcomeModal (first-run experience)
    const welcomeCtx = await browser.newContext({ viewport: { width: 1440, height: 900 } });
    const welcomePage = await welcomeCtx.newPage();
    await setupTauriMock(welcomePage);
    await welcomePage.addInitScript(() => {
      localStorage.removeItem('omni_tour_completed');
    });
    await welcomePage.goto('/');
    await expect(welcomePage.locator('.welcome-modal')).toBeVisible();
    await welcomePage.waitForTimeout(350);
    await saveShot(welcomePage, 'all-24-welcome-modal');
    allIssues.push(...(await scanScreenDom(welcomePage, 'all-24-welcome-modal')));
    await welcomeCtx.close();

    expect(allIssues, `Visual/CSS defects found across tabs:\n${JSON.stringify(allIssues, null, 2)}`).toEqual([]);
  });

  test('Multi-Breakpoint Responsive & Auto-Layout Matrix (320x480 Min Floor, 360x800, 768x1024, 1024x720, 1150x760 3-Pane, MiniPlayer)', async ({
    browser,
  }) => {
    test.setTimeout(150000);
    const allIssues: AuditIssue[] = [];

    // ─── A0. Minimum Window Floor (320x480 — W3C WCAG 2.1 Reflow / Smallest Smartphone Viewport) ───
    const minWelcomeCtx = await browser.newContext({ viewport: { width: 320, height: 480 } });
    const minWelcomePage = await minWelcomeCtx.newPage();
    await setupTauriMock(minWelcomePage);
    await minWelcomePage.addInitScript(() => {
      localStorage.removeItem('omni_tour_completed');
    });
    await minWelcomePage.goto('/');
    await expect(minWelcomePage.locator('.welcome-modal')).toBeVisible();
    await minWelcomePage.waitForTimeout(200);
    await saveShot(minWelcomePage, '320x480-welcome-modal');
    allIssues.push(...(await scanScreenDom(minWelcomePage, '320x480-welcome-modal')));
    await minWelcomeCtx.close();

    const minCtx = await browser.newContext({ viewport: { width: 320, height: 480 } });
    const minPage = await minCtx.newPage();
    await setupTauriMock(minPage);
    await seedRichMockData(minPage, { isGuest: false, selfDeviceId: 'desktop' });
    await minPage.goto('/');
    await expect(minPage.locator('.sidebar')).toBeVisible();
    await minPage.waitForTimeout(220);
    await saveShot(minPage, '320x480-home');
    allIssues.push(...(await scanScreenDom(minPage, '320x480-home')));

    // Search + Results at 320x480
    await minPage.click('[data-testid="nav-search"]');
    await minPage.waitForTimeout(180);
    allIssues.push(...(await scanScreenDom(minPage, '320x480-search-browse')));
    await minPage.locator('.main-view .search input').fill('Nàng Thơ');
    await minPage.waitForTimeout(420);
    allIssues.push(...(await scanScreenDom(minPage, '320x480-search-results')));

    // Library + Batch Bar + Batch Edit Modal at 320x480
    await minPage.click('[data-testid="nav-library"]');
    await minPage.waitForTimeout(180);
    allIssues.push(...(await scanScreenDom(minPage, '320x480-library')));
    await minPage.locator('.main-view .track-head input[type="checkbox"]').check();
    await minPage.waitForTimeout(150);
    allIssues.push(...(await scanScreenDom(minPage, '320x480-library-batch-bar')));
    await minPage.locator('.batch-edit-btn').click();
    await expect(minPage.locator('.modal')).toBeVisible();
    await minPage.waitForTimeout(150);
    allIssues.push(...(await scanScreenDom(minPage, '320x480-library-batch-modal')));
    await minPage.keyboard.press('Escape');

    // Remaining navigation views (scroll top nav smoothly via scrollIntoViewIfNeeded)
    for (const navId of [
      'favorites',
      'playlists',
      'albums',
      'artists',
      'download',
      'shazam',
      'lyrics',
      'eq',
      'settings',
    ]) {
      const link = minPage.locator(`[data-testid="nav-${navId}"]`);
      await link.scrollIntoViewIfNeeded();
      await link.click();
      await minPage.waitForTimeout(160);
      allIssues.push(...(await scanScreenDom(minPage, `320x480-${navId}`)));
    }

    // Queue via PlayerBar More menu + AI Context Drawer at 320x480
    await minPage.locator('.player-bar .btn-more').click();
    await expect(minPage.locator('.more-menu')).toBeVisible();
    await minPage.locator('.more-menu .more-menu-item').nth(2).click();
    await expect(minPage.locator('.queue-view')).toBeVisible();
    await minPage.waitForTimeout(160);
    allIssues.push(...(await scanScreenDom(minPage, '320x480-queue')));

    await minPage.click('[data-testid="btn-omni-context"]');
    await expect(minPage.locator('.context-pane')).toBeVisible();
    await minPage.waitForTimeout(180);
    allIssues.push(...(await scanScreenDom(minPage, '320x480-ai-context-drawer')));
    await minPage.locator('.mobile-close-pane').click();
    await expect(minPage.locator('.context-pane')).toHaveCount(0);

    // Rooms + Create Room Modal + RoomView + Edit Room Modal + Add-Track / Request Modals at 320x480
    const roomsNav = minPage.locator('[data-testid="nav-rooms"]');
    await roomsNav.scrollIntoViewIfNeeded();
    await roomsNav.click();
    await minPage.waitForTimeout(200);
    await saveShot(minPage, '320x480-rooms');
    const minRoomsToolbarBox = await minPage.getByTestId('rooms-filter-toolbar').boundingBox();
    expect(minRoomsToolbarBox).not.toBeNull();
    expect(minRoomsToolbarBox!.height).toBeLessThanOrEqual(82);
    expect(minRoomsToolbarBox!.x + minRoomsToolbarBox!.width).toBeLessThanOrEqual(320);
    allIssues.push(...(await scanScreenDom(minPage, '320x480-rooms')));

    await minPage.locator('.rooms-view .header .btn-primary').click();
    await expect(minPage.locator('.rooms-view dialog[open], [role="dialog"][aria-modal="true"]').first()).toBeVisible();
    await minPage.waitForTimeout(300);
    await saveShot(minPage, '320x480-create-room-modal');
    allIssues.push(...(await scanScreenDom(minPage, '320x480-create-room-modal')));
    await minPage.keyboard.press('Escape');

    await minPage.locator('.room-card').first().locator('.join-btn').click();
    await expect(minPage.locator('.room-view')).toBeVisible();
    await minPage.waitForTimeout(240);
    await saveShot(minPage, '320x480-room-view');
    allIssues.push(...(await scanScreenDom(minPage, '320x480-room-view')));

    const editRoomBtn = minPage.getByTestId('room-edit-btn');
    await expect(editRoomBtn).toBeVisible();
    await editRoomBtn.click();
    await expect(minPage.getByTestId('edit-room-dialog')).toBeVisible();
    await minPage.waitForTimeout(280);
    await saveShot(minPage, '320x480-edit-room-modal');
    allIssues.push(...(await scanScreenDom(minPage, '320x480-edit-room-modal')));
    await minPage.keyboard.press('Escape');

    await minPage.locator('.queue-section .section-actions .btn-primary').click();
    await expect(minPage.locator('.track-picker-modal')).toBeVisible();
    await minPage.getByTestId('room-add-track-search-input').fill('Lạ Lùng');
    await minPage.waitForTimeout(380);
    await saveShot(minPage, '320x480-room-add-track-modal');
    allIssues.push(...(await scanScreenDom(minPage, '320x480-room-add-track-modal')));
    await minPage.keyboard.press('Escape');

    await minPage.locator('.tabs-bar .tab-btn').nth(1).click();
    await minPage.waitForTimeout(180);
    allIssues.push(...(await scanScreenDom(minPage, '320x480-room-requests-tab')));

    await minPage.locator('.tabs-bar .tab-btn').nth(2).click();
    await minPage.waitForTimeout(180);
    allIssues.push(...(await scanScreenDom(minPage, '320x480-room-members-tab')));
    await minCtx.close();

    // ─── A. Small Mobile (360x800): Every View + Unified Room Picker Modals + Mobile AI Drawer ───
    const mobileWelcomeCtx = await browser.newContext({ viewport: { width: 360, height: 800 } });
    const mobileWelcomePage = await mobileWelcomeCtx.newPage();
    await setupTauriMock(mobileWelcomePage);
    await mobileWelcomePage.addInitScript(() => {
      localStorage.removeItem('omni_tour_completed');
    });
    await mobileWelcomePage.goto('/');
    await expect(mobileWelcomePage.locator('.welcome-modal')).toBeVisible();
    await mobileWelcomePage.waitForTimeout(200);
    allIssues.push(...(await scanScreenDom(mobileWelcomePage, '360-welcome-modal')));
    await mobileWelcomeCtx.close();

    const mCtx = await browser.newContext({ viewport: { width: 360, height: 800 } });
    const mPage = await mCtx.newPage();
    await setupTauriMock(mPage);
    await seedRichMockData(mPage, { isGuest: false, selfDeviceId: 'desktop' });
    await mPage.goto('/');
    await expect(mPage.locator('.sidebar')).toBeVisible();
    await mPage.waitForTimeout(250);
    allIssues.push(...(await scanScreenDom(mPage, '360-home')));

    // Search (Genre Browse + Library + YouTube Results)
    await mPage.click('[data-testid="nav-search"]');
    await mPage.waitForTimeout(200);
    allIssues.push(...(await scanScreenDom(mPage, '360-search-browse')));
    await mPage.locator('.main-view .search input').fill('Nàng Thơ');
    await mPage.waitForTimeout(450);
    allIssues.push(...(await scanScreenDom(mPage, '360-search-results')));

    // Favorites
    await mPage.click('[data-testid="nav-favorites"]');
    await mPage.waitForTimeout(200);
    allIssues.push(...(await scanScreenDom(mPage, '360-favorites')));

    // Library (All Tracks) + Batch Modal
    await mPage.click('[data-testid="nav-library"]');
    await mPage.waitForTimeout(200);
    allIssues.push(...(await scanScreenDom(mPage, '360-library')));
    await mPage.locator('.main-view .track-head input[type="checkbox"]').check();
    await mPage.waitForTimeout(150);
    allIssues.push(...(await scanScreenDom(mPage, '360-library-batch-bar')));
    await mPage.locator('.batch-edit-btn').click();
    await expect(mPage.locator('.modal')).toBeVisible();
    await mPage.waitForTimeout(150);
    allIssues.push(...(await scanScreenDom(mPage, '360-library-batch-modal')));
    await mPage.keyboard.press('Escape');

    // Playlists + Detail
    await mPage.click('[data-testid="nav-playlists"]');
    await mPage.waitForTimeout(200);
    allIssues.push(...(await scanScreenDom(mPage, '360-playlists')));
    await mPage.locator('.playlist-card').first().click();
    await mPage.waitForTimeout(200);
    allIssues.push(...(await scanScreenDom(mPage, '360-playlist-detail')));

    // Albums, Artists, Download, Shazam, Lyrics, Equalizer, Settings
    for (const navId of ['albums', 'artists', 'download', 'shazam', 'lyrics', 'eq', 'settings']) {
      await mPage.click(`[data-testid="nav-${navId}"]`);
      await mPage.waitForTimeout(180);
      allIssues.push(...(await scanScreenDom(mPage, `360-${navId}`)));
    }

    // Queue via mobile PlayerBar More menu
    await mPage.locator('.player-bar .btn-more').click();
    await expect(mPage.locator('.more-menu')).toBeVisible();
    await mPage.locator('.more-menu .more-menu-item').nth(2).click();
    await expect(mPage.locator('.queue-view')).toBeVisible();
    await mPage.waitForTimeout(180);
    allIssues.push(...(await scanScreenDom(mPage, '360-queue')));

    // Mobile AI Context Drawer full-width overlay
    await mPage.click('[data-testid="btn-omni-context"]');
    await expect(mPage.locator('.context-pane')).toBeVisible();
    await mPage.waitForTimeout(200);
    allIssues.push(...(await scanScreenDom(mPage, '360-ai-context-drawer')));
    await mPage.locator('.mobile-close-pane').click();
    await expect(mPage.locator('.context-pane')).toHaveCount(0);

    // Rooms + RoomView + Unified Add-Track Modal ([Both | Library | YouTube]) + Request-Song Modal on 360x800
    await mPage.click('[data-testid="nav-rooms"]');
    await mPage.waitForTimeout(200);
    allIssues.push(...(await scanScreenDom(mPage, '360-rooms')));
    await mPage.locator('.room-card').first().locator('.join-btn').click();
    await expect(mPage.locator('.room-view')).toBeVisible();
    await mPage.waitForTimeout(250);
    await saveShot(mPage, '360-room-view');
    allIssues.push(...(await scanScreenDom(mPage, '360-room-view')));

    // Open Unified Add-Track Modal and search YouTube + Library at 360x800
    await mPage.locator('.queue-section .section-actions .btn-primary').click();
    await expect(mPage.locator('.track-picker-modal')).toBeVisible();
    await mPage.getByTestId('room-add-track-search-input').fill('Lạ Lùng');
    await mPage.waitForTimeout(420);
    await saveShot(mPage, '360-room-add-track-modal');
    allIssues.push(...(await scanScreenDom(mPage, '360-room-add-track-modal')));
    await mPage.keyboard.press('Escape');

    // Switch to Requests tab and open Unified Request-Song Modal at 360x800
    await mPage.locator('.tabs-bar .tab-btn').nth(1).click();
    await mPage.waitForTimeout(200);
    allIssues.push(...(await scanScreenDom(mPage, '360-room-requests-tab')));
    await mPage.locator('.requests-section .section-actions .btn-primary').click();
    await expect(mPage.locator('.track-picker-modal')).toBeVisible();
    await mPage.getByTestId('room-request-song-search-input').fill('Lạ Lùng');
    await mPage.waitForTimeout(420);
    await saveShot(mPage, '360-room-request-modal');
    allIssues.push(...(await scanScreenDom(mPage, '360-room-request-modal')));
    await mPage.keyboard.press('Escape');

    // Members tab at 360x800
    await mPage.locator('.tabs-bar .tab-btn').nth(2).click();
    await mPage.waitForTimeout(200);
    allIssues.push(...(await scanScreenDom(mPage, '360-room-members-tab')));
    await mCtx.close();

    // ─── A2. Narrow Desktop Window / Split-Screen (680x760 — Symmetric 3-Col PlayerBar + Unclipped Top Nav + Visible Idle Subtitle) ───
    const nCtx = await browser.newContext({ viewport: { width: 680, height: 760 } });
    const nPage = await nCtx.newPage();
    await setupTauriMock(nPage);
    await seedRichMockData(nPage, { isGuest: false, selfDeviceId: 'desktop' });
    await nPage.goto('/');
    await expect(nPage.locator('.sidebar')).toBeVisible();
    await nPage.waitForTimeout(220);
    const narrowIdleMetrics = await nPage.evaluate(() => {
      const artistEl = document.querySelector('.player-bar .now-playing .track-artist') as HTMLElement | null;
      const coverEl = document.querySelector('.player-bar .now-playing .cover') as HTMLElement | null;
      const buttonsEl = document.querySelector('.player-bar .buttons') as HTMLElement | null;
      const settingsNav = document.querySelector('[data-testid="nav-settings"]') as HTMLElement | null;
      const artistRect = artistEl?.getBoundingClientRect();
      const coverRect = coverEl?.getBoundingClientRect();
      const buttonsRect = buttonsEl?.getBoundingClientRect();
      const settingsRect = settingsNav?.getBoundingClientRect();
      return {
        artistHeight: artistRect ? artistRect.height : 0,
        coverWidth: coverRect ? coverRect.width : 0,
        buttonsCenterOffset: buttonsRect ? Math.abs((buttonsRect.left + buttonsRect.right) / 2 - 340) : 999,
        settingsRight: settingsRect ? settingsRect.right : 9999,
      };
    });
    expect(narrowIdleMetrics.artistHeight).toBeGreaterThan(12);
    expect(narrowIdleMetrics.coverWidth).toBeGreaterThanOrEqual(36);
    expect(narrowIdleMetrics.buttonsCenterOffset).toBeLessThanOrEqual(4);
    expect(narrowIdleMetrics.settingsRight).toBeLessThanOrEqual(680);
    await saveShot(nPage, '680-narrow-window-home');
    allIssues.push(...(await scanScreenDom(nPage, '680-home')));
    await nPage.click('[data-testid="nav-rooms"]');
    await nPage.waitForTimeout(180);
    await saveShot(nPage, '680-narrow-window-rooms');
    const narrowRoomsToolbarBox = await nPage.getByTestId('rooms-filter-toolbar').boundingBox();
    expect(narrowRoomsToolbarBox).not.toBeNull();
    expect(narrowRoomsToolbarBox!.height).toBeLessThanOrEqual(40);
    await nPage.getByTestId('rooms-mode-filter').locator('button.select-trigger').click();
    await expect(nPage.locator('[role="listbox"]')).toBeVisible();
    await nPage.locator('[role="option"]').nth(2).click();
    await expect(nPage.getByTestId('rooms-reset-filters')).toBeVisible();
    await nPage.getByTestId('rooms-reset-filters').click();
    await expect(nPage.getByTestId('rooms-reset-filters')).toHaveCount(0);
    allIssues.push(...(await scanScreenDom(nPage, '680-rooms-list')));
    await nPage.locator('.room-card').first().locator('.join-btn').click();
    await expect(nPage.locator('.room-view')).toBeVisible();
    await nPage.waitForTimeout(220);
    await saveShot(nPage, '680-narrow-window-room');
    allIssues.push(...(await scanScreenDom(nPage, '680-room-view')));
    await nCtx.close();

    // ─── B. Tablet (768x1024 — Auto-Collapsed 80px Rail + Desktop PlayerBar) ───
    const tCtx = await browser.newContext({ viewport: { width: 768, height: 1024 } });
    const tPage = await tCtx.newPage();
    await setupTauriMock(tPage);
    await seedRichMockData(tPage, { isGuest: false, selfDeviceId: 'desktop' });
    await tPage.goto('/');
    await expect(tPage.locator('.sidebar.collapsed')).toBeVisible();
    for (const navId of ['home', 'search', 'library', 'playlists', 'eq', 'settings', 'rooms']) {
      await tPage.click(`[data-testid="nav-${navId}"]`);
      await tPage.waitForTimeout(180);
      allIssues.push(...(await scanScreenDom(tPage, `768-${navId}`)));
    }
    await tPage.locator('.room-card').first().locator('.join-btn').click();
    await expect(tPage.locator('.room-view')).toBeVisible();
    await tPage.waitForTimeout(220);
    await saveShot(tPage, '768-room-view');
    allIssues.push(...(await scanScreenDom(tPage, '768-room-view')));
    await tCtx.close();

    // ─── C. Compact Laptop (1024x720) & 3-Pane Split Laptop (1150x760: Sidebar + Narrow @container app-main + AI Context Pane) ───
    for (const vp of [
      { width: 1024, height: 720, tag: '1024x720' },
      { width: 1150, height: 760, tag: '1150x760-3pane' },
    ]) {
      const cCtx = await browser.newContext({ viewport: { width: vp.width, height: vp.height } });
      const cPage = await cCtx.newPage();
      await setupTauriMock(cPage);
      await seedRichMockData(cPage, { isGuest: false, selfDeviceId: 'desktop' });
      await cPage.goto('/');
      await expect(cPage.locator('.sidebar')).toBeVisible();
      if (!(await cPage.locator('.context-pane').isVisible())) {
        await cPage.click('[data-testid="btn-omni-context"]');
      }
      await expect(cPage.locator('.context-pane')).toBeVisible();
      await cPage.waitForTimeout(200);

      // At 1150x760, Sidebar (250px) + ContextPane (380px) leaves ~520px (< 640px) for .app-main,
      // verifying @container app-main (inline-size < 640px) adapts views despite viewport > 720px!
      if (vp.width === 1150) {
        await cPage.click('[data-testid="nav-library"]');
        await cPage.waitForTimeout(200);
        const containerAdapted = await cPage.evaluate(() => {
          const appMain = document.querySelector('.app-main') as HTMLElement | null;
          const colAlbum = document.querySelector('.main-view .col-album') as HTMLElement | null;
          return {
            mainWidth: appMain ? Math.round(appMain.getBoundingClientRect().width) : 0,
            albumDisplay: colAlbum ? window.getComputedStyle(colAlbum).display : 'missing',
          };
        });
        expect(containerAdapted.mainWidth).toBeLessThan(640);
        expect(containerAdapted.albumDisplay).toBe('none');
      }

      for (const navId of ['home', 'search', 'favorites', 'library', 'playlists', 'eq', 'settings', 'rooms']) {
        await cPage.click(`[data-testid="nav-${navId}"]`);
        await cPage.waitForTimeout(180);
        allIssues.push(...(await scanScreenDom(cPage, `${vp.tag}-${navId}`)));
      }
      await cPage.locator('.room-card').first().locator('.join-btn').click();
      await expect(cPage.locator('.room-view')).toBeVisible();
      await cPage.waitForTimeout(220);
      allIssues.push(...(await scanScreenDom(cPage, `${vp.tag}-room-view`)));
      await cCtx.close();
    }

    // ─── D. Square MiniPlayer (340x340) with Room <-> Personal Switcher ───
    const miniCtx = await browser.newContext({ viewport: { width: 340, height: 340 } });
    const miniPage = await miniCtx.newPage();
    await setupTauriMock(miniPage);
    await seedRichMockData(miniPage, { isGuest: false, selfDeviceId: 'desktop' });
    await miniPage.goto('/');
    await miniPage.click('[data-testid="nav-rooms"]');
    await miniPage.locator('.room-card').first().locator('.join-btn').click();
    await expect(miniPage.locator('.room-view')).toBeVisible();
    await miniPage.evaluate(() => {
      document.dispatchEvent(new CustomEvent('toggleMiniPlayer'));
    });
    await expect(miniPage.locator('.mini-player-container')).toBeVisible();
    await expect(miniPage.locator('.mini-source-switcher')).toBeAttached();
    await miniPage.locator('.mini-player-container').hover();
    await miniPage.waitForTimeout(320);
    await saveShot(miniPage, '340-mini-player');
    allIssues.push(...(await scanScreenDom(miniPage, '340-mini-player')));
    await miniCtx.close();

    expect(
      allIssues,
      `Responsive/Auto-Layout issues across breakpoints:\n${JSON.stringify(allIssues, null, 2)}`,
    ).toEqual([]);
  });
});
