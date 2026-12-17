import { useCallback, useEffect, useRef, useState } from "react";
import { AlertTriangle, Check, Copy, KeyRound, Loader2, ShieldCheck } from "lucide-react";
import type { AccessLevel } from "@/bindings/AccessLevel";
import type { PairingCode } from "@/bindings/PairingCode";
import type { RemoteClient } from "@/bindings/RemoteClient";
import type { WorkspaceScope } from "@/bindings/WorkspaceScope";
import { Badge } from "@/components/ui/badge";
import { Button } from "@/components/ui/button";
import {
  Card,
  CardContent,
  CardHeader,
  CardTitle,
} from "@/components/ui/card";
import { Label } from "@/components/ui/label";
import {
  Select,
  SelectContent,
  SelectItem,
  SelectTrigger,
  SelectValue,
} from "@/components/ui/select";
import { Separator } from "@/components/ui/separator";
import { t } from "@/i18n";
import { ipcErrorMessage, isTauri } from "@/lib/ipc";
import { useDevices } from "@/stores/devices";
import { toast } from "@/stores/toast";
import {
  ACCESS_LEVELS,
  DeviceClientsCard,
  LEVEL_LABEL,
  isAccessLevel,
} from "./DeviceClientsCard";
import { PairingCountdown } from "./PairingCountdown";
import { SettingRow } from "./SettingRow";
import { SettingSwitch } from "./SettingSwitch";

const EMPTY_CLIENTS: readonly RemoteClient[] = [];

function formatPairingCode(code: string): string {
  const digits = code.replace(/\D/g, "");
  if (digits.length === 6) return `${digits.slice(0, 3)} ${digits.slice(3)}`;
  return code;
}

function isWorkspaceScope(value: string): value is WorkspaceScope {
  return value === "project_only" || value === "full";
}

