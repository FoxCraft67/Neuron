import { cn } from "cn";
import { AlertTriangle, Settings2 } from "lucide-react";
import { memo, useState } from "react";
import type { ProviderUsage } from "@/bindings/ProviderUsage";
import { Badge } from "@/components/ui/badge";
import { Button } from "@/components/ui/button";
import { Popover, PopoverContent, PopoverTrigger } from "@/components/ui/popover";
import { t } from "@/i18n";
import { AGENT_ORDER, AGENTS } from "@/lib/agents";
import { QuotaEditor } from "./QuotaEditor";
import {
  effectiveRatio,
  effectiveResetsAt,
  formatQuotaValue,
  LEVEL_TEXT,
  quotaLevel,
  WINDOW_LABEL,
} from "./quotaFormat";
import { QuotaBar } from "./QuotaBar";
import { ReportedAgo } from "./ReportedAgo";
import { ResetCountdown } from "./ResetCountdown";

interface QuotaRowProps {
  usage: ProviderUsage;
}

export const QuotaRow = memo(function QuotaRow({ usage }: QuotaRowProps) {
  const [open, setOpen] = useState(false);

  const { provider, used, live, groups } = usage;
  const ratio = effectiveRatio(usage);
  const resetsAt = effectiveResetsAt(usage);
  const level = quotaLevel(ratio, provider.alertPct);
  const isAlert = level === "warn" || level === "danger";
  const agentColor = `var(--chart-${AGENT_ORDER.indexOf(provider.agent) + 1})`;

  return (
    <div className="py-4 first:pt-0 last:pb-0">
      <div className="flex items-center gap-3">
        <span
          className="size-2.5 shrink-0 rounded-[3px]"
          style={{ backgroundColor: agentColor }}
          aria-hidden
        />

        <div className="min-w-0 flex-1">
          <div className="flex items-center gap-2">
            <span className="truncate font-medium">{provider.label}</span>
            <Badge variant="secondary">{WINDOW_LABEL[provider.windowKind]}</Badge>
          </div>
          {provider.plan && (
            <p className="truncate text-xs text-muted-foreground">
              {provider.plan === "Fenêtre glissante 5h"
                ? t("home.window5h")
                : provider.plan === "Limite hebdomadaire"
                  ? t("home.windowWeekly")
                  : provider.plan}
            </p>
          )}
        </div>

        <div className="shrink-0 text-right font-mono text-sm font-medium tabular-nums">
          {formatQuotaValue(used, provider.unit)}
          {provider.limitValue != null && (
            <span className="font-normal text-muted-foreground">
              {" "}
              / {formatQuotaValue(provider.limitValue, provider.unit)}
            </span>
          )}
        </div>

        <Popover open={open} onOpenChange={setOpen}>
          <PopoverTrigger asChild>
            <Button
              type="button"
              variant="ghost"
              size="icon-sm"
              className="active:scale-95"
              aria-label={t("home.quotaConfigure", { name: provider.label })}
            >
              <Settings2 className="size-4" />
            </Button>
          </PopoverTrigger>
          <PopoverContent align="end" className="w-80">
            {open && <QuotaEditor provider={provider} onDone={() => setOpen(false)} />}
          </PopoverContent>
        </Popover>
      </div>

      {groups.length > 1 ? (
        // One bar per quota group (Antigravity: « Gemini Models », « Claude and GPT models »…).
        <div className="mt-3 flex flex-col gap-2.5">
          {groups.map((g) => {
            const name = g.group ?? t("home.quotaAllModels");
            return (
              <div key={name}>
                <p className="mb-1 truncate text-xs text-muted-foreground">{name}</p>
                <QuotaBar
                  ratio={g.utilization}
                  resetsAt={g.resetsAt}
                  level={quotaLevel(g.utilization, provider.alertPct)}
                  label={t("home.quotaGroupBarAria", { name: provider.label, group: name })}
                />
              </div>
            );
          })}
        </div>
      ) : (
        ratio != null && (
          <QuotaBar ratio={ratio} resetsAt={resetsAt} level={level} label={t("home.quotaBarAria", { name: provider.label })} className="mt-3" />
        )
      )}

      <div className="mt-2 flex flex-wrap items-center justify-between gap-2 text-xs">
        {isAlert ? (
          <span className={cn("inline-flex items-center gap-1 font-medium animate-in fade-in-0 duration-200", LEVEL_TEXT[level])}>
            <AlertTriangle className="size-3.5 shrink-0" aria-hidden />
            <span>{level === "danger" ? t("home.quotaExceeded") : t("home.quotaAlertReached")}</span>
          </span>
        ) : live ? (
          <span
            className="inline-flex min-w-0 items-center gap-1.5 text-muted-foreground"
            title={
              live.group
                ? t("home.quotaReportedByGroup", { agent: AGENTS[provider.agent].label, group: live.group })
                : t("home.quotaReportedBy", { agent: AGENTS[provider.agent].label })
            }
          >
            <span className="size-1.5 shrink-0 rounded-full bg-live" aria-hidden />
            <span className="truncate">
              {t("home.quotaSubscriptionSource", { agent: AGENTS[provider.agent].label })}
              {live.group && groups.length <= 1 ? ` · ${live.group}` : ""}
            </span>
          </span>
        ) : provider.limitValue == null ? (
          <span className="inline-flex items-center gap-1.5 text-muted-foreground">
            <span>{t("home.quotaNoLimit")}</span>
            <Button
              type="button"
              variant="link"
              size="xs"
              className="h-auto p-0"
              onClick={() => setOpen(true)}
            >
              {t("home.quotaConfigureShort")}
            </Button>
          </span>
        ) : (
          <span />
        )}

        {/* Provider-reported bars: how fresh they are. Without a bar (no limit known), the reset time stays here. */}
        {live ? (
          <ReportedAgo reportedAt={live.reportedAt} />
        ) : (
          ratio == null && resetsAt != null && <ResetCountdown resetsAt={resetsAt} />
        )}
      </div>
    </div>
  );
});
