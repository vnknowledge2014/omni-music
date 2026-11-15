/**
 * Reactive browser RBAC & Guest permission state.
 *
 * Desktop Tauri always runs with full local `write` access (`isGuest: false`).
 * Browser clients populate their actual permission tier (`read` | `playback` | `write`)
 * and `isGuest` flag via `get_auth_info`.
 */
import {
  call,
  isTauri,
  authToken,
  AUTH_FAILED_EVENT,
  AUTH_TOKEN_CHANGED_EVENT,
} from './backend'
import { setGuestMode } from './deviceSync'

export type AuthPermission = 'read' | 'playback' | 'write'

export interface AuthInfoPayload {
  permission?: string
  is_guest?: boolean
}

let permission = $state<AuthPermission>('write')
let isGuest = $state(false)
let loaded = $state(isTauri())
let authSeq = 0

function normalizePermission(raw?: string): AuthPermission {
  if (raw === 'read' || raw === 'playback' || raw === 'write') return raw
  return 'write'
}

export function setAuthInfo(info: AuthInfoPayload | null | undefined): void {
  authSeq += 1
  if (isTauri()) {
    permission = 'write'
    isGuest = false
    loaded = true
    setGuestMode(false)
    return
  }
  if (!info || typeof info !== 'object') return
  const guest = Boolean(info.is_guest)
  isGuest = guest
  permission = guest && !info.permission ? 'playback' : normalizePermission(info.permission)
  loaded = true
  setGuestMode(guest)
}

export function resetAuthState(): void {
  authSeq += 1
  permission = 'write'
  isGuest = false
  loaded = isTauri()
  setGuestMode(false)
}

export async function refreshAuthInfo(): Promise<AuthInfoPayload | null> {
  const seq = ++authSeq
  if (isTauri()) {
    resetAuthState()
    return { permission: 'write', is_guest: false }
  }
  if (!authToken()) {
    loaded = false
    return null
  }
  try {
    const info = await call<AuthInfoPayload>('get_auth_info')
    if (seq !== authSeq) return null
    if (info && typeof info === 'object') {
      setAuthInfo(info)
      return info
    }
  } catch {
    // Keep existing state on transient errors; 401 is handled by backend.ts signalAuthFailure().
  }
  return null
}

if (typeof window !== 'undefined') {
  window.addEventListener(AUTH_FAILED_EVENT, () => {
    resetAuthState()
  })
  window.addEventListener(AUTH_TOKEN_CHANGED_EVENT, () => {
    void refreshAuthInfo()
  })
}

export const authState = {
  get permission(): AuthPermission {
    return isTauri() ? 'write' : permission
  },
  get isGuest(): boolean {
    return isTauri() ? false : isGuest
  },
  get loaded(): boolean {
    return isTauri() ? true : loaded
  },
  get canWrite(): boolean {
    if (isTauri()) return true
    return loaded && permission === 'write' && !isGuest
  },
  get canPlayback(): boolean {
    if (isTauri()) return true
    return loaded && (permission === 'write' || permission === 'playback')
  },
  setAuthInfo,
  refreshAuthInfo,
  reset: resetAuthState,
}
