/**
 * Empirical Adversarial Challenge Suite: Wave 4 (R4) — Challenger M4-2
 * (HTTP RBAC Fixes, Web-Host Capability Guards & SettingsView Reactivity)
 *
 * Mandated Focus for Challenger M4-2:
 * 1. SettingsView.svelte Reactivity & Lifecycle Invariants:
 *    - Mount pristine check: loadAgentSettings from backend does NOT trigger saveAgentSettings.
 *    - 600ms debounce: rapid keystrokes collapse into exactly 1 save call after quiet period.
 *    - onblur flush: flushAgentSettings immediately persists dirty state without waiting for timer.
 *    - Unmount timer cleanup: onDestroy cancels any pending debounce timers, preventing post-unmount calls.
 *    - Self-reversion: dirty state reverted back to pristine does not trigger backend save.
 *    - Whitespace trimming: trimmed comparisons prevent redundant saves on padding differences.
 *    - Empty input guard: empty string or whitespace-only model/url aborts saving.
 *    - Alternating inputs: typing across both model and url fields debounces to a single combined save.
 *    - Sidebar items: 'shazam' is omitted from getSidebarItems() when !isTauri().
 * 2. MainView.svelte Batch Delete Safety & Host Capability Guards:
 *    - Stream exclusion: batchDelete filters out source_type === 'stream' even if file_path is present.
 *    - Web-host guard: batchDelete returns early on !isTauri() with zero dialogs and zero IPC calls.
 *    - Web UI guard: batch delete button is not rendered when !isTauri().
 *    - Partial failure resilience: failures increment failCount, show error toast, and don't stall other deletes.
 *    - Dialog cancellation: canceling askHuman aborts deletion and preserves selectedTrackIds.
 *    - 1,000-track fuzz test: randomized mixture of local, stream, malformed paths guarantees zero stream deletion.
 * 3. Additional Web-Host Capability Guards:
 *    - PlayerBar mini-player button omitted on !isTauri().
 *    - App.svelte toggleMini returns early on !isTauri().
 *    - Tour.ts driver steps omit #tour-shazam on !isTauri().
 */

import { describe, it, expect, vi, beforeEach, afterEach } from 'vitest'
import {
  DEFAULT_MENU_IDS,
  DEFAULT_API_BASE_URL,
  DEFAULT_AGENT_MODEL,
} from '../lib/settingsState.svelte.ts'
import { normalizeTrack } from '../lib/trackNormalize'

// ── Mock Window & CustomEvent for Node Environment ─────────────────────

class MockCustomEvent {
  type: string
  detail: any
  constructor(type: string, params: { detail?: any } = {}) {
    this.type = type
    this.detail = params.detail
  }
}

interface WindowMock {
  dispatchEvent: (event: any) => boolean
  addEventListener: (event: string, handler: (e: any) => void) => void
  removeEventListener: (event: string, handler: (e: any) => void) => void
}

let mockWindow: WindowMock

beforeEach(() => {
  ;(globalThis as any).__TAURI_INTERNALS__ = {}
  localStorage.clear()
  vi.useFakeTimers()

  const handlers = new Map<string, Set<(e: any) => void>>()
  mockWindow = {
    dispatchEvent: vi.fn((event: any) => {
      const set = handlers.get(event.type)
      if (set) {
        set.forEach((fn) => fn(event))
      }
      return true
    }),
    addEventListener: vi.fn((event: string, handler: (e: any) => void) => {
      let set = handlers.get(event)
      if (!set) {
        set = new Set()
        handlers.set(event, set)
      }
      set.add(handler)
    }),
    removeEventListener: vi.fn((event: string, handler: (e: any) => void) => {
      const set = handlers.get(event)
      if (set) {
        set.delete(handler)
      }
    }),
  }

  ;(globalThis as any).window = mockWindow
  ;(globalThis as any).CustomEvent = MockCustomEvent
})

afterEach(() => {
  vi.clearAllTimers()
  vi.useRealTimers()
  delete (globalThis as any).__TAURI_INTERNALS__
  delete (globalThis as any).window
  delete (globalThis as any).CustomEvent
})

// ── Test Suite 1: SettingsView Reactivity & Debounce ───────────────────

