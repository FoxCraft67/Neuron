import { cn } from "cn";
import { Gauge } from "lucide-react";
import { memo, useMemo, useState } from "react";
import type { AgentKind } from "@/bindings/AgentKind";
import type { GroupMember } from "@/bindings/GroupMember";
import { Button } from "@/components/ui/button";
import { CostLabel } from "@/components/ui/CostLabel";
import { Popover, PopoverContent, PopoverTrigger } from "@/components/ui/popover";
import { useDeviceQuotasSync } from "@/hooks/useDeviceQuotasSync";
import { t } from "@/i18n";
import { formatPercent } from "@/lib/format";
import { useSubscriptions } from "./chatQuotas";
import { UsageDetails } from "./UsageDetails";

/** From this utilization on, the most used quota shows on the button itself. */
const HOT = 0.7;

interface HeaderUsageProps {
  agent: AgentKind;
  model: string | null;
  /** Group chat: its participants, whose subscriptions all count. */
  members?: readonly GroupMember[];
  tokens: number;
  costUsd: number;
  /** Paired computer the chat runs on (null: this device). */
  device: string | null;
  /** Icon-only trigger for narrow phone headers (full details still open in the popover). */
  compact?: boolean;
}

/**
 * One compact button for the chat's consumption: its cost (plus the most used quota when it runs high); tokens,
 * cost and the subscription quotas in a popover.
 */
export const HeaderUsage = memo(function HeaderUsage({ agent, model, members, tokens, costUsd, device, compact }: HeaderUsageProps) {
  const [open, setOpen] = useState(false);
  const own = useMemo(() => [{ agent, model }], [agent, model]);
  const all = useSubscriptions(members ?? own, device);
  const subscriptions = useMemo(() => all.filter((s) => s.windows.length > 0), [all]);
  useDeviceQuotasSync(device, open);
  const used = subscriptions.flatMap((s) => s.windows.map((w) => w.utilization));
  const hottest = used.length > 0 ? Math.max(...used) : null;
  const hot = hottest !== null && hottest >= HOT;

  return (
    <Popover open={open} onOpenChange={setOpen}>
      <PopoverTrigger asChild>
        {compact ? (
          <Button
            variant="ghost"
            size="icon-sm"
            className="relative size-8 text-muted-foreground"
            aria-label={t("chat.usageButton")}
          >
            <Gauge className="size-4" aria-hidden />
            {hot && (
              <span
                className={cn(
                  "absolute top-1.5 right-1.5 size-1.5 rounded-full",
                  hottest >= 0.9 ? "bg-destructive" : "bg-warn",
                )}
                aria-hidden
              />
            )}
          </Button>
        ) : (
          <Button
            variant="ghost"
            size="sm"
            className="gap-1.5 px-2 font-normal text-muted-foreground tabular-nums"
            aria-label={t("chat.usageButton")}
          >
            <Gauge aria-hidden />
            <CostLabel agent={agent} costUsd={costUsd} tokens={tokens} />
            {hot && (
              <span className={cn("font-mono text-xs", hottest >= 0.9 ? "text-destructive" : "text-warn")}>
                {formatPercent(hottest)}
              </span>
            )}
          </Button>
        )}
      </PopoverTrigger>
      <PopoverContent align="end" className="w-72 max-w-[calc(100vw-2rem)]">
        {open && (
          <UsageDetails agent={agent} tokens={tokens} costUsd={costUsd} subscriptions={subscriptions} />
        )}
      </PopoverContent>
    </Popover>
  );
});
