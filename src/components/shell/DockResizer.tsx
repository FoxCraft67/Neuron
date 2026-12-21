import { type KeyboardEvent, type PointerEvent, useEffect, useRef } from "react";
import { createPortal } from "react-dom";
import { cn } from "cn";
import { t } from "@/i18n";
import { clampDockWidth, DOCK_DEFAULT, DOCK_MIN, useLayout } from "@/stores/layout";

/** Pointer travel (px) before a press on the rail counts as a drag rather than a click. */
const DRAG_THRESHOLD = 3;
const KEYBOARD_STEP = 24;
const KEYBOARD_LARGE_STEP = 64;

interface DockResizerProps {
  /** Currently displayed dock width (px), used as the drag origin so dragging never jumps when clamped. */
  width: number;
  /** Current upper bound for the dock width (px), based on the available space beside the main view. */
  maxWidth: number;
  /** Whether a drag is currently active. */
  resizing: boolean;
  /** Notifies the dock when dragging starts or ends (disables width transitions during drag). */
  onResizingChange: (resizing: boolean) => void;
}

interface DragState {
  pointerId: number;
  startX: number;
  startWidth: number;
  initialStoredWidth: number;
  moved: boolean;
  next: number | null;
  raf: number | null;
  cleanup: () => void;
}

/**
 * Left edge of the live threads dock: drag to resize (remembered), double-click or press Home/Enter to reset.
 * Uses window pointer listeners + a lightweight cursor overlay (instead of setPointerCapture on a moving handle
 * or a global `:root *` selector) to stay responsive on both WebView2 and WebKitGTK.
 */
export function DockResizer({ width, maxWidth, resizing, onResizingChange }: DockResizerProps) {
  const dragRef = useRef<DragState | null>(null);
  const maxWidthRef = useRef(maxWidth);
  maxWidthRef.current = maxWidth;
  const onResizingChangeRef = useRef(onResizingChange);
  onResizingChangeRef.current = onResizingChange;

  useEffect(() => {
    return () => {
      const d = dragRef.current;
      dragRef.current = null;
      if (!d) return;
      d.cleanup();
      if (d.raf !== null) cancelAnimationFrame(d.raf);
      if (d.moved) {
        useLayout.getState().setDockWidth(d.initialStoredWidth);
        onResizingChangeRef.current(false);
      }
    };
  }, []);

  const onPointerDown = (e: PointerEvent<HTMLDivElement>) => {
    if (e.button !== 0 || dragRef.current) return;
    e.preventDefault();
    const pointerId = e.pointerId;
    const initialStoredWidth = useLayout.getState().dockWidth;

    const finish = (commit: boolean) => {
      const d = dragRef.current;
      if (!d) return;
      dragRef.current = null;
      d.cleanup();
      if (d.raf !== null) cancelAnimationFrame(d.raf);
      if (!d.moved) return;
      onResizingChangeRef.current(false);
      if (!commit) {
        useLayout.getState().setDockWidth(d.initialStoredWidth);
        return;
      }
      if (d.next !== null) {
        useLayout.getState().setDockWidth(d.next, maxWidthRef.current);
      }
      useLayout.getState().saveDockWidth();
    };

    const onMove = (ev: globalThis.PointerEvent) => {
      const d = dragRef.current;
      if (!d || ev.pointerId !== d.pointerId) return;
      const dx = ev.clientX - d.startX;
      if (!d.moved && Math.abs(dx) < DRAG_THRESHOLD) return;
      if (!d.moved) {
        d.moved = true;
        onResizingChangeRef.current(true);
      }
      const clamped = clampDockWidth(d.startWidth - dx, maxWidthRef.current);
      if (clamped === d.next) return;
      d.next = clamped;
      if (d.raf !== null) return;
      d.raf = requestAnimationFrame(() => {
        d.raf = null;
        if (d.next === null) return;
        useLayout.getState().setDockWidth(d.next, maxWidthRef.current);
      });
    };

    const onUp = (ev: globalThis.PointerEvent) => {
      if (ev.pointerId === pointerId) finish(true);
    };
    const onCancel = (ev: globalThis.PointerEvent) => {
      if (ev.pointerId === pointerId) finish(false);
    };
    const onBlur = () => finish(true);
    const onWindowKeyDown = (ev: globalThis.KeyboardEvent) => {
      if (ev.key === "Escape") {
        ev.preventDefault();
        finish(false);
      }
    };

    const cleanup = () => {
      window.removeEventListener("pointermove", onMove);
      window.removeEventListener("pointerup", onUp);
      window.removeEventListener("pointercancel", onCancel);
      window.removeEventListener("blur", onBlur);
      window.removeEventListener("keydown", onWindowKeyDown);
    };

    dragRef.current = {
      pointerId,
      startX: e.clientX,
      startWidth: width,
      initialStoredWidth,
      moved: false,
      next: null,
      raf: null,
      cleanup,
    };

    window.addEventListener("pointermove", onMove);
    window.addEventListener("pointerup", onUp);
    window.addEventListener("pointercancel", onCancel);
    window.addEventListener("blur", onBlur);
    window.addEventListener("keydown", onWindowKeyDown);
  };

  const onReset = () => {
    useLayout.getState().setDockWidth(DOCK_DEFAULT);
    useLayout.getState().saveDockWidth();
  };

  const onKeyDown = (e: KeyboardEvent<HTMLDivElement>) => {
    const step = e.shiftKey ? KEYBOARD_LARGE_STEP : KEYBOARD_STEP;
    if (e.key === "ArrowLeft" || e.key === "ArrowRight") {
      e.preventDefault();
      const next = width + (e.key === "ArrowLeft" ? step : -step);
      useLayout.getState().setDockWidth(next, maxWidth);
      useLayout.getState().saveDockWidth();
    } else if (e.key === "Home" || e.key === "Enter" || e.key === " ") {
      e.preventDefault();
      onReset();
    }
  };

  return (
    <>
      {resizing &&
        createPortal(
          <div aria-hidden className="fixed inset-0 z-50 cursor-col-resize select-none" />,
          document.body,
        )}
      <div
        role="separator"
        tabIndex={0}
        data-slot="dock-resizer"
        data-resizing={resizing ? "" : undefined}
        aria-orientation="vertical"
        aria-label={t("shell.resizeDock")}
        aria-valuenow={width}
        aria-valuemin={DOCK_MIN}
        aria-valuemax={maxWidth}
        title={t("shell.resizeDockHint")}
        onPointerDown={onPointerDown}
        onDoubleClick={onReset}
        onKeyDown={onKeyDown}
        className={cn(
          "group/dock-resize absolute inset-y-0 -left-[3px] z-20 w-2.5 touch-none cursor-col-resize outline-none",
          "after:pointer-events-none after:absolute after:inset-y-0 after:left-[3px] after:w-[2px] after:transition-colors after:duration-150",
          resizing
            ? "after:bg-ring"
            : "after:bg-transparent hover:after:bg-muted-foreground/50 focus-visible:after:bg-ring",
        )}
      />
    </>
  );
}
