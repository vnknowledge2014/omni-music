/**
 * Vitest setup: mock Tauri native APIs so frontend modules can be imported
 * in a Node.js test environment without the native WebView bridge.
 */
import { vi } from 'vitest'

// ── Mock @tauri-apps/api/core ─────────────────────────────────────────
vi.mock('@tauri-apps/api/core', () => ({
  invoke: vi.fn().mockResolvedValue(undefined),
  convertFileSrc: vi.fn((path: string, protocol?: string) => {
    if (protocol) return `${protocol}://localhost/${path}`
    return `asset://localhost/${path}`
  }),
}))

// ── Mock @tauri-apps/api/event ────────────────────────────────────────
vi.mock('@tauri-apps/api/event', () => ({
  listen: vi.fn().mockResolvedValue(() => {}),
  emit: vi.fn().mockResolvedValue(undefined),
}))

// ── Mock @tauri-apps/plugin-dialog ────────────────────────────────────
vi.mock('@tauri-apps/plugin-dialog', () => ({
  open: vi.fn().mockResolvedValue(null),
  save: vi.fn().mockResolvedValue(null),
  message: vi.fn().mockResolvedValue(undefined),
  ask: vi.fn().mockResolvedValue(false),
  confirm: vi.fn().mockResolvedValue(false),
}))

// ── Mock @tauri-apps/plugin-fs ────────────────────────────────────────
vi.mock('@tauri-apps/plugin-fs', () => ({
  readTextFile: vi.fn().mockResolvedValue(''),
  writeTextFile: vi.fn().mockResolvedValue(undefined),
  exists: vi.fn().mockResolvedValue(false),
}))

// ── Mock localStorage for Node environment ────────────────────────────
if (typeof globalThis.localStorage === 'undefined') {
  const store: Record<string, string> = {}
  Object.defineProperty(globalThis, 'localStorage', {
    value: {
      getItem: (key: string) => store[key] ?? null,
      setItem: (key: string, value: string) => { store[key] = value },
      removeItem: (key: string) => { delete store[key] },
      clear: () => { Object.keys(store).forEach(k => delete store[k]) },
      get length() { return Object.keys(store).length },
      key: (i: number) => Object.keys(store)[i] ?? null,
    },
    writable: true,
  })
}

// ── Mock navigator.mediaSession for Node environment ──────────────────
if (typeof globalThis.navigator === 'undefined') {
  Object.defineProperty(globalThis, 'navigator', {
    value: { mediaSession: { metadata: null, playbackState: 'none', setActionHandler: vi.fn() } },
    writable: true,
  })
}
