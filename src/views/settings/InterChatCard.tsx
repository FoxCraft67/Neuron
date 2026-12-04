import { AlertTriangle, Info, MessagesSquare } from "lucide-react";
import type { InterChatMode } from "@/bindings/InterChatMode";
import type { InterChatScope } from "@/bindings/InterChatScope";
import {
  Card,
  CardContent,
  CardDescription,
  CardHeader,
  CardTitle,
} from "@/components/ui/card";
import {
  Select,
  SelectContent,
  SelectItem,
  SelectTrigger,
  SelectValue,
} from "@/components/ui/select";
import { Separator } from "@/components/ui/separator";
import { Skeleton } from "@/components/ui/skeleton";
import { t } from "@/i18n";
import { useSettings } from "@/stores/settings";
import { SettingRow } from "./SettingRow";
import { SettingSwitch } from "./SettingSwitch";
import { useSettingsPatch } from "./useSettingsPatch";

function isInterChatMode(value: string): value is InterChatMode {
  return value === "off" || value === "read" || value === "send";
}

function isInterChatScope(value: string): value is InterChatScope {
  return value === "all" || value === "project";
}

/** Inter-chat MCP access (mode, scope, and automatic sending for non-interactive CLIs). */
export function InterChatCard() {
  const settings = useSettings((s) => s.settings);
  const patch = useSettingsPatch();

  const interChat = settings?.interChat;
  const mode: InterChatMode = interChat?.mode ?? "read";
  const scope: InterChatScope = interChat?.scope ?? "all";
  const autoSendCli = interChat?.autoSendCli ?? false;

  const handleModeChange = (value: string) => {
    if (!isInterChatMode(value) || value === mode) return;
    void patch((current) => ({
      ...current,
      interChat: { ...current.interChat, mode: value },
    }));
  };

  const handleScopeChange = (value: string) => {
    if (!isInterChatScope(value) || value === scope) return;
    void patch((current) => ({
      ...current,
      interChat: { ...current.interChat, scope: value },
    }));
  };

  const handleAutoSendChange = (checked: boolean) => {
    void patch((current) => ({
      ...current,
      interChat: { ...current.interChat, autoSendCli: checked },
    }));
  };

  return (
    <div className="flex min-w-0 flex-col gap-2">
      <Card
        size="sm"
        className="min-w-0 animate-in fade-in-0 slide-in-from-bottom-1 duration-200"
      >
        <CardHeader>
          <CardTitle className="flex items-center gap-2">
            <MessagesSquare className="size-4 shrink-0 text-muted-foreground" aria-hidden />
            <span>{t("settings.interChatTitle")}</span>
          </CardTitle>
          <CardDescription>{t("settings.interChatDescription")}</CardDescription>
        </CardHeader>

        <CardContent className="flex min-w-0 flex-col gap-4">
          {!settings ? (
            <div className="flex flex-col gap-3">
              <Skeleton className="h-9 w-full rounded-lg" />
              <Skeleton className="h-9 w-full rounded-lg" />
            </div>
          ) : (
            <>
              <SettingRow
                id="interchat-mode"
                label={t("settings.interChatModeLabel")}
                description={t("settings.interChatModeDescription")}
                control={
                  <Select value={mode} onValueChange={handleModeChange}>
                    <SelectTrigger
                      id="interchat-mode"
                      size="sm"
                      aria-describedby="interchat-mode-desc"
                      className="min-w-44"
                    >
                      <SelectValue />
                    </SelectTrigger>
                    <SelectContent align="end">
                      <SelectItem value="off">{t("settings.interChatModeOff")}</SelectItem>
                      <SelectItem value="read">{t("settings.interChatModeRead")}</SelectItem>
                      <SelectItem value="send">{t("settings.interChatModeSend")}</SelectItem>
                    </SelectContent>
                  </Select>
                }
              />

              <Separator />

              <SettingRow
                id="interchat-scope"
                label={t("settings.interChatScopeLabel")}
                description={t("settings.interChatScopeDescription")}
                disabled={mode === "off"}
                control={
                  <Select value={scope} disabled={mode === "off"} onValueChange={handleScopeChange}>
                    <SelectTrigger
                      id="interchat-scope"
                      size="sm"
                      aria-describedby="interchat-scope-desc"
                      className="min-w-52"
                    >
                      <SelectValue />
                    </SelectTrigger>
                    <SelectContent align="end">
                      <SelectItem value="all">{t("settings.interChatScopeAll")}</SelectItem>
                      <SelectItem value="project">{t("settings.interChatScopeProject")}</SelectItem>
                    </SelectContent>
                  </Select>
                }
              />

              {mode === "send" && (
                <>
                  <Separator />
                  <div className="flex min-w-0 flex-col gap-2.5">
                    <SettingRow
                      id="interchat-auto-send-cli"
                      label={t("settings.interChatAutoSendCli")}
                      description={t("settings.interChatAutoSendCliDesc")}
                      control={
                        <SettingSwitch
                          id="interchat-auto-send-cli"
                          checked={autoSendCli}
                          onCheckedChange={handleAutoSendChange}
                          aria-describedby="interchat-auto-send-cli-desc"
                        />
                      }
                    />
                    <p className="flex min-w-0 items-start gap-2 rounded-lg border bg-muted/20 px-3 py-2 text-xs text-muted-foreground">
                      <AlertTriangle className="mt-0.5 size-3.5 shrink-0 text-warn" aria-hidden />
                      <span>{t("settings.interChatAutoSendCliWarning")}</span>
                    </p>
                  </div>
                </>
              )}
            </>
          )}
        </CardContent>
      </Card>

      <p className="flex min-w-0 items-start gap-2 px-1 text-xs text-muted-foreground">
        <Info className="mt-0.5 size-3.5 shrink-0" aria-hidden />
        <span>
          {t("settings.interChatRestartNote")} {t("settings.interChatDevicesNote")}
        </span>
      </p>
    </div>
  );
}