/** Block 3: share this device (master toggle, level-scoped pairing QR/code, authorized clients, remote tools & shell). */
export function DevicePairingCard() {
  const status = useDevices((s) => s.status);
  const devices = useDevices((s) => s.devices);
  const tauri = isTauri();

  const enabled = status?.settings.enabled ?? false;
  const internet = status?.settings.internet ?? false;
  const allowRemoteTools = status?.settings.allowRemoteTools ?? false;
  const remoteToolsScope: WorkspaceScope = status?.settings.remoteToolsScope ?? "project_only";
  const allowRemoteShell = status?.settings.allowRemoteShell ?? false;
  const pairing = status?.pairing ?? null;
  const invite = status?.invite ?? null;
  const inviteQrSvg = status?.inviteQrSvg ?? null;
  const clients = devices?.clients ?? EMPTY_CLIENTS;

  const [savingEnabled, setSavingEnabled] = useState(false);
  const [savingTools, setSavingTools] = useState(false);
  const [pairLevel, setPairLevel] = useState<AccessLevel>("chat");
  const [starting, setStarting] = useState(false);
  const [cancelling, setCancelling] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [expiredAt, setExpiredAt] = useState<number | null>(null);
  const [copied, setCopied] = useState(false);

  const prevPairingRef = useRef<PairingCode | null>(null);
  const clientsBeforePairingRef = useRef<Map<string, number | null> | null>(null);
  const copyTimerRef = useRef<number | null>(null);

  useEffect(() => {
    return () => {
      if (copyTimerRef.current !== null) window.clearTimeout(copyTimerRef.current);
    };
  }, []);

  useEffect(() => {
    const prevPairing = prevPairingRef.current;

    if (prevPairing === null && pairing !== null) {
      clientsBeforePairingRef.current = new Map(clients.map((c) => [c.nodeId, c.lastSeen]));
    } else if (prevPairing !== null && pairing === null && clientsBeforePairingRef.current !== null) {
      const before = clientsBeforePairingRef.current;
      clientsBeforePairingRef.current = null;
      for (const client of clients) {
        const hadClient = before.has(client.nodeId);
        const prevSeen = before.get(client.nodeId) ?? null;
        if (!hadClient || (client.lastSeen !== null && (prevSeen === null || client.lastSeen > prevSeen))) {
          toast({
            tone: "ok",
            title: t("settings.devicesPairedClient", { name: client.name }),
          });
        }
      }
    }

    prevPairingRef.current = pairing;
  }, [pairing, clients]);

  const activePairing =
    pairing !== null && pairing.expiresAt !== expiredAt && pairing.expiresAt > Date.now()
      ? pairing
      : null;

  const handleToggleEnabled = async (next: boolean) => {
    if (!tauri || savingEnabled) return;
    setSavingEnabled(true);
    try {
      await useDevices.getState().setEnabled(next);
    } catch (err: unknown) {
      toast({
        tone: "danger",
        title: t("settings.devicesUpdateFailed"),
        description: ipcErrorMessage(err),
      });
    } finally {
      setSavingEnabled(false);
    }
  };

  const handleUpdateTools = async (
    nextEnabled: boolean,
    nextScope: WorkspaceScope,
    nextAllowShell: boolean,
  ) => {
    if (!tauri || savingTools) return;
    setSavingTools(true);
    try {
      await useDevices.getState().setTools(nextEnabled, nextScope, nextAllowShell);
    } catch (err: unknown) {
      toast({
        tone: "danger",
        title: t("settings.devicesUpdateFailed"),
        description: ipcErrorMessage(err),
      });
    } finally {
      setSavingTools(false);
    }
  };

  const handleStart = async () => {
    if (!tauri || starting) return;
    setError(null);
    setExpiredAt(null);
    setStarting(true);
    try {
      await useDevices.getState().startPairing(pairLevel);
    } catch (err: unknown) {
      setError(ipcErrorMessage(err));
    } finally {
      setStarting(false);
    }
  };

  const handleCancel = async () => {
    if (!tauri || cancelling) return;
    setError(null);
    setCancelling(true);
    clientsBeforePairingRef.current = null;
    try {
      await useDevices.getState().cancelPairing();
    } catch (err: unknown) {
      toast({
        tone: "danger",
        title: t("settings.devicesPairCancelFailed"),
        description: ipcErrorMessage(err),
      });
    } finally {
      setCancelling(false);
    }
  };

  const handleCopyInvite = async () => {
    if (invite === null) return;
    try {
      await navigator.clipboard.writeText(invite);
      setCopied(true);
      if (copyTimerRef.current !== null) window.clearTimeout(copyTimerRef.current);
      copyTimerRef.current = window.setTimeout(() => {
        copyTimerRef.current = null;
        setCopied(false);
      }, 1500);
    } catch {
      setCopied(false);
    }
  };

  const handleExpired = useCallback(() => {
    if (pairing) setExpiredAt(pairing.expiresAt);
    void useDevices
      .getState()
      .load()
      .catch(() => undefined);
  }, [pairing]);

  return (
    <Card size="sm" className="min-w-0">
      <CardHeader>
        <CardTitle className="flex items-center gap-2">
          <ShieldCheck className="size-4 shrink-0 text-muted-foreground" aria-hidden />
          <span>{t("settings.devicesAccessTitle")}</span>
        </CardTitle>
      </CardHeader>

      <CardContent className="flex min-w-0 flex-col gap-4">
        <SettingRow
          id="devices-allow-control"
          label={t("settings.devicesAllowControl")}
          description={t(
            internet
              ? "settings.devicesAllowControlInternetDesc"
              : "settings.devicesAllowControlLocalDesc",
          )}
          disabled={!tauri}
          control={
            <SettingSwitch
              id="devices-allow-control"
              checked={enabled}
              disabled={!tauri || savingEnabled}
              onCheckedChange={(checked) => void handleToggleEnabled(checked)}
              aria-describedby="devices-allow-control-desc"
            />
          }
        />

        {enabled && (
          <>
            <Separator />

            {/* Pairing sub-section */}
            <div className="flex min-w-0 flex-col gap-3">
              <div className="flex min-w-0 flex-col gap-0.5">
                <div className="flex items-center gap-1.5 text-sm font-medium text-foreground">
                  <KeyRound className="size-3.5 shrink-0 text-muted-foreground" aria-hidden />
                  <span>{t("settings.devicesPairTitle")}</span>
                </div>
                <p className="text-xs text-muted-foreground">
                  {t("settings.devicesPairDescription")}
                </p>
              </div>

              {activePairing === null ? (
                <div className="flex flex-col gap-2">
                  <div className="flex flex-wrap items-center gap-2.5">
                    <div className="flex items-center gap-2">
                      <Label
                        htmlFor="devices-pair-level"
                        className="text-xs font-medium text-muted-foreground"
                      >
                        {t("settings.devicesPairLevelLabel")}
                      </Label>
                      <Select
                        value={pairLevel}
                        disabled={!tauri || starting}
                        onValueChange={(value) => {
                          if (isAccessLevel(value)) setPairLevel(value);
                        }}
                      >
                        <SelectTrigger id="devices-pair-level" size="sm" className="min-w-32">
                          <SelectValue>{t(LEVEL_LABEL[pairLevel])}</SelectValue>
                        </SelectTrigger>
                        <SelectContent align="start" className="w-64">
                          {ACCESS_LEVELS.map((option) => (
                            <SelectItem key={option.value} value={option.value} className="py-1.5">
                              <div className="flex flex-col text-left">
                                <span className="font-medium">{t(option.label)}</span>
                                <span className="text-xs text-muted-foreground">
                                  {t(option.description)}
                                </span>
                              </div>
                            </SelectItem>
                          ))}
                        </SelectContent>
                      </Select>
                    </div>

                    <Button
                      type="button"
                      size="sm"
                      disabled={!tauri || starting}
                      title={!tauri ? t("settings.inAppOnly") : undefined}
                      onClick={() => void handleStart()}
                    >
                      {starting && <Loader2 className="size-3.5 animate-spin" aria-hidden />}
                      <span>{t("settings.devicesPairAction")}</span>
                    </Button>
                  </div>
                  {error !== null && (
                    <p role="alert" className="text-xs text-destructive">
                      {error}
                    </p>
                  )}
                </div>
              ) : (
                <div className="flex min-w-0 flex-col gap-3 rounded-lg border bg-muted/30 p-4">
                  <div className="flex flex-wrap items-center justify-between gap-2">
                    <div className="flex flex-wrap items-center gap-2">
                      <Badge variant="outline" className="text-xs font-medium">
                        {t("settings.devicesPairGrantedLevel", {
                          level: t(LEVEL_LABEL[activePairing.level]),
                        })}
                      </Badge>
                      <PairingCountdown
                        expiresAt={activePairing.expiresAt}
                        onExpired={handleExpired}
                      />
                    </div>
                    <Button
                      type="button"
                      variant="outline"
                      size="sm"
                      disabled={cancelling}
                      onClick={() => void handleCancel()}
                    >
                      {cancelling && <Loader2 className="size-3.5 animate-spin" aria-hidden />}
                      <span>{t("common.cancel")}</span>
                    </Button>
                  </div>

                  <div className="grid min-w-0 gap-4 sm:grid-cols-2">
                    {/* Left column: Phone / QR code */}
                    {inviteQrSvg !== null && (
                      <div className="flex min-w-0 flex-col items-center gap-2 rounded-md border bg-background/60 p-3 text-center">
                        <span className="text-xs font-medium text-foreground">
                          {t("settings.devicesPairPhoneCol")}
                        </span>
                        <img
                          src={`data:image/svg+xml;charset=utf-8,${encodeURIComponent(inviteQrSvg)}`}
                          alt={t("settings.devicesInviteQrAlt")}
                          width={164}
                          height={164}
                          className="size-[164px] shrink-0 rounded-md border bg-white p-1"
                        />
                        <p className="text-xs text-muted-foreground">
                          {t("settings.devicesPhoneQrLabel")}
                        </p>
                      </div>
                    )}

                    {/* Right column: Another PC / 6-digit code + invite link */}
                    <div
                      className={`flex min-w-0 flex-col justify-between gap-3 rounded-md border bg-background/60 p-3 ${inviteQrSvg === null ? "sm:col-span-2" : ""}`}
                    >
                      <span className="text-center text-xs font-medium text-foreground">
                        {t("settings.devicesPairDesktopCol")}
                      </span>
                      <div className="flex min-w-0 flex-1 flex-col items-center justify-center gap-1.5 text-center">
                        <span
                          className="select-all py-2 pl-[0.25em] font-mono text-2xl font-semibold tracking-[0.25em] tabular-nums text-foreground"
                          aria-live="polite"
                        >
                          {formatPairingCode(activePairing.code)}
                        </span>
                        <p className="text-xs text-muted-foreground">
                          {t("settings.devicesPairInstructions")}
                        </p>
                      </div>

                      {invite !== null && (
                        <div className="flex min-w-0 flex-col gap-1.5 border-t pt-2.5">
                          <span className="text-xs font-medium text-foreground">
                            {t("settings.devicesInviteLabel")}
                          </span>
                          <div className="flex min-w-0 items-center gap-2">
                            <code className="min-w-0 flex-1 truncate rounded-md border bg-background px-2 py-1.5 font-mono text-[11px] text-muted-foreground select-all">
                              {invite}
                            </code>
                            <Button
                              type="button"
                              variant="outline"
                              size="sm"
                              onClick={() => void handleCopyInvite()}
                            >
                              {copied ? (
                                <Check className="size-3.5" aria-hidden />
                              ) : (
                                <Copy className="size-3.5" aria-hidden />
                              )}
                              <span>{copied ? t("common.copied") : t("common.copy")}</span>
                            </Button>
                          </div>
                          <p className="text-xs text-muted-foreground">
                            {t("settings.devicesInviteHint")}
                          </p>
                        </div>
                      )}
                    </div>
                  </div>
                </div>
              )}
            </div>

            <Separator />

            {/* Authorized clients right below */}
            <DeviceClientsCard />

            <Separator />

            {/* Remote tools nested inside sharing */}
            <div className="flex min-w-0 flex-col gap-3">
              <SettingRow
                id="devices-allow-tools"
                label={t("settings.devicesAllowTools")}
                description={t("settings.devicesAllowToolsDescription")}
                disabled={!tauri}
                control={
                  <SettingSwitch
                    id="devices-allow-tools"
                    checked={allowRemoteTools}
                    disabled={!tauri || savingTools}
                    onCheckedChange={(checked) =>
                      void handleUpdateTools(checked, remoteToolsScope, allowRemoteShell)
                    }
                    aria-describedby="devices-allow-tools-desc"
                  />
                }
              />

              {allowRemoteTools && (
                <div className="flex min-w-0 flex-col gap-3 rounded-lg border bg-muted/20 p-3">
                  <div className="flex min-w-0 flex-wrap items-center justify-between gap-3">
                    <Label
                      htmlFor="devices-tools-scope"
                      className="text-xs font-medium text-foreground"
                    >
                      {t("settings.devicesToolsScopeLabel")}
                    </Label>
                    <Select
                      value={remoteToolsScope}
                      disabled={!tauri || savingTools}
                      onValueChange={(value) => {
                        if (isWorkspaceScope(value) && value !== remoteToolsScope) {
                          void handleUpdateTools(allowRemoteTools, value, allowRemoteShell);
                        }
                      }}
                    >
                      <SelectTrigger id="devices-tools-scope" size="sm" className="min-w-48">
                        <SelectValue>
                          {t(
                            remoteToolsScope === "full"
                              ? "settings.devicesToolsScopeFull"
                              : "settings.devicesToolsScopeProjects",
                          )}
                        </SelectValue>
                      </SelectTrigger>
                      <SelectContent align="end" className="w-64">
                        <SelectItem value="project_only" className="py-1.5">
                          <div className="flex flex-col text-left">
                            <span className="font-medium">
                              {t("settings.devicesToolsScopeProjects")}
                            </span>
                            <span className="text-xs text-muted-foreground">
                              {t("settings.devicesToolsScopeProjectsDesc")}
                            </span>
                          </div>
                        </SelectItem>
                        <SelectItem value="full" className="py-1.5">
                          <div className="flex flex-col text-left">
                            <span className="font-medium">
                              {t("settings.devicesToolsScopeFull")}
                            </span>
                            <span className="text-xs text-muted-foreground">
                              {t("settings.devicesToolsScopeFullDesc")}
                            </span>
                          </div>
                        </SelectItem>
                      </SelectContent>
                    </Select>
                  </div>

                  <Separator />

                  <SettingRow
                    id="devices-allow-shell"
                    label={t("settings.devicesAllowShell")}
                    description={t("settings.devicesAllowShellDescription")}
                    disabled={!tauri}
                    control={
                      <SettingSwitch
                        id="devices-allow-shell"
                        checked={allowRemoteShell}
                        disabled={!tauri || savingTools}
                        onCheckedChange={(checked) =>
                          void handleUpdateTools(allowRemoteTools, remoteToolsScope, checked)
                        }
                        aria-describedby="devices-allow-shell-desc"
                      />
                    }
                  />

                  {allowRemoteShell && (
                    <div className="flex items-start gap-2 rounded-md border border-status-warn/30 bg-status-warn/10 px-2.5 py-2 text-xs text-status-warn">
                      <AlertTriangle className="mt-0.5 size-3.5 shrink-0" aria-hidden />
                      <span>{t("settings.devicesAllowShellWarning")}</span>
                    </div>
                  )}

                  <p className="text-xs text-muted-foreground">{t("settings.devicesToolsNote")}</p>
                </div>
              )}
            </div>
          </>
        )}

        {!enabled && clients.length > 0 && (
          <>
            <Separator />
            <DeviceClientsCard />
          </>
        )}
      </CardContent>
    </Card>
  );
}
