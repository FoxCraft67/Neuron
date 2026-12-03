import { useEffect, useState } from "react";
import { getVersion } from "@tauri-apps/api/app";
import { Download, Loader2, RefreshCw } from "lucide-react";
import { Button } from "@/components/ui/button";
import { Input } from "@/components/ui/input";
import { t } from "@/i18n";
import { ipcErrorMessage, remote } from "@/lib/ipc";
import { useDevices } from "@/stores/devices";
import { toast } from "@/stores/toast";
import { SettingSwitch } from "@/views/settings/SettingSwitch";
import { useMobileUpdate } from "../mobileUpdate";

/** This phone's name (shown on the computers) and whether it reaches them outside the local network. */
export function SettingsScreen() {
  const status = useDevices((s) => s.status);
  const updateInfo = useMobileUpdate((s) => s.info);
  const checkingUpdate = useMobileUpdate((s) => s.checking);
  const updateError = useMobileUpdate((s) => s.error);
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
            {updateInfo?.available && updateInfo.apkUrl && (
              <Button type="button" className="h-11" onClick={() => void useMobileUpdate.getState().download()}>
                <Download className="size-4" aria-hidden />
                <span>{t("mobile.updateDownload")}</span>
              </Button>
            )}
          </div>
        </div>
      </section>
    </div>
  );
}