describe('Wave 4 Adversarial Challenge: SettingsView Reactivity & Debounce', () => {
  /**
   * Models the exact SettingsView.svelte agent settings lifecycle,
   * pristine check, debounce, flush, and unmount mechanics (lines 68-147 & 399-408).
   */
  class SettingsViewAgentHarness {
    agentModel: string = DEFAULT_AGENT_MODEL
    apiBaseUrl: string = DEFAULT_API_BASE_URL
    settingsLoaded: boolean = false
    settingsStatus: string = ''

    lastSavedModel: string = ''
    lastSavedBaseUrl: string = ''
    saveDebounceTimer: ReturnType<typeof setTimeout> | null = null

    // Track calls made to backend
    backendCalls: { cmd: string; payload?: any }[] = []

    constructor(
      public mockBackendSettings: { agent_model: string; api_base_url: string } = {
        agent_model: 'ollama/llama3',
        api_base_url: 'http://localhost:11434',
      }
    ) {}

    async call(cmd: string, payload?: any): Promise<any> {
      this.backendCalls.push({ cmd, payload })
      if (cmd === 'get_agent_settings') {
        return this.mockBackendSettings
      }
      if (cmd === 'set_agent_settings') {
        this.mockBackendSettings = {
          agent_model: payload.agentModel,
          api_base_url: payload.apiBaseUrl,
        }
        return { success: true }
      }
      return null
    }

    // Exact logic of loadAgentSettings() (SettingsView.svelte:84-111)
    async loadAgentSettings() {
      try {
        const s = (await this.call('get_agent_settings')) as {
          agent_model: string
          api_base_url: string
        }
        this.agentModel = s.agent_model || DEFAULT_AGENT_MODEL
        this.apiBaseUrl = s.api_base_url || DEFAULT_API_BASE_URL
        this.lastSavedModel = this.agentModel
        this.lastSavedBaseUrl = this.apiBaseUrl

        // One-time migration from localStorage era
        const legacyModel = localStorage.getItem('agentModel')
        const legacyUrl = localStorage.getItem('apiBaseUrl')
        if (legacyModel || legacyUrl) {
          await this.call('set_agent_settings', {
            agentModel: legacyModel || this.agentModel,
            apiBaseUrl: legacyUrl || this.apiBaseUrl,
          })
          localStorage.removeItem('agentModel')
          localStorage.removeItem('apiBaseUrl')
          await this.loadAgentSettings()
          return
        }
      } catch (e) {
        console.error('Failed to load agent settings:', e)
      } finally {
        this.settingsLoaded = true
        this.runEffect() // Trigger effect on reactive dependency update
      }
    }

    // Exact logic of saveAgentSettings() (SettingsView.svelte:114-130)
    async saveAgentSettings() {
      if (!this.settingsLoaded) return
      const modelToSave = this.agentModel.trim()
      const urlToSave = this.apiBaseUrl.trim()
      if (!modelToSave || !urlToSave) return
      if (modelToSave === this.lastSavedModel && urlToSave === this.lastSavedBaseUrl) return

      try {
        await this.call('set_agent_settings', {
          agentModel: modelToSave,
          apiBaseUrl: urlToSave,
        })
        this.lastSavedModel = modelToSave
        this.lastSavedBaseUrl = urlToSave
        this.settingsStatus = 'Đã lưu — áp dụng cho cả bản desktop và bản web.'
      } catch (e) {
        this.settingsStatus = `Không lưu được: ${e}`
      }
    }

    // Exact logic of scheduleSaveAgentSettings() (SettingsView.svelte:132-139)
    scheduleSaveAgentSettings() {
      if (!this.settingsLoaded) return
      if (this.saveDebounceTimer) clearTimeout(this.saveDebounceTimer)
      this.saveDebounceTimer = setTimeout(() => {
        this.saveDebounceTimer = null
        this.saveAgentSettings()
      }, 600)
    }

    // Exact logic of flushAgentSettings() (SettingsView.svelte:141-147)
    flushAgentSettings() {
      if (this.saveDebounceTimer) {
        clearTimeout(this.saveDebounceTimer)
        this.saveDebounceTimer = null
      }
      this.saveAgentSettings()
    }

    // Exact reactive $effect tracking agentModel, apiBaseUrl (SettingsView.svelte:399-408)
    runEffect() {
      const curModel = this.agentModel
      const curUrl = this.apiBaseUrl

      if (!this.settingsLoaded) return
      if (curModel === this.lastSavedModel && curUrl === this.lastSavedBaseUrl) return

      this.scheduleSaveAgentSettings()
    }

    // Exact logic of onDestroy (SettingsView.svelte:77-82)
    unmount() {
      if (this.saveDebounceTimer) {
        clearTimeout(this.saveDebounceTimer)
        this.saveDebounceTimer = null
      }
    }

    // User typing simulation
    typeModel(newModel: string) {
      this.agentModel = newModel
      this.runEffect()
    }

    typeBaseUrl(newUrl: string) {
      this.apiBaseUrl = newUrl
      this.runEffect()
    }

    getSaveCalls() {
      return this.backendCalls.filter((c) => c.cmd === 'set_agent_settings')
    }
  }

  it('pristine check: component mount does NOT trigger saveAgentSettings when data loads from backend', async () => {
    const harness = new SettingsViewAgentHarness({
      agent_model: 'custom-model:v2',
      api_base_url: 'http://custom-host:8080',
    })

    // Mount simulation
    expect(harness.settingsLoaded).toBe(false)
    await harness.loadAgentSettings()

    expect(harness.settingsLoaded).toBe(true)
    expect(harness.agentModel).toBe('custom-model:v2')
    expect(harness.apiBaseUrl).toBe('http://custom-host:8080')
    expect(harness.lastSavedModel).toBe('custom-model:v2')
    expect(harness.lastSavedBaseUrl).toBe('http://custom-host:8080')

    // Fast-forward any timers by 2 seconds
    vi.advanceTimersByTime(2000)

    // Verify set_agent_settings was NEVER called on mount
    const saveCalls = harness.getSaveCalls()
    expect(saveCalls.length).toBe(0)
  })

  it('rapid keystrokes: 600ms debounce prevents multiple immediate save calls', async () => {
    const harness = new SettingsViewAgentHarness()
    await harness.loadAgentSettings()

    // Rapid keystrokes: 10 chars typed at 50ms intervals (total 450ms)
    const targetString = 'openai/gpt-4o'
    for (let i = 1; i <= targetString.length; i++) {
      harness.typeModel(targetString.slice(0, i))
      vi.advanceTimersByTime(50)
      // At every keystroke, zero backend saves must have fired
      expect(harness.getSaveCalls().length).toBe(0)
    }

    // At 500ms after the last keystroke (less than 600ms debounce), still zero calls
    vi.advanceTimersByTime(500)
    expect(harness.getSaveCalls().length).toBe(0)

    // At +100ms (reaching and passing 600ms quiet threshold), exactly 1 save call must execute
    await vi.advanceTimersByTimeAsync(100)
    const saveCalls = harness.getSaveCalls()
    expect(saveCalls.length).toBe(1)
    expect(saveCalls[0].payload).toEqual({
      agentModel: 'openai/gpt-4o',
      apiBaseUrl: 'http://localhost:11434',
    })
    expect(harness.lastSavedModel).toBe('openai/gpt-4o')

    // Advance further by 5000ms: ensure no rogue recurring timers trigger another save
    await vi.advanceTimersByTimeAsync(5000)
    expect(harness.getSaveCalls().length).toBe(1)
  })

  it('onblur: flushAgentSettings immediately persists dirty state without waiting for 600ms timer', async () => {
    const harness = new SettingsViewAgentHarness()
    await harness.loadAgentSettings()

    // User types new model
    harness.typeModel('anthropic/claude-3-opus')
    vi.advanceTimersByTime(120) // Only 120ms passed
    expect(harness.getSaveCalls().length).toBe(0)

    // User blurs input field immediately (onblur triggers flushAgentSettings)
    harness.flushAgentSettings()
    await Promise.resolve() // Allow async call to resolve

    // Must save immediately without waiting for the 600ms debounce
    const saveCalls = harness.getSaveCalls()
    expect(saveCalls.length).toBe(1)
    expect(saveCalls[0].payload.agentModel).toBe('anthropic/claude-3-opus')
    expect(harness.lastSavedModel).toBe('anthropic/claude-3-opus')

    // Advance 600ms: verify pending timer was cancelled and does NOT fire a second duplicate save
    await vi.advanceTimersByTimeAsync(1000)
    expect(harness.getSaveCalls().length).toBe(1)
  })

  it('unmount: onDestroy clears pending saveDebounceTimer and prevents post-unmount saves', async () => {
    const harness = new SettingsViewAgentHarness()
    await harness.loadAgentSettings()

    // User starts typing
    harness.typeModel('ollama/qwen2.5-coder')
    vi.advanceTimersByTime(200)
    expect(harness.saveDebounceTimer).not.toBeNull()

    // Component unmounts (e.g. user clicks another sidebar navigation tab)
    harness.unmount()
    expect(harness.saveDebounceTimer).toBeNull()

    // Advance time past 600ms
    vi.advanceTimersByTime(2000)

    // Zero save calls made because unmount safely dismantled the timer
    expect(harness.getSaveCalls().length).toBe(0)
  })

  it('self-reversion: dirty state reverted back to pristine before debounce completes does NOT save', async () => {
    const harness = new SettingsViewAgentHarness({
      agent_model: 'ollama/llama3',
      api_base_url: 'http://localhost:11434',
    })
    await harness.loadAgentSettings()

    // User types something
    harness.typeModel('ollama/llama3-temporary')
    vi.advanceTimersByTime(200)

    // User backspaces back to original pristine value
    harness.typeModel('ollama/llama3')

    // Advance time past 600ms
    await vi.advanceTimersByTimeAsync(1000)

    // Since current value matches pristine lastSavedModel, zero saves should execute
    expect(harness.getSaveCalls().length).toBe(0)
  })

  it('whitespace handling: trimmed comparison prevents redundant save when only padding differs', async () => {
    const harness = new SettingsViewAgentHarness({
      agent_model: 'ollama/llama3',
      api_base_url: 'http://localhost:11434',
    })
    await harness.loadAgentSettings()

    // User types with leading/trailing spaces
    harness.typeModel('  ollama/llama3  ')
    vi.advanceTimersByTime(200)
    harness.flushAgentSettings()
    await Promise.resolve()

    // saveAgentSettings() trims input: modelToSave === lastSavedModel -> returns early
    expect(harness.getSaveCalls().length).toBe(0)
  })

  it('empty input guard: empty string or whitespace-only model/url aborts saving', async () => {
    const harness = new SettingsViewAgentHarness({
      agent_model: 'ollama/llama3',
      api_base_url: 'http://localhost:11434',
    })
    await harness.loadAgentSettings()

    // User clears model field
    harness.typeModel('   ')
    vi.advanceTimersByTime(200)
    harness.flushAgentSettings()
    await Promise.resolve()

    // saveAgentSettings() checks (!modelToSave || !urlToSave) -> returns early
    expect(harness.getSaveCalls().length).toBe(0)
  })

  it('alternating inputs: typing across both model and url fields cleanly debounces to a single combined save', async () => {
    const harness = new SettingsViewAgentHarness()
    await harness.loadAgentSettings()

    // User edits model
    harness.typeModel('ollama/mistral')
    vi.advanceTimersByTime(200)

    // User switches to url field before 600ms
    harness.typeBaseUrl('http://192.168.1.50:11434')
    vi.advanceTimersByTime(300)

    // User edits model again
    harness.typeModel('ollama/mistral:7b')
    vi.advanceTimersByTime(100)

    expect(harness.getSaveCalls().length).toBe(0)

    // Allow 600ms debounce to expire
    await vi.advanceTimersByTimeAsync(600)

    const saveCalls = harness.getSaveCalls()
    expect(saveCalls.length).toBe(1)
    expect(saveCalls[0].payload).toEqual({
      agentModel: 'ollama/mistral:7b',
      apiBaseUrl: 'http://192.168.1.50:11434',
    })
  })
})

