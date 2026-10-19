export class ColumnState {
  titleWidth = $state(Number(localStorage.getItem('col-title-width')) || 200);
  albumWidth = $state(Number(localStorage.getItem('col-album-width')) || 120);

  save() {
    localStorage.setItem('col-title-width', this.titleWidth.toString());
    localStorage.setItem('col-album-width', this.albumWidth.toString());
  }
}

export const columnState = new ColumnState();
