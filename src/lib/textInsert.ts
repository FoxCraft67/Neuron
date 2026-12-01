/**
 * Insert text at the caret of a text field as if typed: `insertText` keeps the native undo history (Ctrl+Z) and
 * fires the input event React listens to. Deprecated, but still the only way to do that in WebView2 and WebKitGTK;
 * `setRangeText` is the fallback where `execCommand` is unavailable.
 */
export function insertText(el: HTMLElement, text: string): void {
  el.focus();
  if (document.execCommand("insertText", false, text)) return;
  if (el instanceof HTMLTextAreaElement || el instanceof HTMLInputElement) {
    el.setRangeText(text, el.selectionStart ?? el.value.length, el.selectionEnd ?? el.value.length, "end");
    el.dispatchEvent(new Event("input", { bubbles: true }));
  }
}
