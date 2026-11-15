/**
 * Moves a floating overlay node (modal backdrop, menu, popover) to `document.body`
 * so `position: fixed; inset: 0` escapes ancestor `backdrop-filter`, `transform`,
 * or `overflow: clip` containing blocks (such as `.app-main.glass` and `footer.player-bar.glass`).
 */
export function portalToBody(node: HTMLElement) {
  if (typeof document !== 'undefined' && document.body) {
    document.body.appendChild(node)
  }
  return {
    destroy() {
      node.remove()
    },
  }
}
