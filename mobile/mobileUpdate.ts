/**
 * Phone app update state: manual check in Settings, silent startup check (at most every 12 h), and the in-app
 * install (download by the app, then Android installs in place; the browser download stays as a fallback).
 */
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

/** `installing`: the APK is in Android's hands (silent install closes the app, or its "Update" dialog shows). */
export type InstallPhase = "idle" | "downloading" | "installing" | "needsPermission";

interface MobileUpdateState {
  info: MobileUpdateInfo | null;
  checking: boolean;
  error: string | null;
  phase: InstallPhase;
  /** Download progress, 0 → 1 (null when GitHub gives no size). */
  progress: number | null;
  check: (options?: { silent?: boolean }) => Promise<MobileUpdateInfo | null>;
  /** Downloads and installs the APK inside the app. */
  install: (url?: string) => Promise<void>;
  /** Opens Android's "Install unknown apps" switch; the install resumes when the user comes back with it on. */
  allowInstall: () => Promise<void>;
  /** Fallback: download in the browser (the APK is then opened by hand). */
  openInBrowser: (url?: string) => Promise<void>;
}

let activeVisibleHandler: (() => void) | null = null;

/** Waits for the app to come back to the foreground (once; replaces any previous waiter). */
function onNextVisible(run: () => void): void {
  if (activeVisibleHandler) {
    document.removeEventListener("visibilitychange", activeVisibleHandler);
    activeVisibleHandler = null;
  }
  const handler = () => {
    if (document.visibilityState !== "visible") return;
    document.removeEventListener("visibilitychange", handler);
    if (activeVisibleHandler === handler) activeVisibleHandler = null;
    run();
  };
  activeVisibleHandler = handler;
  document.addEventListener("visibilitychange", handler);
}

export const useMobileUpdate = create<MobileUpdateState>((set, get) => ({
  info: null,
  checking: false,
  error: null,
  phase: "idle",
  progress: null,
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
  install: async (url) => {
    const apkUrl = url ?? get().info?.apkUrl;
    if (!isTauri() || !apkUrl || get().phase === "downloading") return;
    set({ phase: "downloading", progress: 0, error: null });
    const unlisten = await updates
      .onMobileProgress(({ received, total }) => set({ progress: total ? Math.min(received / total, 1) : null }))
      .catch(() => undefined);
    try {
      const outcome = await updates.installMobile(apkUrl);
      set({ phase: outcome === "needsPermission" ? "needsPermission" : "installing" });
    } catch (err: unknown) {
      set({ phase: "idle", error: ipcErrorMessage(err) });
      toast({
        tone: "danger",
        title: t("mobile.updateInstallFailed"),
        description: ipcErrorMessage(err),
        actionLabel: t("mobile.updateInBrowser"),
        onClick: () => void get().openInBrowser(apkUrl),
      });
    } finally {
      unlisten?.();
    }
  },
  allowInstall: async () => {
    try {
      await updates.openInstallSettings();
    } catch (err: unknown) {
      set({ error: ipcErrorMessage(err) });
      return;
    }
    onNextVisible(() => {
      void updates
        .canInstallMobile()
        .then((allowed) => {
          if (allowed && get().phase === "needsPermission") void get().install();
        })
        .catch(() => undefined);
    });
  },
  openInBrowser: async (url) => {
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
            actionLabel: t("mobile.updateInstall"),
            onClick: () => void useMobileUpdate.getState().install(apkUrl),
          },
          10_000,
        );
      });
  }, []);
}
