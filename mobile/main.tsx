import { StrictMode } from "react";
import { createRoot } from "react-dom/client";
import "@/styles/index.css";
import "./mobile.css";
import { ErrorBoundary } from "@/components/shell/ErrorBoundary";
import { getLang, useLocale } from "@/i18n";
import { ipc, isTauri } from "@/lib/ipc";
import { MobileApp } from "./MobileApp";

const root = document.getElementById("root");
if (!root) throw new Error("#root element missing");

if (isTauri()) {
  window.addEventListener("error", (e) => void ipc.log("error", `Uncaught: ${e.message}\n${e.error?.stack ?? ""}`));
}
document.documentElement.lang = getLang();

/** Remounts when the language changes, like the desktop app. */
function LocalizedMobileApp() {
  const lang = useLocale((s) => s.lang);
  return <MobileApp key={lang} />;
}

createRoot(root).render(
  <StrictMode>
    <ErrorBoundary>
      <LocalizedMobileApp />
    </ErrorBoundary>
  </StrictMode>,
);
