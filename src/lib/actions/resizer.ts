import { columnState } from '../columnState.svelte.ts';

export function resizer(node: HTMLElement) {
  let isResizing = false;
  let startX = 0;
  let startTitleFr = 0;
  let startAlbumFr = 0;
  let ratio = 1; // px per fr

  function handleMousedown(e: MouseEvent) {
    // The node is the .resizer div. Its parent is .col-title. 
    // The next sibling is .col-album.
    const titleCol = node.parentElement;
    if (!titleCol) return;
    const albumCol = titleCol.nextElementSibling as HTMLElement;
    if (!albumCol || !albumCol.classList.contains('col-album')) return;

    isResizing = true;
    startX = e.clientX;
    startTitleFr = columnState.titleWidth;
    startAlbumFr = columnState.albumWidth;

    const totalPx = titleCol.clientWidth + albumCol.clientWidth;
    const totalFr = startTitleFr + startAlbumFr;
    ratio = totalPx / totalFr;

    window.addEventListener('mousemove', handleMousemove);
    window.addEventListener('mouseup', handleMouseup);
    
    document.body.style.cursor = 'col-resize';
    document.body.style.userSelect = 'none';
    node.classList.add('active');
  }

  function handleMousemove(e: MouseEvent) {
    if (!isResizing) return;
    const deltaX = e.clientX - startX;
    const deltaFr = deltaX / ratio;
    
    let newTitleFr = startTitleFr + deltaFr;
    let newAlbumFr = startAlbumFr - deltaFr;
    
    // Set minimum widths (e.g. roughly 100px)
    const minFr = 100 / ratio;
    
    if (newTitleFr < minFr) {
      newTitleFr = minFr;
      newAlbumFr = startTitleFr + startAlbumFr - minFr;
    }
    if (newAlbumFr < minFr) {
      newAlbumFr = minFr;
      newTitleFr = startTitleFr + startAlbumFr - minFr;
    }
    
    columnState.titleWidth = newTitleFr;
    columnState.albumWidth = newAlbumFr;
  }

  function handleMouseup() {
    if (!isResizing) return;
    isResizing = false;
    window.removeEventListener('mousemove', handleMousemove);
    window.removeEventListener('mouseup', handleMouseup);
    document.body.style.cursor = '';
    document.body.style.userSelect = '';
    node.classList.remove('active');
    columnState.save();
  }

  node.addEventListener('mousedown', handleMousedown);

  return {
    destroy() {
      node.removeEventListener('mousedown', handleMousedown);
    }
  };
}
