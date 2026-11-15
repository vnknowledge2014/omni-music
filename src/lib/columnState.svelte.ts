import { safeLocalGet, safeLocalSet } from './storage';

export class ColumnState {
  titleWidth = $state(Number(safeLocalGet('col-title-width')) || 200);
  albumWidth = $state(Number(safeLocalGet('col-album-width')) || 120);

  save() {
    safeLocalSet('col-title-width', this.titleWidth.toString());
    safeLocalSet('col-album-width', this.albumWidth.toString());
  }
}

export const columnState = new ColumnState();
