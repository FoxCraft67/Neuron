import { Users } from "lucide-react";
import { Card, CardContent, CardDescription, CardHeader, CardTitle } from "@/components/ui/card";
import { Select, SelectContent, SelectItem, SelectTrigger, SelectValue } from "@/components/ui/select";
import { t } from "@/i18n";
import { TURN_LIMITS } from "@/lib/group";
import { useSettings } from "@/stores/settings";
import { SettingRow } from "./SettingRow";
import { useSettingsPatch } from "./useSettingsPatch";

/** Group chats: how long the agents may talk before waiting for the user. */
export function GroupChatCard() {
  const maxTurns = useSettings((s) => s.settings?.groupChat.maxTurns);
  const patch = useSettingsPatch();
  if (maxTurns === undefined) return null;
  const limits = [...new Set([...TURN_LIMITS, maxTurns])].sort((a, b) => a - b);

  return (
    <Card size="sm" className="min-w-0 animate-in fade-in-0 slide-in-from-bottom-1 duration-200">
      <CardHeader>
        <CardTitle className="flex items-center gap-2">
          <Users className="size-4 shrink-0 text-muted-foreground" aria-hidden />
          <span>{t("settings.groupChatTitle")}</span>
        </CardTitle>
        <CardDescription className="text-xs">{t("settings.groupChatDescription")}</CardDescription>
      </CardHeader>
      <CardContent>
        <SettingRow
          id="group-turns"
          label={t("settings.groupTurnsLabel")}
          description={t("settings.groupTurnsDescription")}
          control={
            <Select
              value={String(maxTurns)}
              onValueChange={(value) => void patch((s) => ({ ...s, groupChat: { ...s.groupChat, maxTurns: Number(value) } }))}
            >
              <SelectTrigger id="group-turns" size="sm" aria-describedby="group-turns-desc" className="min-w-28">
                <SelectValue />
              </SelectTrigger>
              <SelectContent align="end">
                {limits.map((n) => (
                  <SelectItem key={n} value={String(n)}>
                    {t("chat.groupTurnsOption", { n })}
                  </SelectItem>
                ))}
              </SelectContent>
            </Select>
          }
        />
      </CardContent>
    </Card>
  );
}
