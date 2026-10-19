export function isYouTubeUrl(text: string): boolean {
  return /^(https?:\/\/)?(www\.)?(youtube\.com|youtu\.be|music\.youtube\.com)\//i.test(text.trim());
}

export function formatViewCount(count: number): string {
  if (count >= 1_000_000_000) return (count / 1_000_000_000).toFixed(1) + 'B';
  if (count >= 1_000_000) return (count / 1_000_000).toFixed(1) + 'M';
  if (count >= 1_000) return (count / 1_000).toFixed(1) + 'K';
  return count.toString();
}
