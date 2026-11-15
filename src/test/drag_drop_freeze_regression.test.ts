import { describe, it, expect } from 'vitest'
import fs from 'fs'
import path from 'path'

describe('Tauri v2 Drag-and-Drop Overlay Freeze Regression Suite', () => {
  const appSvelte = fs.readFileSync(path.resolve('src/App.svelte'), 'utf8')
  const roomViewSvelte = fs.readFileSync(path.resolve('src/lib/components/RoomView.svelte'), 'utf8')
  const queueViewSvelte = fs.readFileSync(path.resolve('src/lib/components/QueueView.svelte'), 'utf8')
  const appCss = fs.readFileSync(path.resolve('src/app.css'), 'utf8')

  it('subscribes to Tauri v2 tauri://drag-drop event (not solely legacy tauri://drop) so OS drops always dismiss isDraggingFile', () => {
    expect(appSvelte).toContain("trackSub<{ paths?: string[] }>('tauri://drag-drop', handleOsFileDrop)")
    expect(appSvelte).toContain("trackSub('tauri://drag-leave'")
  })

  it('requires non-empty external file paths on tauri://drag-enter so internal DOM/image/text drags never trigger the full-screen overlay', () => {
    expect(appSvelte).toContain('internalDomDragActive || document.documentElement.dataset.internalDrag')
    expect(appSvelte).toContain('Array.isArray(paths) && paths.length > 0')
  })

  it('enforces pointer-events: none on .drag-overlay and self-healing pointerdown/Escape/blur reset listeners so UI navigation can never lock up', () => {
    const dragOverlayBlock = appSvelte.slice(appSvelte.indexOf('.drag-overlay {'))
    expect(dragOverlayBlock).toContain('pointer-events: none;')
    expect(appSvelte).toContain("window.addEventListener('pointerdown', clearDragOverlay, true)")
    expect(appSvelte).toContain("window.addEventListener('keydown', onEscapeClearDrag, true)")
    expect(appSvelte).toContain("window.addEventListener('blur', clearDragOverlay)")
  })

  it('uses Pointer Capture instead of HTML5 draggable attributes in RoomView and QueueView and disables native ghost-image drag in app.css', () => {
    expect(roomViewSvelte).not.toMatch(/(?<!class:)draggable=/)
    expect(roomViewSvelte).not.toContain('ondragstart=')
    expect(roomViewSvelte).toContain('onpointerdown={(e) => onQueuePointerDown(e, index)}')
    expect(roomViewSvelte).toContain('onpointercancel={(e) => finishQueuePointerDrag(e, false)}')

    expect(queueViewSvelte).not.toMatch(/(?<!class:)draggable=/)
    expect(queueViewSvelte).not.toContain('ondragstart=')
    expect(queueViewSvelte).toContain('onpointerdown={(e) => handlePointerDown(')
    expect(queueViewSvelte).toContain('onpointercancel={(e) => finishPointerDrag(e, false)}')

    expect(appCss).toContain('-webkit-user-drag: none;')
  })
})
