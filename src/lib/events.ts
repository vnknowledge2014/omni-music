/**
 * Safely tear down a Tauri event listener.
 *
 * `unlisten()` returns a Promise. Calling it bare — or wrapping it in
 * try/catch, which only guards synchronous throws — leaves that promise
 * unchained, so a rejection surfaces as an unhandled rejection during
 * component teardown. The e2e run made this visible as:
 *   TypeError: Cannot read properties of undefined (reading 'unregisterListener')
 */
export function stopListening(unlisten: (() => unknown) | null | undefined): void {
  if (!unlisten) return
  try {
    void Promise.resolve(unlisten()).catch(() => {})
  } catch {
    /* synchronous throw during teardown is not actionable */
  }
}
