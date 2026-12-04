import { RefreshCw } from "lucide-react";
import { cn } from "cn";
import type { AgentKind } from "@/bindings/AgentKind";
import type { CliUpdateInfo } from "@/bindings/CliUpdateInfo";
import { Button } from "@/components/ui/button";
import { useNow } from "@/hooks/useNow";
import { t } from "@/i18n";
import { formatRelative } from "@/lib/format";
import { isTauri } from "@/lib/ipc";
import { useCliUpdateStore } from "@/stores/cliUpdates";

function maxCheckedAt(byAgent: Partial<Record<AgentKind, CliUpdateInfo>>): number {
  let max = 0;
  for (const info of Object.values(byAgent)) {
    if (info && info.checkedAt > max) max = info.checkedAt;
  }
  return max;
}

/** Footer of ProvidersCard: when CLI updates were last checked + manual « Vérifier » button. */
export function CliUpdatesFooter() {
  const checkedAt = useCliUpdateStore((s) => maxCheckedAt(s.byAgent));
  const checking = useCliUpdateStore((s) => s.checking);
  const now = useNow(60_000);

  return (
    <div className="flex min-w-0 flex-wrap items-center justify-between gap-2 text-xs text-muted-foreground">
      <span>
        {checkedAt > 0
          ? t("settings.cliUpdatesCheckedAt", { when: formatRelative(checkedAt, now) })
          : t("settings.cliUpdatesNeverChecked")}
      </span>
      <Button
        type="button"
        variant="ghost"
        size="xs"
        disabled={!isTauri() || checking}
        onClick={() => void useCliUpdateStore.getState().check()}
      >
        <RefreshCw className={cn("size-3.5", checking && "animate-spin")} aria-hidden />
        <span>{t("settings.cliUpdatesCheck")}</span>
      </Button>
    </div>
  );
}
