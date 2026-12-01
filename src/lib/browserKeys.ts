/**
 * WebView2 / WebKitGTK is a browser: some keys and right-clicks open browser UI over Neuron (Ctrl+F find bar,
 * Ctrl+P print, F5 reload, "Back / Reload / Save as / Print" context menu…). Their default action is cancelled at
 * the window level; Neuron's own handlers (e.g. Radix ContextMenu) still receive the event.
 */
// Zoom (Ctrl + / - / 0) stays available.
const BLOCKED_CTRL = new Set(["f", "g", "p", "r", "u", "s", "h", "o"]);
const BLOCKED_KEYS = new Set(["F3", "F5", "F7", "BrowserBack", "BrowserForward", "BrowserRefresh"]);
const NON_TEXT_INPUTS = new Set([
  "button",
  "checkbox",
  "color",
  "file",
  "hidden",
  "image",
  "radio",
  "range",
  "reset",
  "submit",
]);

function isBrowserShortcut(e: KeyboardEvent): boolean {
  if (BLOCKED_KEYS.has(e.key)) return true;
  if (!(e.ctrlKey || e.metaKey) || e.altKey) return false;
  // Ctrl+Shift+I / C: developer tools (already off in release builds); Ctrl+Shift+R: hard reload.
  if (e.shiftKey) return ["i", "c", "r"].includes(e.key.toLowerCase());
  return BLOCKED_CTRL.has(e.key.toLowerCase());
}

/** Text fields (where the native Cut/Copy/Paste/spellcheck menu is kept). */
export function isEditable(target: EventTarget | null): boolean {
  if (!(target instanceof HTMLElement)) return false;
  if (target.isContentEditable) return true;
  if (target instanceof HTMLTextAreaElement) return !target.disabled;
  if (target instanceof HTMLInputElement) return !target.disabled && !NON_TEXT_INPUTS.has(target.type);
  return false;
}

/** Keep the native Copy menu when right-clicking directly on an active text selection. */
function hasSelectionAt(target: EventTarget | null): boolean {
  const sel = window.getSelection();
  if (!sel || sel.isCollapsed || !sel.toString()) return false;
  return target instanceof Node && sel.containsNode(target, true);
}

export function disableBrowserShortcuts(): void {
  window.addEventListener(
    "keydown",
    (e) => {
      if (isBrowserShortcut(e)) e.preventDefault();
    },
    { capture: true },
  );
  // Bubble phase: Neuron's own Radix ContextMenu handlers run first and open normally; anywhere else (except
  // editable fields and active text selections), the browser's page menu is suppressed.
  window.addEventListener("contextmenu", (e) => {
    if (e.defaultPrevented) return;
    if (isEditable(e.target) || hasSelectionAt(e.target)) return;
    e.preventDefault();
  });
}
