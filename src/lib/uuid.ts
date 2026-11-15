/**
 * Browser-safe RFC 4122 v4 UUID generator.
 *
 * `crypto.randomUUID()` is only exposed in Secure Contexts (`https://`,
 * `http://localhost`, `http://127.0.0.1`). Over plain LAN HTTP URLs such as
 * `http://192.168.x.x:37711`, `window.isSecureContext` is `false` and calling
 * `crypto.randomUUID()` throws `TypeError: crypto.randomUUID is not a function`.
 * `crypto.getRandomValues()` remains available in non-secure contexts and lets
 * us construct valid v4 UUIDs everywhere.
 */
export function safeRandomUuid(): string {
  const cryptoObj = typeof globalThis !== 'undefined' ? globalThis.crypto : undefined
  if (cryptoObj && typeof cryptoObj.randomUUID === 'function') {
    try {
      return cryptoObj.randomUUID()
    } catch {
      // Fall through to getRandomValues if a host restricts randomUUID.
    }
  }

  if (cryptoObj && typeof cryptoObj.getRandomValues === 'function') {
    const bytes = new Uint8Array(16)
    cryptoObj.getRandomValues(bytes)
    bytes[6] = (bytes[6] & 0x0f) | 0x40
    bytes[8] = (bytes[8] & 0x3f) | 0x80
    const hex = Array.from(bytes, (b) => b.toString(16).padStart(2, '0')).join('')
    return `${hex.slice(0, 8)}-${hex.slice(8, 12)}-${hex.slice(12, 16)}-${hex.slice(16, 20)}-${hex.slice(20)}`
  }

  return 'xxxxxxxx-xxxx-4xxx-yxxx-xxxxxxxxxxxx'.replace(/[xy]/g, (ch) => {
    const r = (Math.random() * 16) | 0
    const v = ch === 'x' ? r : (r & 0x3) | 0x8
    return v.toString(16)
  })
}
