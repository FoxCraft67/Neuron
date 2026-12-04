import type { ReactNode } from "react";
import { Check, CircleArrowUp, Loader2 } from "lucide-react";
import type { AgentKind } from "@/bindings/AgentKind";
import { Badge } from "@/components/ui/badge";
import { Button } from "@/components/ui/button";
import { Tooltip, TooltipContent, TooltipTrigger } from "@/components/ui/tooltip";
import { t } from "@/i18n";
import { useCliUpdateStore } from "@/stores/cliUpdates";

/** Highlights the version substring in monospace while keeping the surrounding i18n text intact. */
function withMonoVersion(text: string, version: string): ReactNode {
  const index = text.indexOf(version);
  if (index === -1) return text;
  return (
    <>
      {text.slice(0, index)}
      <span className="font-mono">{version}</span>
      {text.slice(index + version.length)}
    </>
  );
}

/** Per-CLI version status and « Mettre à jour » action shown under an installed provider row. */
export function CliUpdateLine({ agent }: { agent: AgentKind }) {
  const info = useCliUpdateStore((s) => s.byAgent[agent]);
  const updating = useCliUpdateStore((s) => s.updating[agent] === true);

  if (!info) return null;

  const hasUpdate = info.updateAvailable && info.latest !== null;

  const button = (
    <Button
      type="button"
      variant={hasUpdate ? "default" : "ghost"}
      size="xs"
      className={hasUpdate ? undefined : "text-muted-foreground"}
      disabled={updating}
      onClick={() => void useCliUpdateStore.getState().update(agent)}
    >
      {updating && <Loader2 className="size-3.5 animate-spin" aria-hidden />}
      <span>{updating ? t("settings.cliUpdating") : t("settings.cliUpdateAction")}</span>
    </Button>
  );

  return (
    <div className="flex min-w-0 flex-wrap items-center gap-x-2 gap-y-1 text-xs">
      {hasUpdate && info.latest ? (
        <Badge variant="outline" className="gap-1 text-foreground">
          <CircleArrowUp className="size-3.5 shrink-0 text-live" aria-hidden />
          <span>{withMonoVersion(t("settings.cliUpdateAvailable", { version: info.latest }), info.latest)}</span>
        </Badge>
      ) : info.latest ? (
        <span className="inline-flex items-center gap-1 text-muted-foreground">
          <Check className="size-3.5 shrink-0 text-ok" aria-hidden />
          <span>{withMonoVersion(t("settings.cliUpToDate", { version: info.latest }), info.latest)}</span>
        </span>
      ) : (
        <span className="text-muted-foreground">{t("settings.cliLatestUnknown")}</span>
      )}
      {info.updateCommand ? (
        <Tooltip>
          <TooltipTrigger asChild>{button}</TooltipTrigger>
          <TooltipContent>
            <span className="font-mono">{info.updateCommand}</span>
          </TooltipContent>
        </Tooltip>
      ) : (
        button
      )}
    </div>
  );
}
