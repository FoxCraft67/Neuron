import { useCallback } from "react";
import type { AppSettings } from "@/bindings/AppSettings";
import { ipcErrorMessage } from "@/lib/ipc";
import { useSettings } from "@/stores/settings";
import { toast } from "@/stores/toast";
import { t } from "@/i18n";

/*
 * Optimistic, serialized saves shared by every settings section.
 * - Each patch applies on top of the newest local value (including still-pending patches) and is shown at once.
 * - Saves run one after another, so the backend always receives them in click order.
 * - `save()` writes the stored value into the store; while newer patches are still queued, the newest
 *   optimistic value is re-applied so the UI never flickers back.
 * - When the queue drains after a failure, the store falls back to the last value the backend accepted.
 */
let queue: Promise<unknown> = Promise.resolve();
let queuedUpdates: ((s: AppSettings) => AppSettings)[] = [];
let confirmed: AppSettings | null = null;

export type SettingsPatch = (update: (s: AppSettings) => AppSettings) => Promise<boolean>;

function recomputeOptimistic(base: AppSettings): AppSettings {
  return queuedUpdates.reduce((acc, fn) => fn(acc), base);
}

export function useSettingsPatch(): SettingsPatch {
  return useCallback((update) => {
    const current = useSettings.getState().settings;
    if (!current) return Promise.resolve(false);

    if (queuedUpdates.length === 0) confirmed = current;
    queuedUpdates.push(update);
    useSettings.setState({ settings: update(current) });

    const run = queue.then(async (): Promise<boolean> => {
      const base = confirmed ?? useSettings.getState().settings;
      let ok = false;
      if (base) {
        const candidate = update(base);
        try {
          confirmed = await useSettings.getState().save(candidate);
          ok = true;
        } catch (err: unknown) {
          toast({
            tone: "danger",
            title: t("settings.saveFailed"),
            description: ipcErrorMessage(err),
          });
        }
      }
      const idx = queuedUpdates.indexOf(update);
      if (idx >= 0) queuedUpdates.splice(idx, 1);
      if (confirmed) {
        useSettings.setState({ settings: recomputeOptimistic(confirmed) });
      }
      return ok;
    });

    queue = run;
    return run;
  }, []);
}
