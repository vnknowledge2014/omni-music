import { safeLocalGet, safeLocalSet } from './storage';
import {
  getFederationStatus,
  rotateFederationPeerToken,
  setFederationInboundEnabled,
  type FederationStatus,
} from './backend';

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

export type SystemOneProviderId = 'auto' | 'ollama' | 'gemini' | 'laya_serve' | 'jev_lts' | 'jev_custom' | 'laya_daemon';
export const DEFAULT_SYSTEM_ONE_PROVIDER: SystemOneProviderId = 'auto';
export const DEFAULT_OLLAMA_SYSTEM_ONE_URL = 'http://127.0.0.1:11434';
export const DEFAULT_OLLAMA_SYSTEM_ONE_MODEL = 'laya:322m-multilingual-bf16';
export const DEFAULT_GEMINI_SYSTEM_ONE_URL = 'https://generativelanguage.googleapis.com';
export const DEFAULT_GEMINI_SYSTEM_ONE_MODEL = 'gemini-decision-2';
export const DEFAULT_LAYA_SERVE_SYSTEM_ONE_URL = 'http://127.0.0.1:8000';
export const DEFAULT_LAYA_SERVE_SYSTEM_ONE_MODEL = 'convaiinnovations/laya';
export const DEFAULT_JEV_LTS_SYSTEM_ONE_URL = 'http://127.0.0.1:8000/v1/systemone';
export const DEFAULT_JEV_LTS_SYSTEM_ONE_MODEL = 'jev-1.16.0';
export const DEFAULT_JEV_SYSTEM_ONE_URL = 'http://127.0.0.1:8000/v1/systemone';
export const DEFAULT_JEV_SYSTEM_ONE_MODEL = 'jev-latest';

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

/** Whether plain lyrics trigger background Whisper forced-alignment automatically on desktop. */
export function getAutoAiLyricsSync(): boolean {
  return safeLocalGet('omni_auto_ai_lyrics_sync') === 'true';
}

export function setAutoAiLyricsSync(value: boolean) {
  safeLocalSet('omni_auto_ai_lyrics_sync', String(value));
}

class SettingsState {
  sidebarOrder = $state<string[]>([]);
  federationStatus = $state<FederationStatus | null>(null);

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

  async refreshFederationStatus(): Promise<FederationStatus> {
    const status = await getFederationStatus();
    this.federationStatus = status;
    return status;
  }

  async setFederationInbound(enabled: boolean): Promise<FederationStatus> {
    const status = await setFederationInboundEnabled(enabled);
    this.federationStatus = status;
    return status;
  }

  async rotateFederationToken(): Promise<FederationStatus> {
    const status = await rotateFederationPeerToken();
    this.federationStatus = status;
    return status;
  }
}

export type { FederationStatus };
export const settingsState = new SettingsState();
