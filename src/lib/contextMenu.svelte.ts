import type { Track } from './audio.svelte.ts';

export interface ContextMenuState {
  isOpen: boolean;
  x: number;
  y: number;
  track: Track | null;
  /**
   * `timeStamp` of the right-click that opened the menu.
   *
   * Svelte flushes state synchronously inside an event handler, so the menu is
   * already in the DOM by the time that same right-click reaches the
   * document-level "clicked outside" listener — which then closed it again in
   * the same event. The menu blinked and no item was ever clickable.
   */
  openedBy: number;
}

export const contextMenuState: ContextMenuState = $state({
  isOpen: false,
  x: 0,
  y: 0,
  track: null,
  openedBy: -1
});

export function openContextMenu(e: MouseEvent, track: Track) {
  e.preventDefault();
  contextMenuState.isOpen = true;
  contextMenuState.x = e.clientX;
  contextMenuState.y = e.clientY;
  contextMenuState.track = track;
  contextMenuState.openedBy = e.timeStamp;
}

export function closeContextMenu() {
  contextMenuState.isOpen = false;
  contextMenuState.track = null;
  contextMenuState.openedBy = -1;
}
