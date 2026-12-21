export type ShazamState = 'idle' | 'listening' | 'processing' | 'found' | 'not_found' | 'error';

export interface ShazamResult {
  title: string;
  artist: string;
  album: string;
  cover_url: string;
  shazam_url: string;
  isrc: string;
}

export function normalizeString(str?: string | null): string {
  if (!str || typeof str !== 'string') return '';
  return str
    .toLowerCase()
    .replace(/&/g, 'and')
    .replace(/\s*\([^)]*\)/g, '')
    .replace(/\s*\[[^\]]*\]/g, '')
    .replace(/[^\p{L}\p{N}]/gu, '');
}

export function isAlreadyDownloaded(
  res: { title?: string; artist?: string } | null,
  allTracks: Array<{ title?: string; artist?: string }> | null | undefined
): boolean {
  if (!res || !allTracks || allTracks.length === 0) return false;

  const sTitle = normalizeString(res.title);
  const sArtist = normalizeString(res.artist);
  if (!sTitle || !sArtist) return false;

  return allTracks.some(t => {
    if (!t) return false;
    const tTitle = normalizeString(t.title);
    const tArtist = normalizeString(t.artist);
    return Boolean(tTitle && tArtist && tTitle === sTitle && tArtist === sArtist);
  });
}

export function formatShazamError(err: unknown, fallback = 'Unknown error'): string {
  let raw = ''
  if (typeof err === 'string') {
    raw = err
  } else if (err instanceof Error) {
    raw = err.message
  } else if (err && typeof err === 'object' && 'message' in err && typeof (err as { message?: unknown }).message === 'string') {
    raw = (err as { message: string }).message
  } else if (err !== null && err !== undefined) {
    raw = String(err)
  }
  const cleaned = raw.replace(/^(?:BackendError|Error)\s*:\s*/i, '').trim()
  return cleaned || fallback
}

export class ShazamStateMachine {
  state: ShazamState = 'idle';

  start(): boolean {
    if (this.state === 'idle' || this.state === 'found' || this.state === 'not_found' || this.state === 'error') {
      this.state = 'listening';
      return true;
    }
    return false;
  }

  process(): boolean {
    if (this.state === 'listening') {
      this.state = 'processing';
      return true;
    }
    return false;
  }

  found(): boolean {
    if (this.state === 'processing') {
      this.state = 'found';
      return true;
    }
    return false;
  }

  notFound(): boolean {
    if (this.state === 'processing') {
      this.state = 'not_found';
      return true;
    }
    return false;
  }

  error(): void {
    this.state = 'error';
  }

  cancel(): void {
    this.state = 'idle';
  }
}
