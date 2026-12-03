/** Phone app update state: manual check in Settings, silent startup check (at most every 12 h), APK download. */
import { useEffect } from "react";
import { openUrl } from "@tauri-apps/plugin-opener";
import { create } from "zustand";
import type { MobileUpdateInfo } from "@/bindings/MobileUpdateInfo";
import { t } from "@/i18n";
import { ipcErrorMessage, isTauri, updates } from "@/lib/ipc";
import { toast } from "@/stores/toast";

const CHECK_INTERVAL_MS = 12 * 60 * 60 * 1000;
const LAST_CHECK_KEY = "neuron.mobile.update.lastCheck";
const NOTIFIED_VERSION_KEY = "neuron.mobile.update.notifiedVersion";

function readStorage(key: string): string | null {
  try {
    return window.localStorage.getItem(key);
  } catch {
    return null;
  }
}

function writeStorage(key: string, value: string): void {
  try {
    window.localStorage.setItem(key, value);
  } catch {
    // Storage unavailable (private webview / quota): ignore.
  }
}

interface MobileUpdateState {
  info: MobileUpdateInfo | null;
  checking: boolean;
  error: string | null;
  check: (options?: { silent?: boolean }) => Promise<MobileUpdateInfo | null>;
  download: (url?: string) => Promise<void>;
}

export const useMobileUpdate = create<MobileUpdateState>((set, get) => ({
  info: null,
  checking: false,
  error: null,
  check: async ({ silent = false } = {}) => {
    if (!isTauri() || get().checking) return null;
    set(silent ? { checking: true } : { checking: true, error: null });
    try {
      const info = await updates.checkUpdate();
      writeStorage(LAST_CHECK_KEY, String(Date.now()));
      set({ info, error: null });
      return info;
    } catch (err: unknown) {
      if (!silent) set({ error: ipcErrorMessage(err) });
      return null;
    } finally {
      set({ checking: false });
    }
  },
  download: async (url) => {
    const target = url ?? get().info?.apkUrl ?? get().info?.releaseUrl;
    if (!target) return;
    try {
      await openUrl(target);
    } catch (err: unknown) {
      toast({ tone: "danger", title: t("mobile.updateDownloadFailed"), description: ipcErrorMessage(err) });
    }
  },
}));

/** Startup check: at most once every 12 h, silent on errors, one toast per newly published version. */
export function useMobileUpdateCheck(): void {
  useEffect(() => {
    if (!isTauri()) return;
    const last = Number(readStorage(LAST_CHECK_KEY) ?? "0");
    if (Number.isFinite(last) && last > 0 && Date.now() - last < CHECK_INTERVAL_MS) return;

    void useMobileUpdate
      .getState()
      .check({ silent: true })
      .then((info) => {
        if (!info?.available || !info.latest || !info.apkUrl) return;
        if (readStorage(NOTIFIED_VERSION_KEY) === info.latest) return;
        writeStorage(NOTIFIED_VERSION_KEY, info.latest);
        const apkUrl = info.apkUrl;
        toast(
          {
            tone: "info",
            title: t("mobile.updateAvailable", { version: info.latest }),
            actionLabel: t("mobile.updateDownload"),
            onClick: () => void useMobileUpdate.getState().download(apkUrl),
          },
          10_000,
        );
      });
  }, []);
}