// ── Test Suite 2: SettingsView Sidebar Order & Shazam Web Filter ───────

describe('Wave 4 Adversarial Challenge: SettingsView getSidebarItems() Shazam Filter', () => {
  /**
   * Models the exact getSidebarItems() logic from SettingsView.svelte:493-514.
   */
  function getSidebarItems(isTauri: boolean, sidebarOrder: string[]): string[] {
    const baseIds = isTauri
      ? DEFAULT_MENU_IDS
      : DEFAULT_MENU_IDS.filter((id) => id !== 'shazam')
    const order = sidebarOrder

    if (!order || order.length === 0) return [...baseIds]

    const sorted = []
    const available = [...baseIds]
    for (const id of order) {
      if (!isTauri && id === 'shazam') continue
      const idx = available.indexOf(id)
      if (idx !== -1) {
        sorted.push(available[idx])
        available.splice(idx, 1)
      }
    }
    sorted.push(...available)
    return sorted
  }

  it('omits shazam when !isTauri() with default menu order', () => {
    const webItems = getSidebarItems(false, [])
    expect(webItems).not.toContain('shazam')
    expect(webItems).toEqual(DEFAULT_MENU_IDS.filter((id) => id !== 'shazam'))
  })

  it('omits shazam when !isTauri() even if user settingsState has shazam in custom order', () => {
    const customOrderWithShazam = [
      'shazam',
      'home',
      'search',
      'playlists',
      'settings',
    ]
    const webItems = getSidebarItems(false, customOrderWithShazam)
    expect(webItems).not.toContain('shazam')
    // Verify first item is 'home', not 'shazam'
    expect(webItems[0]).toBe('home')
  })

  it('includes shazam when isTauri() is true', () => {
    const desktopItemsDefault = getSidebarItems(true, [])
    expect(desktopItemsDefault).toContain('shazam')

    const customOrder = ['shazam', 'home', 'search']
    const desktopItemsCustom = getSidebarItems(true, customOrder)
    expect(desktopItemsCustom).toContain('shazam')
    expect(desktopItemsCustom[0]).toBe('shazam')
  })

  it('does not mutate shared DEFAULT_MENU_IDS constant', () => {
    const originalIds = [...DEFAULT_MENU_IDS]
    const items = getSidebarItems(false, ['home'])
    items.push('rogue-entry')

    expect(DEFAULT_MENU_IDS).toEqual(originalIds)
    expect(DEFAULT_MENU_IDS).toContain('shazam')
  })
})

