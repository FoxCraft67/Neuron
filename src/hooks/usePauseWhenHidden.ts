import { useEffect } from "react";
import { realignStatusAnimations } from "@/lib/animationClock";
import { appWindow, isTauri } from "@/lib/ipc";

/** The window's state is read once things settled: it loses the focus just before it hides. */
const SETTLE_MS = 250;

/**
 * Pauses the endless status animations while nobody can see the window (tray, minimized): the webview doesn't know it
 * is hidden and would keep drawing them. Only CSS animations (`html[data-hidden]`, styles/index.css): agent events,
 * notifications and timers go on. A visible window without the focus (second screen) stays animated.
 */
export function usePauseWhenHidden(): void {
  useEffect(() => {
    if (!isTauri()) return;
    const root = document.documentElement;
    let disposed = false;
    let timer: number | null = null;
    const unlisten: (() => void)[] = [];

    const resume = () => {
      if (root.dataset.hidden === undefined) return;
      delete root.dataset.hidden;
      realignStatusAnimations();
      window.removeEventListener("pointermove", resume);
    };
    const check = () => {
      timer = null;
      appWindow
        .isShown()
        .then((shown) => {
          if (disposed) return;
          if (shown) resume();
          else {
            root.dataset.hidden = "";
            // Safety net: a pointer over the window means it is visible, whatever the system reported.
            window.addEventListener("pointermove", resume, { once: true });
          }
        })
        .catch(() => undefined);
    };
    const schedule = () => {
      if (timer !== null) window.clearTimeout(timer);
      timer = window.setTimeout(check, SETTLE_MS);
    };
    const keep = (fn: () => void) => {
      if (disposed) fn();
      else unlisten.push(fn);
    };

    schedule();
    appWindow.onVisibilityChanged(schedule).then(keep).catch(() => undefined);
    appWindow.onResized(schedule).then(keep).catch(() => undefined);
    appWindow
      .onFocusChanged((focused) => {
        if (focused) resume();
        schedule();
      })
      .then(keep)
      .catch(() => undefined);

    return () => {
      disposed = true;
      if (timer !== null) window.clearTimeout(timer);
      unlisten.forEach((fn) => fn());
      resume();
    };
  }, []);
}
