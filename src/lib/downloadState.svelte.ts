import { subscribe } from './backend'
/**
 * Global download state — singleton that persists across tab switches.
 * Import this anywhere to read/update download progress.
 */

export type DownloadPhase = 'idle' | 'downloading' | 'converting' | 'processing' | 'done' | 'error';

interface DownloadState {
  phase: DownloadPhase;
  percent: number;       // 0-100
  title: string;         // e.g. "video title" or URL
  errorMessage: string;
}

let phase: DownloadPhase = $state('idle');
let percent = $state(0);
let title = $state('');
let errorMessage = $state('');
let _autoClearTimer: ReturnType<typeof setTimeout> | null = null;

// Listen for Tauri events from the Rust backend
let _initialized = false;
function ensureListeners() {
  if (_initialized) return;
  _initialized = true;

  subscribe<{ phase: string; percent: number; title: string; error?: string }>(
    'download_progress',
    (event) => {
      const p = event.payload;
      phase = p.phase as DownloadPhase;
      percent = Math.round(p.percent);
      if (p.title) title = p.title;
      if (p.error) errorMessage = p.error;

      // Auto-clear after 5s when done
      if (phase === 'done') {
        if (_autoClearTimer) clearTimeout(_autoClearTimer);
        _autoClearTimer = setTimeout(() => {
          phase = 'idle';
          percent = 0;
          title = '';
          errorMessage = '';
        }, 5000);
      }
    },
  );
}

ensureListeners();

export const downloadState = {
  get phase() { return phase; },
  get percent() { return percent; },
  get title() { return title; },
  get errorMessage() { return errorMessage; },
  get isActive() { return phase !== 'idle'; },

  /** Reset state manually */
  reset() {
    phase = 'idle';
    percent = 0;
    title = '';
    errorMessage = '';
    if (_autoClearTimer) {
      clearTimeout(_autoClearTimer);
      _autoClearTimer = null;
    }
  },
};
