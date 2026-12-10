/// <reference types="node" />
import { describe, it, expect } from 'vitest'
import fs from 'node:fs'
import path from 'node:path'
import { DESKTOP_ONLY_COMMANDS, DESKTOP_ONLY_FALLBACK, isDesktopOnly } from '../lib/hostCapabilities'
import { GAP_OPERATIONS } from '../lib/gapOperations'

/**
 * The frontend and the Rust HTTP allowlist are edited in different languages,
 * in different files, by different reflexes. When they drift, the browser gets
 * a raw `BackendError: command '…' is not exposed over HTTP` in place of a
 * feature — which is exactly how 27 commands ended up unguarded.
 *
 * These tests read the real Rust source, so the two lists cannot disagree
 * silently.
 */
const REPO = path.resolve(process.cwd())

function exposedCommands(): Set<string> {
  const src = fs.readFileSync(path.join(REPO, 'src-tauri/src/server.rs'), 'utf8')
  const block = /EXPOSED_COMMANDS[^=]*=\s*&?\[(.*?)\];/s.exec(src)
  if (!block) throw new Error('EXPOSED_COMMANDS not found in server.rs')
  return new Set([...block[1].matchAll(/"([a-z_0-9]+)"/g)].map((m) => m[1]))
}

function registeredTauriCommands(): Set<string> {
  const src = fs.readFileSync(path.join(REPO, 'src-tauri/src/lib.rs'), 'utf8')
  const block = /generate_handler!\[(.*?)\]\)/s.exec(src)
  if (!block) throw new Error('generate_handler! not found in lib.rs')
  const cleaned = block[1].replace(/\/\/.*$/gm, '')
  return new Set(
    [...cleaned.matchAll(/([a-z_0-9]+)\s*(?:,|$)/g)]
      .map((m) => m[1])
      .filter(Boolean),
  )
}

/** Every `call('name', …)` the frontend makes, with where it makes it. */
function invokedCommands(): Map<string, string[]> {
  const found = new Map<string, string[]>()
  const walk = (dir: string) => {
    for (const entry of fs.readdirSync(dir, { withFileTypes: true })) {
      const full = path.join(dir, entry.name)
      if (entry.isDirectory()) {
        if (entry.name !== 'test' && entry.name !== 'node_modules') walk(full)
        continue
      }
      if (!/\.(ts|svelte)$/.test(entry.name)) continue
      const text = fs.readFileSync(full, 'utf8')
      // The type argument is matched with `[^(]*` rather than `[^>]*`: a
      // nested one such as `call<Record<string, string>>('resolve_stream_matches', …)`
      // ends in `>>`, which `[^>]*>` cannot span — so that call was invisible
      // here and its command sat in neither list for as long as it existed.
      for (const m of text.matchAll(/\bcall(?:<[^(]*>)?\(\s*['"]([a-z_0-9]+)['"]/g)) {
        const rel = path.relative(REPO, full)
        found.set(m[1], [...(found.get(m[1]) ?? []), rel])
      }
    }
  }
  walk(path.join(REPO, 'src'))
  return found
}

describe('web/desktop command parity', () => {
  it('every command the frontend calls is either exposed over HTTP or declared desktop-only', () => {
    const exposed = exposedCommands()
    const unaccounted = [...invokedCommands().entries()]
      .filter(([name]) => !exposed.has(name) && !isDesktopOnly(name))
      .map(([name, files]) => `${name} (called in ${files[0]})`)

    expect(
      unaccounted,
      'these fail with a raw BackendError in the browser — expose them or declare them desktop-only',
    ).toEqual([])
  })

  it('nothing is claimed to be desktop-only while also exposed over HTTP', () => {
    const exposed = exposedCommands()
    const contradictory = DESKTOP_ONLY_COMMANDS.filter((c) => exposed.has(c))
    expect(contradictory, 'these are reachable from the browser after all').toEqual([])
  })

  it('registers only gap_execute in Tauri generate_handler! and partitions HTTP-exposed (93) + desktop-only (42) via GAP_OPERATIONS', () => {
    const exposed = exposedCommands()
    const registered = registeredTauriCommands()

    expect([...registered]).toEqual(['gap_execute'])
    expect(DESKTOP_ONLY_COMMANDS.length).toBe(42)
    expect(isDesktopOnly('gap_execute')).toBe(true)
    expect(isDesktopOnly('get_federation_status')).toBe(true)
    expect(isDesktopOnly('set_federation_inbound_enabled')).toBe(true)
    expect(isDesktopOnly('rotate_federation_peer_token')).toBe(true)
    expect(DESKTOP_ONLY_FALLBACK).toBe('This feature is only available in the desktop app')

    const missingDesktopInGap = DESKTOP_ONLY_COMMANDS.filter(
      (c) => c !== 'gap_execute' && !GAP_OPERATIONS[c],
    )
    expect(missingDesktopInGap, 'desktop-only list contains unknown GAP operations').toEqual([])

    const missingExposedInGap = [...exposed].filter((c) => !GAP_OPERATIONS[c])
    expect(missingExposedInGap, 'exposed HTTP commands must all exist in GAP_OPERATIONS').toEqual([])
  })
})
