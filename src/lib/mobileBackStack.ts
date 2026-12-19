/**
 * History-backed back navigation controller for the phone app (`mobile/MobileApp.tsx`).
 *
 * Android's system back button/gesture and the in-app back arrow both step through the WebView's
 * session history. Each navigation layer above the bottom tabs (depth 1: chat / draft / project
 * picker; depth 2: the chat's Agents graph tab) owns one synthetic history entry pushed on the
 * user action that opened it, so consecutive back presses step down cleanly (overlay -> Agents tab
 * -> Conversation -> tabs).
 */

/**
 * Floating dismissible overlays that close on `Escape` (Radix Dialog, AlertDialog, Sheet,
 * DropdownMenu, ContextMenu, Popover, Select, HoverCard).
 *
 * Deliberately omits bare `[role="listbox"]`: inline listboxes such as the Agents graph chip bar
 * (`AgentsGraphView`) are not overlays and do not close on `Escape`, so matching them would trap
 * back navigation. Floating Radix listboxes live inside `[data-radix-popper-content-wrapper]` or
 * `[role="dialog"]` and are already covered.
 */
export const DISMISSIBLE_OVERLAY_SELECTOR =
  '[role="dialog"], [role="alertdialog"], [role="menu"], [data-radix-popper-content-wrapper]';

export interface BackHistoryState {
  neuronDepth: number;
}

export interface BackHistoryAdapter {
  pushState: (data: BackHistoryState) => void;
  go: (delta: number) => void;
  hasOpenOverlay: () => boolean;
  dismissOverlay: () => void;
}

export interface MobileBackStack {
  /** Synchronize synthetic history entries with the current UI navigation depth (0, 1, 2…). */
  sync: (targetDepth: number) => void;
  /** Handle a browser `popstate` event (`event.state`). */
  handlePopState: (state: unknown, onStepBack: () => void) => void;
  /** Trigger one back step from the in-app back arrow (uses history when available, else falls back). */
  requestBack: (onStepBack: () => void) => void;
  /** Pop any remaining synthetic entries when the host unmounts. */
  cleanup: () => void;
  /** Current tracked synthetic depth (for diagnostics & tests). */
  depth: () => number;
}

function readNeuronDepth(state: unknown): number {
  if (
    state !== null &&
    typeof state === "object" &&
    "neuronDepth" in state &&
    typeof (state as { neuronDepth?: unknown }).neuronDepth === "number" &&
    Number.isFinite((state as { neuronDepth: number }).neuronDepth)
  ) {
    return Math.max(0, Math.floor((state as { neuronDepth: number }).neuronDepth));
  }
  return 0;
}

export function createMobileBackStack(adapter: BackHistoryAdapter): MobileBackStack {
  let historyDepth = 0;
  let ignoredPops = 0;

  return {
    sync(targetDepth: number) {
      const target = Math.max(0, Math.floor(targetDepth));
      if (target > historyDepth) {
        while (historyDepth < target) {
          historyDepth += 1;
          adapter.pushState({ neuronDepth: historyDepth });
        }
      } else if (target < historyDepth) {
        const delta = historyDepth - target;
        historyDepth = target;
        ignoredPops += 1;
        adapter.go(-delta);
      }
    },

    handlePopState(state: unknown, onStepBack: () => void) {
      if (ignoredPops > 0) {
        ignoredPops -= 1;
        return;
      }
      if (adapter.hasOpenOverlay()) {
        // Restore the popped entry so the active overlay closes without leaving the screen underneath.
        const currentDepth = readNeuronDepth(state);
        const restoreTo = Math.max(historyDepth, currentDepth + 1);
        for (let d = currentDepth + 1; d <= restoreTo; d += 1) {
          adapter.pushState({ neuronDepth: d });
        }
        historyDepth = restoreTo;
        adapter.dismissOverlay();
        return;
      }
      const poppedTo = readNeuronDepth(state);
      if (poppedTo < historyDepth) {
        historyDepth = poppedTo;
      } else if (historyDepth > 0) {
        historyDepth -= 1;
      }
      onStepBack();
    },

    requestBack(onStepBack: () => void) {
      if (historyDepth > 0) {
        adapter.go(-1);
        return;
      }
      if (adapter.hasOpenOverlay()) {
        adapter.dismissOverlay();
        return;
      }
      onStepBack();
    },

    cleanup() {
      if (historyDepth <= 0) return;
      const delta = historyDepth;
      historyDepth = 0;
      ignoredPops += 1;
      adapter.go(-delta);
    },

    depth() {
      return historyDepth;
    },
  };
}
