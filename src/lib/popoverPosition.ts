export interface AnchorRect {
  left: number
  top: number
  width: number
  height: number
}

export interface AnchoredPopoverPosition {
  left: number
  bottom: number
}

export interface ComputePopoverAboveAnchorOptions {
  margin?: number
  gap?: number
  playerBarTop?: number | null
  fallbackBottom?: number
}

/**
 * Computes fixed-position `left` and `bottom` pixel coordinates placing a
 * portaled popover centered above its trigger button, clamped inside the
 * viewport and cleared above the player bar top edge when supplied.
 */
export function computePopoverAboveAnchor(
  anchor: AnchorRect | null | undefined,
  menuWidth: number,
  viewportWidth: number,
  viewportHeight: number,
  options: ComputePopoverAboveAnchorOptions = {},
): AnchoredPopoverPosition {
  const margin = options.margin ?? 12
  const gap = options.gap ?? 10
  const fallbackBottom = options.fallbackBottom ?? 118
  const safeWidth = Math.max(120, Math.min(menuWidth, viewportWidth - margin * 2))

  if (anchor && anchor.width > 0 && anchor.height > 0) {
    const centerX = anchor.left + anchor.width / 2
    const idealLeft = centerX - safeWidth / 2
    const maxLeft = Math.max(margin, viewportWidth - safeWidth - margin)
    const left = Math.round(Math.min(Math.max(margin, idealLeft), maxLeft))
    const referenceTop =
      typeof options.playerBarTop === 'number' && options.playerBarTop > 0
        ? Math.min(anchor.top, options.playerBarTop)
        : anchor.top
    const bottom = Math.round(Math.max(margin, viewportHeight - referenceTop + gap))
    return { left, bottom }
  }

  const left = Math.round(Math.max(margin, viewportWidth - safeWidth - margin))
  const bottom = Math.round(
    typeof options.playerBarTop === 'number' && options.playerBarTop > 0
      ? Math.max(margin, viewportHeight - options.playerBarTop + gap)
      : fallbackBottom,
  )
  return { left, bottom }
}
