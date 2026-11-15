import en from './locales/en.json';
import vi from './locales/vi.json';
import zh from './locales/zh.json';
import { safeLocalGet, safeLocalSet } from '../storage';

const dictionaries = { en, vi, zh };
export type Locale = keyof typeof dictionaries;

class I18nStore {
  locale: Locale = $state('vi');

  get t() {
    return (key: string, vars?: Record<string, unknown>) => {
      // Resolve nested keys (e.g., 'sidebar.home')
      let text = key.split('.').reduce((o: any, i) => o?.[i], dictionaries[this.locale]);
      
      if (text === undefined || text === null) {
        return key;
      }

      // Interpolate variables (e.g., "Found {count} tracks" -> "Found 5 tracks")
      if (vars && typeof text === 'string') {
        for (const [k, v] of Object.entries(vars)) {
          if (v !== undefined) {
            text = text.replace(new RegExp(`\\{${k}\\}`, 'g'), () => String(v));
          }
        }
      }
      return text as string;
    };
  }

  setLocale(lang: Locale) {
    this.locale = lang;
    safeLocalSet('omni_language', lang);
  }

  init() {
    const saved = safeLocalGet('omni_language') as Locale | null;
    if (saved && dictionaries[saved]) {
      this.locale = saved;
    }
  }
}

export const i18n = new I18nStore();
