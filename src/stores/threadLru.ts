/** Maximum number of inactive chat timelines / agent graphs kept resident in WebView memory. */
export const MAX_CACHED_THREADS = 12;

/** Record `id` as the most recently accessed thread in an insertion-ordered LRU list. */
export function touchLru(order: string[], id: string): void {
  const idx = order.indexOf(id);
  if (idx >= 0) order.splice(idx, 1);
  order.push(id);
}

/** Remove `id` from the LRU list (e.g. when forgotten/deleted). */
export function dropLru(order: string[], id: string): void {
  const idx = order.indexOf(id);
  if (idx >= 0) order.splice(idx, 1);
}

/**
 * Returns the oldest non-protected thread ids to evict so the number of resident inactive entries
 * stays at or below `maxCached`. Protected ids (focused or active threads) are never evicted.
 */
export function pickLruEvictions(
  order: readonly string[],
  maxCached: number,
  isProtected: (id: string) => boolean,
): string[] {
  if (order.length <= maxCached) return [];
  const evictableCount = order.length - maxCached;
  const evicted: string[] = [];
  for (const id of order) {
    if (evicted.length >= evictableCount) break;
    if (!isProtected(id)) evicted.push(id);
  }
  return evicted;
}
