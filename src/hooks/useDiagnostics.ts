import { useEffect, useState } from "react";
import type { WebviewInfo } from "@/bindings/WebviewInfo";
import { formatRelative } from "@/lib/format";
import { diagnostics, isTauri } from "@/lib/ipc";
import { t } from "@/i18n";
import { toast } from "@/stores/toast";
import { useUi } from "@/stores/ui";

let webviewInfo: Promise<WebviewInfo | null> | null = null;

/** The webview engine (asked once per window). */
function loadWebviewInfo(): Promise<WebviewInfo | null> {
  webviewInfo ??= isTauri() ? diagnostics.webview().catch(() => null) : Promise.resolve(null);
  return webviewInfo;
}

/** The webview engine and its known bugs (null until known, or outside Tauri). */
export function useWebviewInfo(): WebviewInfo | null {
  const [info, setInfo] = useState<WebviewInfo | null>(null);
  useEffect(() => {
    let alive = true;
    void loadWebviewInfo().then((value) => {
      if (alive) setInfo(value);
    });
    return () => {
      alive = false;
    };
  }, []);
  return info;
}

/** The crash warning is shown once per WebKitGTK version (then stays in Settings → Updates). */
const WARNED_KEY = "neuron.webkitBugWarned";
/** Checked strictly once per main-window startup (StrictMode would consume the crash marker twice). */
let checked = false;

/**
 * Mount once (AppShell): reports that the previous run did not quit normally, and warns about a WebKitGTK version
 * that crashes when pasting with an empty clipboard.
 */
export function useStartupDiagnostics(): void {
  useEffect(() => {
    if (!isTauri() || checked) return;
    checked = true;
    const openUpdates = () => useUi.getState().openSettings("updates");
    void Promise.all([diagnostics.takeCrash().catch(() => null), loadWebviewInfo()]).then(([crash, webview]) => {
      const bug = webview?.pasteCrash ? webview.version : null;
      if (crash) {
        toast(
          {
            tone: "warn",
            title: t("settings.crashToastTitle"),
            description: bug
              ? t("settings.crashToastWebkit", { version: bug })
              : t("settings.crashToastBody", { time: formatRelative(crash.startedAt, Date.now()) }),
            onClick: bug ? openUpdates : undefined,
          },
          15_000,
        );
        return;
      }
      if (bug && localStorage.getItem(WARNED_KEY) !== bug) {
        localStorage.setItem(WARNED_KEY, bug);
        toast(
          {
            tone: "warn",
            title: t("settings.webkitBugTitle", { version: bug }),
            description: t("settings.webkitBugToast"),
            onClick: openUpdates,
          },
          15_000,
        );
      }
    });
  }, []);
}
