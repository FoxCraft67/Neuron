import { useState } from "react";
import { ArrowUpRight, Clock, FolderKey, X } from "lucide-react";
import { Badge } from "@/components/ui/badge";
import { Button } from "@/components/ui/button";
import { Card, CardContent, CardDescription, CardHeader, CardTitle } from "@/components/ui/card";
import { t } from "@/i18n";
import { ipcErrorMessage, isTauri } from "@/lib/ipc";
import { useDevices } from "@/stores/devices";
import { useLive } from "@/stores/live";
import { useNav } from "@/stores/nav";
import { toast } from "@/stores/toast";
import { useUi } from "@/stores/ui";

function formatRemaining(expiresAt: number): string | null {
  const diffMs = expiresAt - Date.now();
  if (diffMs <= 0) return null;
  const mins = Math.max(1, Math.round(diffMs / 60_000));
  if (mins < 60) return `${mins} min`;
  const hours = Math.round(mins / 60);
  return `${hours} h`;
}

/** Active per-chat workspace grants issued by this device to paired AI hosts. Hidden when none exist. */
export function DeviceGrantsCard() {
  const grants = useDevices((s) => s.grants);
  const navChats = useNav((s) => s.chats);
  const liveThreads = useLive((s) => s.threads);
  const [revokingId, setRevokingId] = useState<string | null>(null);
  const tauri = isTauri();

  if (grants.length === 0) return null;

  const titleOf = (threadId: string | null): string | null => {
    if (!threadId) return null;
    const live = liveThreads[threadId];
    if (live?.title) return live.title;
    const nav = navChats.find((th) => th.id === threadId);
    return nav?.title ?? null;
  };

  const handleRevoke = async (grantId: string) => {
    if (!tauri || revokingId) return;
    setRevokingId(grantId);
    try {
      await useDevices.getState().revokeGrant(grantId);
      toast({ tone: "ok", title: t("settings.devicesGrantRevoked") });
    } catch (err: unknown) {
      toast({
        tone: "danger",
        title: t("settings.devicesGrantRevokeFailed"),
        description: ipcErrorMessage(err),
      });
    } finally {
      setRevokingId(null);
    }
  };

  return (
    <Card size="sm" className="min-w-0">
      <CardHeader>
        <CardTitle className="flex items-center gap-2">
          <FolderKey className="size-4 shrink-0 text-muted-foreground" aria-hidden />
          <span>{t("settings.devicesGrantsTitle")}</span>
        </CardTitle>
        <CardDescription className="text-xs">{t("settings.devicesGrantsDescription")}</CardDescription>
      </CardHeader>
      <CardContent>
        <ul className="flex min-w-0 flex-col gap-2">
          {grants.map((grant) => {
            const chatTitle = titleOf(grant.threadId);
            const remaining = grant.expiresAt !== null ? formatRemaining(grant.expiresAt) : null;
            return (
              <li
                key={grant.id}
                className="flex min-w-0 flex-wrap items-center justify-between gap-3 rounded-lg border p-3"
              >
                <div className="flex min-w-0 flex-1 flex-col gap-1">
                  <div className="flex flex-wrap items-center gap-2">
                    <span className="truncate text-sm font-medium text-foreground">
                      {grant.peerName || grant.peerNodeId.slice(0, 8)}
                    </span>
                    <Badge variant="outline" className="text-xs text-muted-foreground">
                      {t(
                        grant.scope === "full"
                          ? "settings.devicesToolsScopeFull"
                          : "settings.devicesToolsScopeProjects",
                      )}
                    </Badge>
                    {grant.readOnly && (
                      <Badge variant="outline" className="text-xs text-muted-foreground">
                        {t("settings.devicesGrantReadOnly")}
                      </Badge>
                    )}
                    {remaining && (
                      <span className="inline-flex items-center gap-1 text-xs text-muted-foreground tabular-nums">
                        <Clock className="size-3 shrink-0" aria-hidden />
                        <span>{t("settings.devicesGrantExpiresIn", { time: remaining })}</span>
                      </span>
                    )}
                  </div>
                  <span className="truncate font-mono text-xs text-muted-foreground" title={grant.rootCwd}>
                    {grant.rootCwd}
                  </span>
                  {grant.threadId && (
                    <button
                      type="button"
                      onClick={() => useUi.getState().focusThread(grant.threadId!)}
                      className="inline-flex w-fit cursor-pointer items-center gap-1 rounded text-xs text-muted-foreground transition-colors duration-150 outline-none hover:text-foreground focus-visible:ring-2 focus-visible:ring-ring/50"
                    >
                      <span className="truncate">{chatTitle || t("settings.devicesGrantOpenChat")}</span>
                      <ArrowUpRight className="size-3 shrink-0" aria-hidden />
                    </button>
                  )}
                </div>
                <Button
                  type="button"
                  variant="ghost"
                  size="sm"
                  disabled={!tauri || revokingId === grant.id}
                  className="shrink-0 text-destructive hover:bg-destructive/10 hover:text-destructive"
                  onClick={() => void handleRevoke(grant.id)}
                >
                  <X className="size-3.5" aria-hidden />
                  <span>{t("settings.devicesGrantRevoke")}</span>
                </Button>
              </li>
            );
          })}
        </ul>
      </CardContent>
    </Card>
  );
}
