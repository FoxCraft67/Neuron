import { cn } from "cn";
import { useNow } from "@/hooks/useNow";
import { t } from "@/i18n";
import { AGENTS } from "@/lib/agents";
import { formatCountdown, formatPercent, formatRelative } from "@/lib/format";
import { quotaLabel, quotaTone, type Subscription } from "./chatQuotas";

/** One subscription in detail: each window, how full it is and when it resets. */
export function SubscriptionQuota({ quota }: { quota: Subscription }) {
  const now = useNow(60_000);
  const { agent, windows, reportedAt } = quota;
  return (
    <section className="flex flex-col gap-2.5 text-sm" aria-label={t("chat.usageSubscription", { agent: AGENTS[agent].label })}>
      <p className="text-xs font-medium text-muted-foreground">
        {t("chat.usageSubscription", { agent: AGENTS[agent].label })}
        {windows[0]?.group ? ` · ${windows[0].group}` : ""}
      </p>
      {windows.length === 0 && <p className="text-xs text-muted-foreground">{t("chat.quotaUnknown")}</p>}
      {windows.map((w) => (
        <div key={w.window} className="flex flex-col gap-1">
          <div className="flex items-center justify-between gap-2 text-xs">
            <span>{quotaLabel(w.window)}</span>
            <span className="font-mono tabular-nums">{formatPercent(w.utilization)}</span>
          </div>
          <div className="relative h-1.5 overflow-hidden rounded-full bg-muted" aria-hidden>
            <div
              className={cn("absolute inset-y-0 left-0 rounded-full", quotaTone(w.utilization))}
              style={{ width: `${Math.min(100, w.utilization * 100)}%` }}
            />
          </div>
          {w.resetsAt != null && w.resetsAt > now && (
            <span className="text-xs text-muted-foreground">
              {t("chat.usageResetIn", { time: formatCountdown(w.resetsAt - now) })}
            </span>
          )}
        </div>
      ))}
      {reportedAt > 0 && (
        <p className="text-xs text-muted-foreground">{t("chat.usageUpdated", { time: formatRelative(reportedAt, now) })}</p>
      )}
    </section>
  );
}
