/**
 * Tracks broken image URLs across views so failed cover artwork smoothly falls
 * back to local icon placeholders instead of rendering WebKit's `[?]` glyph.
 */
export function createBrokenImageTracker() {
  let broken = $state<Record<string, boolean>>({})

  return {
    /** Returns `src` only if present and not marked broken. */
    usable(src?: string | null): string | undefined {
      if (!src) return undefined
      return broken[src] ? undefined : src
    },

    /** Records a broken URL so components immediately show their fallback UI. */
    markBroken(src?: string | null) {
      if (!src || broken[src]) return
      broken[src] = true
    },

    /** Bound directly to `<img onerror={covers.handleError} />`. */
    handleError: (event: Event) => {
      const el = event.currentTarget as HTMLImageElement | null
      const attrSrc = el?.getAttribute('src')
      const resolvedSrc = el?.src
      if (attrSrc && !broken[attrSrc]) broken[attrSrc] = true
      if (resolvedSrc && !broken[resolvedSrc]) broken[resolvedSrc] = true
    },

    /** Clears recorded failures when reloading a library list or reopening a modal. */
    reset() {
      broken = {}
    },
  }
}

/**
 * Svelte action for containers rendering sanitized HTML (e.g. AI chat markdown).
 * Image `error` events do not bubble, so capture-phase listening hides broken
 * inline images before WKWebView leaves a `[?]` box behind.
 */
export function hideBrokenImages(node: HTMLElement) {
  const onError = (event: Event) => {
    const target = event.target
    if (target instanceof HTMLImageElement) {
      target.style.display = 'none'
    }
  }
  node.addEventListener('error', onError, true)
  return {
    destroy() {
      node.removeEventListener('error', onError, true)
    },
  }
}
