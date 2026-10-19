/**
 * Tests for downloadState — verifies initial state, isActive computation,
 * and reset behavior.
 */
import { describe, it, expect } from 'vitest'
import { downloadState } from '../lib/downloadState.svelte'

describe('downloadState', () => {
  it('starts in idle phase', () => {
    expect(downloadState.phase).toBe('idle')
  })

  it('isActive is false when idle', () => {
    expect(downloadState.isActive).toBe(false)
  })

  it('starts with 0 percent', () => {
    expect(downloadState.percent).toBe(0)
  })

  it('starts with empty title', () => {
    expect(downloadState.title).toBe('')
  })

  it('starts with empty errorMessage', () => {
    expect(downloadState.errorMessage).toBe('')
  })

  it('reset() returns to idle state', () => {
    downloadState.reset()
    expect(downloadState.phase).toBe('idle')
    expect(downloadState.percent).toBe(0)
    expect(downloadState.title).toBe('')
    expect(downloadState.errorMessage).toBe('')
    expect(downloadState.isActive).toBe(false)
  })
})
