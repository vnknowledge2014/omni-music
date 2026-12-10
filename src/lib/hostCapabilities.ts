/**
 * Which backend commands exist only on the desktop host.
 *
 * The same Svelte app runs in the Tauri WebView and in a browser. The browser
 * reaches Rust over HTTP, and that surface deliberately exposes a subset:
 * anything that writes to the filesystem, touches the OS keychain, drives the
 * window, or records from the microphone stays desktop-only.
 *
 * Calling one of these from a browser answers 403 and the UI surfaced it as a
 * raw `BackendError: command '…' is not exposed over HTTP`. A control the user
 * can press must either work or say why it cannot — never fail in backend
 * vocabulary.
 *
 * `src/test/hostCapabilities.test.ts` reads the Rust allowlist and fails if
 * this list and that one ever disagree, so the two cannot drift apart.
 */
export const DESKTOP_ONLY_COMMANDS = [
  // Filesystem writes and library management
  'scan_folder',
  'import_files',
  'delete_track',
  'fix_metadata',
  'remove_library_folder',
  'convert_stream_to_download',
  'process_download_followup',
  // Matches a YouTube id against copies already in the local library; a
  // browser client has no library of its own to match against.
  'resolve_stream_matches',
  // Warms the desktop engine's stream-URL cache; a browser plays through its
  // own <audio> element and has nothing to warm.
  'prefetch_stream',
  // OS keychain
  'set_api_key',
  'has_api_key',
  'clear_api_key',
  // Streaming YouTube search via desktop Tauri IPC event emitter
  'stream_youtube_search',
  // OS and window integration
  'set_mini_player',
  'install_siri_shortcut',
  'get_pending_deep_link',
  'update_os_metadata',
  'update_os_playback_state',
  'open_web_ui',
  'get_server_info',
  // Widening the server's own network exposure is a decision for the person
  // at the machine — a browser client must not be able to make it remotely.
  'set_lan_access',
  'set_guest_access',
  'rotate_guest_token',
  // Native audio engine — the browser plays through its own <audio> element
  'audio_play',
  'audio_pause',
  'audio_resume',
  'audio_seek',
  'audio_set_volume',
  'audio_set_eq_band',
  'audio_switch_source',
  'fingerprint_stream',
  // Microphone capture
  'shazam_recognize',
  'shazam_stop',
  // Local Python + PyTorch
  'align_lyrics_with_ai',
  // Remote agent pairing (physical desktop UI only)
  'list_paired_devices_cmd',
  'start_pairing_cmd',
  // Local System-1 Laya daemon (desktop-only)
  'get_system_one_status',
  'set_system_one_enabled',
  // GAP Supergraph Child-Node Federation controls (host:desktop only)
  'get_federation_status',
  'set_federation_inbound_enabled',
  'rotate_federation_peer_token',
  // Unified Graph Agent Protocol (GAP-QL) desktop IPC gateway
  'gap_execute',
] as const

export type DesktopOnlyCommand = (typeof DESKTOP_ONLY_COMMANDS)[number]

export function isDesktopOnly(command: string): boolean {
  return (DESKTOP_ONLY_COMMANDS as readonly string[]).includes(command)
}

import { i18n } from './i18n/index.svelte'

export const DESKTOP_ONLY_FALLBACK = 'This feature is only available in the desktop app'

/** User-facing reason, in the app's language or fallback. */
export const DESKTOP_ONLY_MESSAGE = DESKTOP_ONLY_FALLBACK

export function getDesktopOnlyMessage(featureName?: string): string {
  try {
    const msg = i18n.t('settings.desktopOnly')
    if (msg && msg !== 'settings.desktopOnly') {
      return featureName ? `${featureName}: ${msg}` : msg
    }
  } catch {
    // Fall back to static string if i18n context is unavailable
  }
  return featureName ? `${featureName}: ${DESKTOP_ONLY_FALLBACK}` : DESKTOP_ONLY_FALLBACK
}

