import { useCallback, useEffect, useRef, useState } from "react";
import { useHotkey } from "@/hooks/useHotkey";
import { DISMISSIBLE_OVERLAY_SELECTOR } from "@/lib/mobileBackStack";
import { useChat } from "@/stores/chat";

/** Window within which a second Escape press confirms stopping the running agent. */
const STOP_CONFIRM_MS = 600;

/**
 * Double-Échap stops the running agent — never while typing in a non-empty composer, in a single-line input
 * (chat rename), or while a dialog/menu/popover is open (they own Échap). True after the first press.
 */
export function useStopOnEscape(threadId: string, active: boolean): boolean {
  const [confirmStop, setConfirmStop] = useState(false);
  const stopTimerRef = useRef<number | null>(null);
  const stopArmedUntilRef = useRef(0);

  const clearStopConfirm = useCallback(() => {
    stopArmedUntilRef.current = 0;
    if (stopTimerRef.current !== null) {
      window.clearTimeout(stopTimerRef.current);
      stopTimerRef.current = null;
    }
    setConfirmStop(false);
  }, []);

  useEffect(() => {
    if (!active) clearStopConfirm();
  }, [active, clearStopConfirm]);

  useEffect(() => clearStopConfirm, [clearStopConfirm]);

  useHotkey(
    "escape",
    (e) => {
      if (e.repeat || e.isComposing) return;
      const target = e.target as HTMLElement | null;
      if (target?.tagName === "INPUT") return;
      if (
        target instanceof HTMLTextAreaElement &&
        target.hasAttribute("data-composer") &&
        target.value.trim().length > 0
      ) {
        return;
      }
      if (document.querySelector(`${DISMISSIBLE_OVERLAY_SELECTOR}, #slash-menu-listbox, #mention-menu-listbox`)) {
        return;
      }
      const now = performance.now();
      if (now <= stopArmedUntilRef.current) {
        clearStopConfirm();
        void useChat.getState().stop(threadId);
        return;
      }
      stopArmedUntilRef.current = now + STOP_CONFIRM_MS;
      setConfirmStop(true);
      if (stopTimerRef.current !== null) window.clearTimeout(stopTimerRef.current);
      stopTimerRef.current = window.setTimeout(() => {
        stopTimerRef.current = null;
        stopArmedUntilRef.current = 0;
        setConfirmStop(false);
      }, STOP_CONFIRM_MS);
    },
    { enabled: active, allowInInputs: true },
  );

  return confirmStop;
}