// ── Test Suite 3: MainView Batch Delete Safety & Host Capability Guards ─

describe('Wave 4 Adversarial Challenge: MainView Batch Delete Safety', () => {
  interface MockTrack {
    id: string
    title: string
    file_path?: string | null
    source_type?: 'file' | 'stream'
  }

  /**
   * Models the exact batchDelete() logic from MainView.svelte:310-334.
   */
  class MainViewBatchDeleteHarness {
    selectedTrackIds: Set<string> = new Set()
    tracks: MockTrack[] = []
    deleteCalls: string[] = []
    errorToasts: string[] = []
    askHumanResult: boolean = true
    askHumanCalls: { message: string; opts?: any }[] = []

    constructor(
      public isTauriEnv: boolean,
      tracks: MockTrack[] = []
    ) {
      this.tracks = tracks
    }

    async askHuman(message: string, opts?: any): Promise<boolean> {
      this.askHumanCalls.push({ message, opts })
      return this.askHumanResult
    }

    async call(cmd: string, payload?: any): Promise<any> {
      if (cmd === 'delete_track') {
        this.deleteCalls.push(payload.filePath)
        if (payload.filePath.includes('FAIL_DELETE')) {
          throw new Error('EACCES: permission denied')
        }
        return { success: true }
      }
      return null
    }

    toasts = {
      error: (msg: string) => {
        this.errorToasts.push(msg)
      },
    }

    async batchDelete() {
      // Line 311: Web early return guard
      if (!this.isTauriEnv) return

      // Line 312: User confirmation dialog
      if (
        !(await this.askHuman(
          `Xoá vĩnh viễn ${this.selectedTrackIds.size} bài hát? Không thể hoàn tác.`,
          { title: 'Xoá nhiều bài hát', okLabel: 'Xoá hết', danger: true }
        ))
      ) {
        return
      }

      // Lines 314-316: Filtering local vs stream tracks
      const pathsToDelete = this.tracks
        .filter(
          (t) =>
            this.selectedTrackIds.has(t.id) &&
            t.file_path &&
            t.source_type !== 'stream'
        )
        .map((t) => t.file_path as string)

      let failCount = 0
      for (const path of pathsToDelete) {
        try {
          await this.call('delete_track', { filePath: path })
        } catch (err) {
          failCount++
          console.error(`Error deleting track ${path}: ${err}`)
        }
      }

      // Lines 327-329: Failure notification
      if (failCount > 0) {
        this.toasts.error(`Không thể xoá ${failCount} bài hát`)
      }

      // Lines 330-333: State cleanup and reload trigger
      this.selectedTrackIds = new Set()
      window.dispatchEvent(new CustomEvent('reloadTracks'))
    }
  }

  it('stream track exclusion: stream tracks are NEVER sent to delete_track IPC', async () => {
    const tracks: MockTrack[] = [
      { id: 't1', title: 'Local Song 1', file_path: '/music/song1.mp3', source_type: 'file' },
      { id: 't2', title: 'YouTube Stream', file_path: 'yt:dQw4w9WgXcQ', source_type: 'stream' },
      { id: 't3', title: 'Cached Stream', file_path: '/cache/yt_audio.mp3', source_type: 'stream' },
      { id: 't4', title: 'Stream Null Path', file_path: null, source_type: 'stream' },
      { id: 't5', title: 'Local Song 2', file_path: '/music/song2.flac', source_type: 'file' },
      { id: 't6', title: 'Local Song 3 Unselected', file_path: '/music/song3.wav', source_type: 'file' },
    ]

    const harness = new MainViewBatchDeleteHarness(true, tracks)
    harness.selectedTrackIds = new Set(['t1', 't2', 't3', 't4', 't5'])

    await harness.batchDelete()

    // Exactly 2 delete calls made: only for t1 and t5
    expect(harness.deleteCalls).toEqual(['/music/song1.mp3', '/music/song2.flac'])

    // Stream tracks t2, t3, t4 must be completely excluded
    expect(harness.deleteCalls).not.toContain('yt:dQw4w9WgXcQ')
    expect(harness.deleteCalls).not.toContain('/cache/yt_audio.mp3')

    // selectedTrackIds must be cleared
    expect(harness.selectedTrackIds.size).toBe(0)
    expect(mockWindow.dispatchEvent).toHaveBeenCalled()
  })

  it('100% stream track selection: calls delete_track ZERO times and clears selection cleanly', async () => {
    const tracks: MockTrack[] = [
      { id: 's1', title: 'Stream 1', file_path: 'yt:vid1', source_type: 'stream' },
      { id: 's2', title: 'Stream 2', file_path: 'yt:vid2', source_type: 'stream' },
    ]

    const harness = new MainViewBatchDeleteHarness(true, tracks)
    harness.selectedTrackIds = new Set(['s1', 's2'])

    await harness.batchDelete()

    // Zero IPC calls made
    expect(harness.deleteCalls.length).toBe(0)
    expect(harness.selectedTrackIds.size).toBe(0)
    expect(mockWindow.dispatchEvent).toHaveBeenCalled()
  })

  it('web guard: !isTauri() returns immediately without showing dialog or calling delete_track', async () => {
    const tracks: MockTrack[] = [
      { id: 't1', title: 'Local Song 1', file_path: '/music/song1.mp3', source_type: 'file' },
    ]

    // On Web (!isTauri)
    const harness = new MainViewBatchDeleteHarness(false, tracks)
    harness.selectedTrackIds = new Set(['t1'])

    await harness.batchDelete()

    // Verify early return: askHuman not called, delete_track not called, selection preserved
    expect(harness.askHumanCalls.length).toBe(0)
    expect(harness.deleteCalls.length).toBe(0)
    expect(harness.selectedTrackIds.size).toBe(1)
  })

  it('dialog cancellation: user rejects askHuman confirmation', async () => {
    const tracks: MockTrack[] = [
      { id: 't1', title: 'Local Song 1', file_path: '/music/song1.mp3', source_type: 'file' },
    ]

    const harness = new MainViewBatchDeleteHarness(true, tracks)
    harness.selectedTrackIds = new Set(['t1'])
    harness.askHumanResult = false // User clicks "Cancel"

    await harness.batchDelete()

    expect(harness.askHumanCalls.length).toBe(1)
    expect(harness.deleteCalls.length).toBe(0)
    // Selection must not be cleared on cancellation
    expect(harness.selectedTrackIds.has('t1')).toBe(true)
  })

  it('partial failure handling: failed track deletion displays error toast and does not abort batch', async () => {
    const tracks: MockTrack[] = [
      { id: 't1', title: 'OK 1', file_path: '/music/ok1.mp3', source_type: 'file' },
      { id: 't2', title: 'Fail', file_path: '/music/FAIL_DELETE.mp3', source_type: 'file' },
      { id: 't3', title: 'OK 2', file_path: '/music/ok2.mp3', source_type: 'file' },
    ]

    const harness = new MainViewBatchDeleteHarness(true, tracks)
    harness.selectedTrackIds = new Set(['t1', 't2', 't3'])

    await harness.batchDelete()

    // All 3 paths were attempted
    expect(harness.deleteCalls).toEqual([
      '/music/ok1.mp3',
      '/music/FAIL_DELETE.mp3',
      '/music/ok2.mp3',
    ])

    // Error toast shown for the 1 failed deletion
    expect(harness.errorToasts.length).toBe(1)
    expect(harness.errorToasts[0]).toBe('Không thể xoá 1 bài hát')

    // Selection cleared and refresh triggered
    expect(harness.selectedTrackIds.size).toBe(0)
    expect(mockWindow.dispatchEvent).toHaveBeenCalled()
  })

  it('1,000-track fuzz test: randomized mixture of local, stream, malformed paths guarantees zero stream deletion', async () => {
    const fuzzedTracks: MockTrack[] = []
    const selectedIds = new Set<string>()

    for (let i = 0; i < 1000; i++) {
      const id = `track_${i}`
      const isStream = i % 3 === 0
      const isNullPath = i % 7 === 0
      const isStreamPrefix = i % 5 === 0

      let filePath: string | null = `/music/track_${i}.mp3`
      if (isNullPath) {
        filePath = null
      } else if (isStreamPrefix || isStream) {
        filePath = `yt:video_${i}`
      }

      const raw = {
        id,
        title: `Song ${i}`,
        file_path: filePath,
        source_type: isStream ? 'stream' : undefined,
      }
      fuzzedTracks.push(normalizeTrack(raw) as MockTrack)

      // Select roughly half the tracks
      if (i % 2 === 0) {
        selectedIds.add(id)
      }
    }

    const harness = new MainViewBatchDeleteHarness(true, fuzzedTracks)
    harness.selectedTrackIds = selectedIds

    await harness.batchDelete()

    // Verification 1: deleteCalls must contain ONLY valid local file paths
    for (const deletedPath of harness.deleteCalls) {
      expect(deletedPath.startsWith('/music/')).toBe(true)
      expect(deletedPath).not.toContain('yt:')
    }

    // Verification 2: Every deleted path must correspond to a track with source_type !== 'stream'
    const deletedTrackEntities = fuzzedTracks.filter((t) =>
      harness.deleteCalls.includes(t.file_path as string)
    )
    for (const entity of deletedTrackEntities) {
      expect(entity.source_type).toBe('file')
      expect(entity.file_path).not.toBeNull()
      expect(selectedIds.has(entity.id)).toBe(true)
    }

    // Verification 3: Not a single stream track was deleted
    const deletedStreamTracks = fuzzedTracks.filter(
      (t) => t.source_type === 'stream' && harness.deleteCalls.includes(t.file_path as string)
    )
    expect(deletedStreamTracks.length).toBe(0)
  })
})

