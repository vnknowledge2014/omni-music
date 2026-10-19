export const DEFAULT_MENU_IDS = [
  'home',
  'search',
  'favorites',
  'library',
  'playlists',
  'albums',
  'artists',
  'download',
  'shazam',
  'lyrics',
  'eq',
  'settings'
];

export const DEFAULT_API_BASE_URL = 'http://localhost:11434';
/** Must match DEFAULT_MODEL in src-tauri/src/app_settings.rs. */
export const DEFAULT_AGENT_MODEL = 'ollama/llama3';

export type DownloadQuality = 'bestaudio' | '192k' | '128k';

/** Download quality chosen in Settings; consumed by every download call site. */
export function getDownloadQuality(): DownloadQuality {
  const saved = localStorage.getItem('omni_download_quality');
  return saved === '192k' || saved === '128k' ? saved : 'bestaudio';
}

export function setDownloadQuality(value: DownloadQuality) {
  localStorage.setItem('omni_download_quality', value);
}

/** Whether downloads run the iTunes/MusicBrainz/LLM metadata lookup. */
export function getAutoFixMetadata(): boolean {
  return localStorage.getItem('omni_auto_fix_metadata') !== 'false';
}

export function setAutoFixMetadata(value: boolean) {
  localStorage.setItem('omni_auto_fix_metadata', String(value));
}

class SettingsState {
  sidebarOrder = $state<string[]>([]);

  constructor() {
    try {
      const saved = localStorage.getItem('omni_sidebar_order');
      if (saved) {
        this.sidebarOrder = JSON.parse(saved);
      }
    } catch(e) {
      console.error("Failed to parse sidebar order", e);
    }
  }

  saveSidebarOrder(order: string[]) {
    this.sidebarOrder = order;
    localStorage.setItem('omni_sidebar_order', JSON.stringify(order));
  }
}

export const settingsState = new SettingsState();
