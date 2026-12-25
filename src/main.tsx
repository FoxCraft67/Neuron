import { StrictMode } from "react";
import { createRoot } from "react-dom/client";
import "./styles/index.css";
import { LocalizedApp } from "./LocalizedApp";
import { ErrorBoundary } from "@/components/shell/ErrorBoundary";
import { syncStatusAnimations } from "@/lib/animationClock";
import { disableBrowserShortcuts } from "@/lib/browserKeys";
import { installPasteGuard } from "@/lib/pasteGuard";
import { getLang, setLang } from "@/i18n";
import { diagnostics, ipc, isTauri, quickWindow, windowLabel } from "@/lib/ipc";
import { IS_LINUX } from "@/lib/platform";
import { applyCachedLook, syncDesktopLook } from "@/stores/theme";

// Linux (WebKitGTK): lighter effects, see the end of styles/index.css.
if (IS_LINUX) document.documentElement.classList.add("platform-linux");
// Themes dress the main window only (the quick prompt keeps its own floating card).
const themed = windowLabel() === "main";
if (themed) applyCachedLook();

syncStatusAnimations();

const root = document.getElementById("root");
if (!root) throw new Error("#root element missing");

if (isTauri()) {
  disableBrowserShortcuts();
  // WebKitGTK versions where pasting with an empty clipboard crashes the app: the backend reads the clipboard.
  if (IS_LINUX) {
    void diagnostics
      .webview()
      .then((info) => {
        if (info.pasteGuard) installPasteGuard();
      })
      .catch(() => undefined);
  }
  // Errors outside React's render tree (event handlers, promises) end up in the backend log too.
  window.addEventListener("error", (e) => void ipc.log("error", `Uncaught: ${e.message}\n${e.error?.stack ?? ""}`));
  window.addEventListener("unhandledrejection", (e) => void ipc.log("error", `Unhandled rejection: ${String(e.reason)}`));
  void ipc.log("info", "frontend mounted");

  // The language setting is the source of truth (resolved by the backend at first launch: installer choice, else
  // the system's). The last one used is applied before this answer to avoid a flash.
  const syncLanguage = () =>
    void ipc
      .getAppSettings()
      .then((s) => {
        if (s.language) setLang(s.language);
        if (themed) void syncDesktopLook(s.appearance);
      })
      .catch(() => undefined);
  syncLanguage();
  // The quick prompt window lives as long as the app: pick up a language change each time it opens.
  if (windowLabel() === "quick") void quickWindow.onOpened(syncLanguage);
}
document.documentElement.lang = getLang();

createRoot(root).render(
  <StrictMode>
    <ErrorBoundary>
      <LocalizedApp />
    </ErrorBoundary>
  </StrictMode>,
);
