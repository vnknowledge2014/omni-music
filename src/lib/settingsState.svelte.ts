import { safeLocalGet, safeLocalSet } from './storage';

export const DEFAULT_MENU_IDS = [
  'home',
  'search',
  'favorites',
  'library',
  'playlists',
  'rooms',
  'albums',
  'artists',
  'download',
  'shazam',
  'lyrics',
  'eq',
  'settings'
];

export const DEFAULT_API_BASE_URL = 'http://localhost:11434'
/** Must match DEFAULT_MODEL in src-tauri/src/app_settings.rs. */
export const DEFAULT_AGENT_MODEL = 'ollama/llama3'
/** Must match DEFAULT_SYSTEM_ONE_URL in src-tauri/src/app_settings.rs. */
export const DEFAULT_SYSTEM_ONE_URL = 'http://127.0.0.1:8788/v1/systemone';

export type DownloadQuality = 'bestaudio' | '192k' | '128k';

/** Download quality chosen in Settings; consumed by every download call site. */
export function getDownloadQuality(): DownloadQuality {
  const saved = safeLocalGet('omni_download_quality');
  return saved === '192k' || saved === '128k' ? saved : 'bestaudio';
}

export function setDownloadQuality(value: DownloadQuality) {
  safeLocalSet('omni_download_quality', value);
}

/** Whether downloads run the iTunes/MusicBrainz/LLM metadata lookup. */
export function getAutoFixMetadata(): boolean {
  return safeLocalGet('omni_auto_fix_metadata') !== 'false';
}

export function setAutoFixMetadata(value: boolean) {
  safeLocalSet('omni_auto_fix_metadata', String(value));
}

class SettingsState {
  sidebarOrder = $state<string[]>([]);

  constructor() {
    try {
      const saved = safeLocalGet('omni_sidebar_order');
      if (saved) {
        this.sidebarOrder = JSON.parse(saved);
      }
    } catch(e) {
      console.error("Failed to parse sidebar order", e);
    }
  }

  saveSidebarOrder(order: string[]) {
    this.sidebarOrder = order;
    safeLocalSet('omni_sidebar_order', JSON.stringify(order));
  }
}

export const settingsState = new SettingsState();
