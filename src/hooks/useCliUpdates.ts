import { useEffect } from "react";
import { t } from "@/i18n";
import { CLI_UPDATE_NOTIFICATION_TARGET, events, isTauri, notify } from "@/lib/ipc";
import { useCliUpdateStore } from "@/stores/cliUpdates";
import { useSettings } from "@/stores/settings";
import { toast } from "@/stores/toast";
import { useUi } from "@/stores/ui";

/**
 * Mount once (AppShell): listens to `cli-updates://available` (emitted once per agent and version by the backend's
 * periodic check) → toast, plus a native notification when the window is in the background.
 */
export function useCliUpdates(): void {
  useEffect(() => {
    if (!isTauri()) return;
    let disposed = false;
    const unlisten: (() => void)[] = [];
    const keep = (fn: () => void) => {
      if (disposed) fn();
      else unlisten.push(fn);
    };

    // No load here: it runs each CLI's `--version`; Paramètres → Agents & MCP loads the state when shown.
    events
      .onCliUpdateAvailable((info) => {
        useCliUpdateStore.getState().setInfo(info);
        const title = t("settings.cliUpdateAvailableTitle", { agent: info.label });
        const body = t("settings.cliUpdateAvailableBody", {
          from: info.installed ?? "?",
          to: info.latest ?? "?",
        });
        toast(
          {
            tone: "info",
            title,
            description: body,
            actionLabel: t("settings.cliUpdateSee"),
            onClick: () => useUi.getState().openSettings("agents"),
          },
          10_000,
        );
        if (useSettings.getState().settings?.notifications.enabled !== false && !document.hasFocus()) {
          void notify
            .ensurePermission()
            .then((ok) => {
              if (ok) notify.send(title, body, CLI_UPDATE_NOTIFICATION_TARGET);
            })
            .catch(() => undefined);
        }
      })
      .then(keep)
      .catch(() => undefined);

    return () => {
      disposed = true;
      for (const fn of unlisten) fn();
    };
  }, []);
}