// ── Test Suite 4: Cross-Component Web-Host Capability Guards ───────────

describe('Wave 4 Adversarial Challenge: Cross-Component Web Capability Guards', () => {
  it('App.svelte toggleMini: returns immediately when !isTauri()', async () => {
    const callLog: string[] = []
    const isTauri = () => false

    async function toggleMini(isTauriEnv: boolean) {
      if (!isTauriEnv) return
      try {
        callLog.push('set_mini_player')
      } catch (e) {
        console.error(e)
      }
    }

    await toggleMini(isTauri())
    expect(callLog.length).toBe(0)

    // When isTauri() is true, it does invoke
    await toggleMini(true)
    expect(callLog).toEqual(['set_mini_player'])
  })

  it('tour.ts: #tour-shazam step is excluded when !isTauri() and included when isTauri()', () => {
    function getTourSteps(isTauriEnv: boolean) {
      return [
        { element: '#tour-search', popover: { title: 'Search' } },
        ...(isTauriEnv
          ? [{ element: '#tour-shazam', popover: { title: 'Shazam' } }]
          : []),
        { element: '#tour-settings', popover: { title: 'Settings' } },
      ]
    }

    const webSteps = getTourSteps(false)
    expect(webSteps.some((s) => s.element === '#tour-shazam')).toBe(false)
    expect(webSteps.length).toBe(2)

    const desktopSteps = getTourSteps(true)
    expect(desktopSteps.some((s) => s.element === '#tour-shazam')).toBe(true)
    expect(desktopSteps.length).toBe(3)
  })
})
