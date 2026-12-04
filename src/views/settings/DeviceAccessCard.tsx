import { useEffect, useRef, useState, type KeyboardEvent } from "react";
import { ChevronDown, MonitorSmartphone } from "lucide-react";
import {
  Card,
  CardContent,
  CardHeader,
  CardTitle,
} from "@/components/ui/card";
import { Input } from "@/components/ui/input";
import { Label } from "@/components/ui/label";
import { Separator } from "@/components/ui/separator";
import { t } from "@/i18n";
import { ipcErrorMessage, isTauri } from "@/lib/ipc";
import { IS_LINUX } from "@/lib/platform";
import { cn } from "cn";
import { useDevices } from "@/stores/devices";
import { toast } from "@/stores/toast";
import { SettingRow } from "./SettingRow";
import { SettingSwitch } from "./SettingSwitch";

/** Block 1: identity & network reachability of this computer. */
export function DeviceAccessCard() {
  const status = useDevices((s) => s.status);
  const tauri = isTauri();
  const enabled = status?.settings.enabled ?? false;
  const internet = status?.settings.internet ?? false;
  const savedName = status?.settings.deviceName ?? "";
  const nodeId = status?.nodeId ?? null;
  const port = status?.port ?? null;

  const [nameDraft, setNameDraft] = useState(savedName);
  const [savingInternet, setSavingInternet] = useState(false);
  const [savingName, setSavingName] = useState(false);
  const [detailsOpen, setDetailsOpen] = useState(false);
  const skipBlurRef = useRef(false);

  useEffect(() => {
    setNameDraft(savedName);
  }, [savedName]);

  const handleToggleInternet = async (next: boolean) => {
    if (!tauri || savingInternet) return;
    setSavingInternet(true);
    try {
      await useDevices.getState().setInternet(next);
    } catch (err: unknown) {
      toast({
        tone: "danger",
        title: t("settings.devicesUpdateFailed"),
        description: ipcErrorMessage(err),
      });
    } finally {
      setSavingInternet(false);
    }
  };

  const commitName = async () => {
    if (skipBlurRef.current) {
      skipBlurRef.current = false;
      return;
    }
    if (!tauri || savingName) return;
    const trimmed = nameDraft.trim();
    if (!trimmed) {
      setNameDraft(savedName);
      return;
    }
    if (trimmed === savedName) {
      if (nameDraft !== savedName) setNameDraft(savedName);
      return;
    }
    setSavingName(true);
    try {
      await useDevices.getState().setDeviceName(trimmed);
    } catch (err: unknown) {
      setNameDraft(savedName);
      toast({
        tone: "danger",
        title: t("settings.devicesUpdateFailed"),
        description: ipcErrorMessage(err),
      });
    } finally {
      setSavingName(false);
    }
  };

  const handleNameKeyDown = (e: KeyboardEvent<HTMLInputElement>) => {
    if (e.key === "Enter") {
      e.currentTarget.blur();
    } else if (e.key === "Escape") {
      skipBlurRef.current = true;
      setNameDraft(savedName);
      e.currentTarget.blur();
    }
  };

  const hasNetworkDetails = nodeId !== null || (enabled && port !== null);

  return (
    <Card size="sm" className="min-w-0">
      <CardHeader>
        <CardTitle className="flex items-center gap-2">
          <MonitorSmartphone className="size-4 shrink-0 text-muted-foreground" aria-hidden />
          <span>{t("settings.devicesThisDeviceTitle")}</span>
        </CardTitle>
      </CardHeader>

      <CardContent className="flex min-w-0 flex-col gap-4">
        <div className="flex min-w-0 flex-col gap-2 sm:flex-row sm:items-center sm:justify-between sm:gap-4">
          <div className="flex min-w-0 flex-col gap-0.5">
            <Label htmlFor="devices-device-name" className="leading-snug text-foreground">
              {t("settings.devicesNameLabel")}
            </Label>
            <p className="text-xs text-muted-foreground">
              {t("settings.devicesNameDescription")}
            </p>
          </div>
          <Input
            id="devices-device-name"
            value={nameDraft}
            disabled={!tauri || savingName}
            title={!tauri ? t("settings.inAppOnly") : undefined}
            placeholder={t("settings.devicesNamePlaceholder")}
            onChange={(e) => setNameDraft(e.target.value)}
            onBlur={() => void commitName()}
            onKeyDown={handleNameKeyDown}
            className="sm:w-56 sm:shrink-0"
          />
        </div>

        <Separator />

        <SettingRow
          id="devices-allow-internet"
          label={t("settings.devicesAllowInternet")}
          description={t("settings.devicesAllowInternetDescription")}
          disabled={!tauri}
          control={
            <SettingSwitch
              id="devices-allow-internet"
              checked={internet}
              disabled={!tauri || savingInternet}
              onCheckedChange={(checked) => void handleToggleInternet(checked)}
              aria-describedby="devices-allow-internet-desc"
            />
          }
        />

        {hasNetworkDetails && (
          <>
            <Separator />
            <div className="flex min-w-0 flex-col gap-2">
              <button
                type="button"
                aria-expanded={detailsOpen}
                onClick={() => setDetailsOpen((o) => !o)}
                className="flex w-fit cursor-pointer items-center gap-1.5 rounded-md py-0.5 text-xs font-medium text-muted-foreground transition-colors duration-150 outline-none hover:text-foreground focus-visible:ring-2 focus-visible:ring-ring/50"
              >
                <ChevronDown
                  className={cn(
                    "size-3.5 shrink-0 transition-transform duration-150",
                    !detailsOpen && "-rotate-90",
                  )}
                  aria-hidden
                />
                <span>{t("settings.devicesNetworkDetails")}</span>
              </button>

              {detailsOpen && (
                <div className="flex min-w-0 flex-col gap-2.5 rounded-lg border bg-muted/20 p-3">
                  {nodeId && (
                    <div className="flex min-w-0 items-center justify-between gap-4">
                      <span className="text-xs text-muted-foreground">
                        {t("settings.devicesIdLabel")}
                      </span>
                      <span
                        className="select-all font-mono text-xs text-muted-foreground"
                        title={nodeId}
                      >
                        {nodeId.slice(0, 8)}
                      </span>
                    </div>
                  )}

                  {enabled && port !== null && (
                    <div className="flex min-w-0 items-center justify-between gap-4">
                      <div className="flex min-w-0 flex-col gap-0.5">
                        <span className="text-xs text-muted-foreground">
                          {t("settings.devicesPortLabel")}
                        </span>
                        {IS_LINUX && (
                          <span className="text-xs text-muted-foreground/80">
                            {t("settings.devicesPortHint", { port })}
                          </span>
                        )}
                      </div>
                      <span className="select-all font-mono text-xs tabular-nums text-muted-foreground">
                        {port}
                      </span>
                    </div>
                  )}
                </div>
              )}
            </div>
          </>
        )}
      </CardContent>
    </Card>
  );
}
