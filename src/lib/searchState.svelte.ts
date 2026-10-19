type SearchSource = 'library' | 'youtube' | 'both'

class SearchState {
  searchQuery = $state('');
  activeGenre = $state('');
  
  #searchSource = $state<SearchSource>('library');
  
  constructor() {
    const saved = localStorage.getItem('omni_search_source') as SearchSource | null;
    if (saved === 'library' || saved === 'youtube' || saved === 'both') {
      this.#searchSource = saved;
    }
  }

  get searchSource(): SearchSource {
    return this.#searchSource;
  }

  set searchSource(value: SearchSource) {
    this.#searchSource = value;
    localStorage.setItem('omni_search_source', value);
  }
}

export const searchState = new SearchState();
