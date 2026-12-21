/** Live dock width bounds (px). */
export const DOCK_MIN = 260;
export const DOCK_MAX = 760;
export const DOCK_DEFAULT = 368;
/** Minimum width kept for the main view beside the live dock (px). */
export const DOCK_MIN_MAIN_WIDTH = 320;

/** Upper bound for live dock resizing, keeping enough room for the main view beside it. */
export function resolveDockMaxWidth(containerWidth?: number, viewportWidth?: number): number {
  const availableCap =
    containerWidth !== undefined && Number.isFinite(containerWidth) && containerWidth > 0
      ? Math.floor(containerWidth - DOCK_MIN_MAIN_WIDTH)
      : viewportWidth !== undefined && Number.isFinite(viewportWidth) && viewportWidth > 0
        ? Math.floor(viewportWidth * 0.6)
        : DOCK_MAX;
  return Math.max(DOCK_MIN, Math.min(DOCK_MAX, availableCap));
}

/** Clamp and round a dock width within `[DOCK_MIN, min(DOCK_MAX, maxWidth)]`. */
export function clampDockWidth(width: number, maxWidth = DOCK_MAX): number {
  const hi = Math.max(DOCK_MIN, Math.min(DOCK_MAX, maxWidth));
  return Math.round(Math.min(hi, Math.max(DOCK_MIN, width)));
}

/** Parse a persisted `localStorage` dock width value, falling back to `DOCK_DEFAULT`. */
export function parseSavedDockWidth(raw: string | null): number {
  if (raw === null || raw.trim() === "") return DOCK_DEFAULT;
  const saved = Number(raw);
  return Number.isFinite(saved) && saved > 0 ? clampDockWidth(saved) : DOCK_DEFAULT;
}
