import { type PointerEvent, useRef } from "react";
import { t } from "@/i18n";
import { DOCK_DEFAULT, useLayout } from "@/stores/layout";

/** Pointer travel (px) before a press on the edge counts as a drag. */
const DRAG_THRESHOLD = 3;

/**
 * Left edge of the live threads panel: drag to resize (remembered), double-click for the default width.
 * Sits inside the panel so it never covers the chat's scrollbar.
 */
export function DockResizer({ onResizingChange }: { onResizingChange: (resizing: boolean) => void }) {
  const drag = useRef<{ x: number; width: number; moved: boolean } | null>(null);

  const onPointerDown = (e: PointerEvent<HTMLDivElement>) => {
    if (e.button !== 0) return;
    e.preventDefault();
    e.currentTarget.setPointerCapture(e.pointerId);
    // Displayed width, which a small window may cap below the stored one.
    const width = e.currentTarget.parentElement?.offsetWidth ?? useLayout.getState().dockWidth;
    drag.current = { x: e.clientX, width, moved: false };
  };

  const onPointerMove = (e: PointerEvent<HTMLDivElement>) => {
    const d = drag.current;
    if (!d) return;
    const dx = d.x - e.clientX;
    if (!d.moved) {
      if (Math.abs(dx) < DRAG_THRESHOLD) return;
      d.moved = true;
      onResizingChange(true);
    }
    useLayout.getState().setDockWidth(Math.min(d.width + dx, window.innerWidth / 2));
  };

  const endDrag = () => {
    const moved = drag.current?.moved;
    drag.current = null;
    if (!moved) return;
    onResizingChange(false);
    useLayout.getState().saveDockWidth();
  };

  const reset = () => {
    useLayout.getState().setDockWidth(DOCK_DEFAULT);
    useLayout.getState().saveDockWidth();
  };

  return (
    <div
      role="separator"
      aria-orientation="vertical"
      aria-label={t("shell.resizeDock")}
      title={t("shell.resizeDockHint")}
      className="absolute inset-y-0 left-0 z-20 w-2 cursor-col-resize touch-none select-none after:absolute after:inset-y-0 after:left-0 after:w-[2px] after:transition-colors after:duration-150 hover:after:bg-sidebar-border active:after:bg-sidebar-border"
      onPointerDown={onPointerDown}
      onPointerMove={onPointerMove}
      onPointerUp={endDrag}
      onLostPointerCapture={endDrag}
      onDoubleClick={reset}
    />
  );
}
