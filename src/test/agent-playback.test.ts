import { describe, it, expect } from 'vitest'
import { isAgentActionForSelf } from '../lib/audio.svelte.ts'

describe('agent playback target routing', () => {
  it('accepts actions addressed to the Tauri desktop self device id', () => {
    // In Tauri mode selfDeviceId is the reserved 'desktop' id; the backend
    // emits agent-playback-control with target_device_id == requester_device_id,
    // so the desktop player must recognize 'desktop' as itself.
    expect(isAgentActionForSelf('desktop', 'desktop', false)).toBe(true)
    expect(isAgentActionForSelf('desktop', 'desktop', true)).toBe(true)
  })

  it('rejects actions addressed to a different device', () => {
    expect(isAgentActionForSelf('desktop', 'browser-abc', false)).toBe(false)
    expect(isAgentActionForSelf('desktop', 'browser-abc', true)).toBe(false)
  })

  it('only accepts unaddressed legacy actions when not mirroring', () => {
    expect(isAgentActionForSelf('desktop', null, false)).toBe(true)
    expect(isAgentActionForSelf('desktop', null, true)).toBe(false)
    expect(isAgentActionForSelf('desktop', undefined, false)).toBe(true)
    expect(isAgentActionForSelf('desktop', undefined, true)).toBe(false)
  })
})
