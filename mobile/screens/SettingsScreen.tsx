import { useEffect, useState } from "react";
import { getVersion } from "@tauri-apps/api/app";
import { Download, ExternalLink, Loader2, RefreshCw, ShieldCheck } from "lucide-react";
import { Button } from "@/components/ui/button";
import { Input } from "@/components/ui/input";
import { t } from "@/i18n";
import { ipcErrorMessage, remote } from "@/lib/ipc";
import { useDevices } from "@/stores/devices";
import { toast } from "@/stores/toast";
import { SettingSwitch } from "@/views/settings/SettingSwitch";
import { ThemePicker } from "@/components/theme/ThemePicker";
import { applyTheme, useTheme } from "@/stores/theme";
import { useMobileUpdate } from "../mobileUpdate";

/** This phone's name (shown on the computers) and whether it reaches them outside the local network. */
export function SettingsScreen() {
  const status = useDevices((s) => s.status);
  const updateInfo = useMobileUpdate((s) => s.info);
  const checkingUpdate = useMobileUpdate((s) => s.checking);
  const updateError = useMobileUpdate((s) => s.error);
  const phase = useMobileUpdate((s) => s.phase);
  const progress = useMobileUpdate((s) => s.progress);
  const theme = useTheme((s) => s.theme);
  const [name, setName] = useState("");
  const [version, setVersion] = useState("");

  useEffect(() => {
    if (status) setName(status.settings.deviceName);
  }, [status]);

  useEffect(() => {
    void getVersion()
      .then(setVersion)
      .catch(() => undefined);
  }, []);

  const apply = async (run: () => Promise<unknown>) => {
    try {
      await run();
      await useDevices.getState().load();
    } catch (err) {
      toast({ tone: "danger", title: ipcErrorMessage(err) });
    }
  };

  return (
    <div className="flex flex-col gap-6 p-4">
      <form
        className="flex flex-col gap-2"
        onSubmit={(e) => {
          e.preventDefault();
          void apply(() => remote.setDeviceName(name));
        }}
      >
        <label htmlFor="device-name" className="text-sm">
          {t("mobile.deviceName")}
        </label>
        <div className="flex gap-2">
          <Input id="device-name" value={name} onChange={(e) => setName(e.target.value)} className="h-11" />
          <Button type="submit" variant="outline" className="h-11" disabled={!name.trim()}>
            {t("mobile.save")}
          </Button>
        </div>
        <p className="text-xs text-muted-foreground">{t("mobile.deviceNameHint")}</p>
      </form>

      <div className="flex items-start justify-between gap-4">
        <div className="flex flex-col gap-1">
          <span className="text-sm">{t("mobile.internet")}</span>
          <span id="internet-desc" className="text-xs text-muted-foreground">
            {t("mobile.internetHint")}
          </span>
        </div>
        <SettingSwitch
          checked={status?.settings.internet ?? false}
          onCheckedChange={(enabled) => void apply(() => remote.setInternet(enabled))}
          aria-label={t("mobile.internet")}
          aria-describedby="internet-desc"
          className="mt-1"
        />
      </div>

      <p className="text-xs text-muted-foreground">{t("mobile.notificationsHint")}</p>

      <section className="flex flex-col gap-3">
        <h2 className="text-xs font-medium text-muted-foreground uppercase">{t("mobile.appearance")}</h2>
        <ThemePicker value={theme} onChange={(next) => applyTheme(next)} touch />
      </section>

      <section className="flex flex-col gap-3">
        <h2 className="text-xs font-medium text-muted-foreground uppercase">{t("mobile.updates")}</h2>
        <div className="flex flex-col gap-3 rounded-xl border border-border bg-card p-3">
          {(updateInfo?.current || version) && (
            <p className="text-xs text-muted-foreground">
              {t("mobile.version", { version: updateInfo?.current || version })}
            </p>
          )}
          {updateInfo && (
            <p className={updateInfo.available ? "text-sm font-medium text-foreground" : "text-sm text-muted-foreground"}>
              {updateInfo.available && updateInfo.latest
                ? t("mobile.updateAvailable", { version: updateInfo.latest })
                : t("mobile.updateUpToDate")}
            </p>
          )}
          {phase === "downloading" && (
            <div className="flex flex-col gap-1.5" aria-live="polite">
              <div
                role="progressbar"
                aria-label={t("mobile.updateDownloading")}
                aria-valuemin={0}
                aria-valuemax={100}
                aria-valuenow={progress === null ? undefined : Math.round(progress * 100)}
                className="h-1.5 overflow-hidden rounded-full bg-muted"
              >
                <div
                  className="h-full origin-left rounded-full bg-primary transition-transform duration-150"
                  style={{ transform: `scaleX(${progress ?? 0})` }}
                />
              </div>
              <p className="text-xs text-muted-foreground tabular-nums">
                {progress === null
                  ? t("mobile.updateDownloading")
                  : t("mobile.updateDownloadingPct", { pct: Math.round(progress * 100) })}
              </p>
            </div>
          )}
          {phase === "installing" && (
            <p className="text-xs text-muted-foreground" aria-live="polite">
              {t("mobile.updateInstalling")}
            </p>
          )}
          {phase === "needsPermission" && (
            <div className="flex flex-col gap-2 rounded-lg border border-border p-3">
              <p className="text-sm">{t("mobile.updatePermissionTitle")}</p>
              <p className="text-xs text-muted-foreground">{t("mobile.updatePermissionHint")}</p>
              <Button
                type="button"
                className="h-11 self-start"
                onClick={() => void useMobileUpdate.getState().allowInstall()}
              >
                <ShieldCheck className="size-4" aria-hidden />
                <span>{t("mobile.updatePermissionAllow")}</span>
              </Button>
            </div>
          )}
          {updateError && (
            <p role="alert" className="text-xs text-destructive">
              {updateError}
            </p>
          )}
          <div className="flex flex-wrap gap-2">
            <Button
              type="button"
              variant="outline"
              className="h-11"
              disabled={checkingUpdate}
              onClick={() => void useMobileUpdate.getState().check()}
            >
              {checkingUpdate ? (
                <Loader2 className="size-4 animate-spin" aria-hidden />
              ) : (
                <RefreshCw className="size-4" aria-hidden />
              )}
              <span>{t("mobile.updateCheck")}</span>
            </Button>
            {updateInfo?.available && updateInfo.apkUrl && phase !== "needsPermission" && (
              <Button
                type="button"
                className="h-11"
                disabled={phase === "downloading"}
                onClick={() => void useMobileUpdate.getState().install()}
              >
                {phase === "downloading" ? (
                  <Loader2 className="size-4 animate-spin" aria-hidden />
                ) : (
                  <Download className="size-4" aria-hidden />
                )}
                <span>{phase === "installing" ? t("mobile.updateRetry") : t("mobile.updateInstall")}</span>
              </Button>
            )}
            {updateInfo?.available && updateInfo.apkUrl && (updateError || phase === "installing") && (
              <Button
                type="button"
                variant="ghost"
                className="h-11"
                onClick={() => void useMobileUpdate.getState().openInBrowser()}
              >
                <ExternalLink className="size-4" aria-hidden />
                <span>{t("mobile.updateInBrowser")}</span>
              </Button>
            )}
          </div>
        </div>
      </section>
    </div>
  );
}
