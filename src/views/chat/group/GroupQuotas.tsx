import { memo } from "react";
import { cn } from "cn";
import type { GroupMember } from "@/bindings/GroupMember";
import { AgentLogo } from "@/components/ui/AgentLogo";
import { Popover, PopoverContent, PopoverTrigger } from "@/components/ui/popover";
import { t } from "@/i18n";
import { AGENTS } from "@/lib/agents";
import { formatPercent } from "@/lib/format";
import { quotaLabel, quotaShortLabel, quotaTone, useSubscriptions } from "../chatQuotas";
import { SubscriptionQuota } from "../SubscriptionQuota";

/** How much of each subscription the group uses is gone (two agents on the same subscription share one entry). */
export const GroupQuotas = memo(function GroupQuotas({
  members,
  device,
}: {
  members: readonly GroupMember[];
  device: string | null;
}) {
  const subscriptions = useSubscriptions(members, device);
  return (
    <div className="flex min-w-0 items-center gap-1 overflow-x-auto [scrollbar-width:none]">
      {subscriptions.map((quota) => (
        <Popover key={quota.key}>
          <PopoverTrigger asChild>
            <button
              type="button"
              aria-label={[
                t("chat.usageSubscription", { agent: AGENTS[quota.agent].label }),
                ...quota.windows.map((w) => `${quotaLabel(w.window)} ${formatPercent(w.utilization)}`),
              ].join(" · ")}
              className="flex h-6 shrink-0 items-center gap-2 rounded-md px-1.5 text-xs text-muted-foreground tabular-nums outline-none transition-colors duration-150 hover:bg-accent hover:text-foreground focus-visible:ring-2 focus-visible:ring-ring/50 data-[state=open]:bg-accent"
            >
              <AgentLogo agent={quota.agent} size={12} className="shrink-0" />
              {quota.windows.length === 0 && <span>{t("chat.quotaNone")}</span>}
              {quota.windows.slice(0, 2).map((w) => (
                <span key={w.window} className="flex items-center gap-1">
                  <span>{quotaShortLabel(w.window)}</span>
                  <span className="relative hidden h-1 w-8 overflow-hidden rounded-full bg-muted @md:block" aria-hidden>
                    <span
                      className={cn("absolute inset-y-0 left-0 rounded-full", quotaTone(w.utilization))}
                      style={{ width: `${Math.min(100, w.utilization * 100)}%` }}
                    />
                  </span>
                  <span
                    className={cn(
                      w.utilization >= 0.9 ? "text-destructive" : w.utilization >= 0.7 ? "text-warn" : "text-foreground",
                    )}
                  >
                    {formatPercent(w.utilization)}
                  </span>
                </span>
              ))}
            </button>
          </PopoverTrigger>
          <PopoverContent align="start" side="top" className="w-72 max-w-[calc(100vw-2rem)]">
            <SubscriptionQuota quota={quota} />
          </PopoverContent>
        </Popover>
      ))}
    </div>
  );
});
