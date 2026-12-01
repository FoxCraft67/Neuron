/**
 * WebKitGTK 2.54.0 / 2.54.1 crash the whole app when the page pastes while the clipboard is empty (see
 * src-tauri/src/webkit.rs). On those versions only, the page never pastes by itself: paste shortcuts and the
 * middle click are cancelled and the backend reads the clipboard through GTK, which reports an empty clipboard
 * safely. Text is inserted at the caret; copied files and images go to the field's attachments when it accepts
 * them ([`PASTE_ATTACHMENTS_ATTR`] on an ancestor, listening to [`PASTE_ATTACHMENTS_EVENT`]).
 */
import type { ClipboardContent } from "@/bindings/ClipboardContent";
import { isEditable } from "@/lib/browserKeys";
import { diagnostics } from "@/lib/ipc";
import { insertText } from "@/lib/textInsert";

export const PASTE_ATTACHMENTS_ATTR = "data-paste-attachments";
export const PASTE_ATTACHMENTS_EVENT = "neuron:paste-attachments";

/** Detail of [`PASTE_ATTACHMENTS_EVENT`]. */
export type PastedAttachments = Extract<ClipboardContent, { kind: "files" } | { kind: "image" }>;

function isPasteShortcut(e: KeyboardEvent): boolean {
  if (e.isComposing || e.altKey) return false;
  // Ctrl+V, Ctrl+Shift+V (paste as plain text), Shift+Insert.
  if ((e.ctrlKey || e.metaKey) && e.key.toLowerCase() === "v") return true;
  return e.shiftKey && !e.ctrlKey && !e.metaKey && e.key === "Insert";
}

async function paste(target: HTMLElement, primary: boolean): Promise<void> {
  const host = primary ? null : target.closest<HTMLElement>(`[${PASTE_ATTACHMENTS_ATTR}]`);
  let content: ClipboardContent;
  try {
    content = await diagnostics.clipboardPaste(primary, host !== null);
  } catch {
    return;
  }
  switch (content.kind) {
    case "text":
      insertText(target, content.text);
      break;
    case "files":
    case "image":
      host?.dispatchEvent(new CustomEvent<PastedAttachments>(PASTE_ATTACHMENTS_EVENT, { detail: content }));
      break;
    case "empty":
      break;
  }
}

export function installPasteGuard(): void {
  window.addEventListener(
    "keydown",
    (e) => {
      if (!isPasteShortcut(e) || !isEditable(e.target)) return;
      e.preventDefault();
      void paste(e.target as HTMLElement, false);
    },
    { capture: true },
  );
  // The middle click pastes the primary selection on mouse release, unless the release is cancelled.
  window.addEventListener(
    "mouseup",
    (e) => {
      if (e.button !== 1 || !isEditable(e.target)) return;
      e.preventDefault();
      void paste(e.target as HTMLElement, true);
    },
    { capture: true },
  );
  // The native menu of text fields has « Paste », which goes through the same crashing path.
  window.addEventListener("contextmenu", (e) => {
    if (isEditable(e.target)) e.preventDefault();
  });
}
