import type { ChatItem } from "../../bindings/ChatItem.ts";

/** Initial number of timeline items rendered when opening a long chat. */
export const TIMELINE_WINDOW_INITIAL = 80;
/** Number of earlier items prepended each time the user scrolls near the top. */
export const TIMELINE_WINDOW_STEP = 80;
/** Lookback budget (in items) to align the window start cleanly on a user turn boundary. */
const TURN_ALIGN_LOOKBACK = 16;
/** Recent FileEditBlock tool items kept open by default even across earlier turns. */
const RECENT_DIFF_COUNT = 3;

/**
 * Computes the inclusive start index of the rendered timeline window for `items`.
 * Aligns on a nearby `user` message boundary when possible so turns are not split mid-reply.
 */
export function computeWindowStart(items: readonly ChatItem[], visibleCount: number): number {
  if (items.length <= visibleCount) return 0;
  const raw = Math.max(0, items.length - visibleCount);
  const floor = Math.max(0, raw - TURN_ALIGN_LOOKBACK);
  for (let i = raw; i >= floor; i--) {
    if (items[i]?.kind === "user") return i;
  }
  return raw;
}

/**
 * Returns the set of tool item ids whose `FileEditBlock` diffs should start expanded:
 * every edit in the latest turn (after the last `user` message) plus at least the last
 * `RECENT_DIFF_COUNT` file-edit tool calls.
 */
export function computeDefaultOpenDiffIds(items: readonly ChatItem[]): Set<string> {
  const open = new Set<string>();
  let lastUserIdx = -1;
  for (let i = items.length - 1; i >= 0; i--) {
    if (items[i]?.kind === "user") {
      lastUserIdx = i;
      break;
    }
  }
  let recentEdits = 0;
  for (let i = items.length - 1; i >= 0; i--) {
    const it = items[i];
    if (!it || it.kind !== "tool" || it.status !== "ok" || it.changes.length === 0) continue;
    if (i > lastUserIdx || recentEdits < RECENT_DIFF_COUNT) {
      open.add(it.id);
      recentEdits++;
    } else {
      break;
    }
  }
  return open;
}
