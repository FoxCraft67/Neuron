import { StrictMode } from "react";
import { createRoot } from "react-dom/client";
import "@/styles/index.css";
import "./mobile.css";
import { ErrorBoundary } from "@/components/shell/ErrorBoundary";
import { getLang, useLocale } from "@/i18n";
import { ipc, isTauri } from "@/lib/ipc";
import { syncStatusAnimations } from "@/lib/animationClock";
import { applyCachedLook } from "@/stores/theme";
import { MobileApp } from "./MobileApp";

const root = document.getElementById("root");
if (!root) throw new Error("#root element missing");

if (isTauri()) {
  window.addEventListener("error", (e) => void ipc.log("error", `Uncaught: ${e.message}\n${e.error?.stack ?? ""}`));
  window.addEventListener(
    "unhandledrejection",
    (e) => void ipc.log("error", `Unhandled rejection: ${e.reason instanceof Error ? e.reason.stack ?? e.reason.message : String(e.reason)}`),
  );
}
document.documentElement.lang = getLang();
// The phone keeps its look on the device. Lighter glass there (refraction on floating panes only).
document.documentElement.classList.add("platform-phone");
applyCachedLook();

/** Remounts when the language changes, like the desktop app. */
function LocalizedMobileApp() {
  const lang = useLocale((s) => s.lang);
  return <MobileApp key={lang} />;
}

syncStatusAnimations();

createRoot(root).render(
  <StrictMode>
    <ErrorBoundary>
      <LocalizedMobileApp />
    </ErrorBoundary>
  </StrictMode>,
);
