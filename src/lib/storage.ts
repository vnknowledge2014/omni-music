/**
 * Safe wrappers around `localStorage` and `sessionStorage` so WebKit Private
 * Browsing, disabled storage, or quota errors never abort app startup or playback.
 */

export function safeLocalGet(key: string): string | null {
  if (typeof localStorage === 'undefined') return null
  try {
    return localStorage.getItem(key)
  } catch {
    return null
  }
}

export function safeLocalSet(key: string, value: string): void {
  if (typeof localStorage === 'undefined') return
  try {
    localStorage.setItem(key, value)
  } catch {
    // Storage unavailable or quota exceeded
  }
}

export function safeLocalRemove(key: string): void {
  if (typeof localStorage === 'undefined') return
  try {
    localStorage.removeItem(key)
  } catch {
    // Storage unavailable
  }
}

export function safeSessionGet(key: string): string | null {
  if (typeof sessionStorage === 'undefined') return null
  try {
    return sessionStorage.getItem(key)
  } catch {
    return null
  }
}

export function safeSessionSet(key: string, value: string): void {
  if (typeof sessionStorage === 'undefined') return
  try {
    sessionStorage.setItem(key, value)
  } catch {
    // Session storage unavailable
  }
}
