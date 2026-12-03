import { memo } from "react";
import { cn } from "cn";
import type { AgentKind } from "@/bindings/AgentKind";
import { Tooltip, TooltipContent, TooltipTrigger } from "@/components/ui/tooltip";
import { t } from "@/i18n";
import { formatInteger, formatPercent, formatRelative, formatTokens } from "@/lib/format";
import { findModel, useDeviceProviders } from "@/stores/models";

const WARN_PERCENT = 80;
const DANGER_PERCENT = 92;
const RING_RADIUS = 6;
const RING_CIRCUMFERENCE = 2 * Math.PI * RING_RADIUS;

interface ContextMeterProps {
  usedTokens: number | null;
  windowTokens: number | null;
  compactPercent: number | null;
  compactedAt: number | null;
  agent: AgentKind;
  model: string | null;
  device: string | null;
  /** Compact layout for Live Dock cards. */
  compact?: boolean;
  className?: string;
}

/**
 * Compact context-window fullness indicator (ring + text label, never colour alone) with detailed tooltip.
 * Hidden before the chat has received any context usage reading.
 */
export const ContextMeter = memo(function ContextMeter({
  usedTokens,
  windowTokens,
  compactPercent,
  compactedAt,
  agent,
  model,
  device,
  compact = false,
  className,
}: ContextMeterProps) {
  const providers = useDeviceProviders(device);

  if (usedTokens === null) return null;

  const hasWindow = windowTokens !== null && windowTokens > 0;
  const ratio = hasWindow ? Math.min(1, Math.max(0, usedTokens / windowTokens)) : null;
  const percent = ratio !== null ? ratio * 100 : null;
  const toneClass =
    percent !== null && percent >= DANGER_PERCENT
      ? "text-destructive"
      : percent !== null && percent >= WARN_PERCENT
        ? "text-warn"
        : "text-muted-foreground";

  const label =
    hasWindow && ratio !== null
      ? t("chat.contextMeter", {
          percent: formatPercent(ratio),
          used: formatTokens(usedTokens),
          window: formatTokens(windowTokens),
        })
      : t("chat.contextMeterUnknown", { used: formatTokens(usedTokens) });

  const modelLabel = findModel(providers, agent, model)?.label ?? model;

  return (
    <Tooltip>
      <TooltipTrigger asChild>
        <span
          tabIndex={0}
          role="status"
          aria-label={t("chat.contextMeterAria", { label })}
          className={cn(
            "inline-flex shrink-0 items-center gap-1.5 rounded-md font-mono tabular-nums outline-none",
            "focus-visible:ring-2 focus-visible:ring-ring/50",
            compact ? "text-[11px] leading-tight" : "px-1.5 py-1 text-xs",
            toneClass,
            className,
          )}
        >
          <ContextRing ratio={ratio} size={compact ? 12 : 14} />
          <span className="truncate">{label}</span>
        </span>
      </TooltipTrigger>
      <TooltipContent side="bottom" className="max-w-xs flex-col items-start gap-1">
        <span className="font-mono tabular-nums">
          {hasWindow && ratio !== null
            ? t("chat.contextTokensOfWindow", {
                used: formatInteger(usedTokens),
                window: formatInteger(windowTokens),
                percent: formatPercent(ratio),
              })
            : t("chat.contextTokensUnknownWindow", { used: formatInteger(usedTokens) })}
        </span>
        {modelLabel && <span>{t("chat.contextModel", { model: modelLabel })}</span>}
        {hasWindow && (
          <span className="opacity-85">
            {compactPercent !== null
              ? t("chat.contextAutoCompactAt", { percent: formatPercent(compactPercent / 100) })
              : t("chat.contextAutoCompactUnknown")}
          </span>
        )}
        {compactedAt !== null && (
          <span className="opacity-85">{t("chat.contextLastCompacted", { time: formatRelative(compactedAt) })}</span>
        )}
      </TooltipContent>
    </Tooltip>
  );
});

function ContextRing({ ratio, size }: { ratio: number | null; size: number }) {
  return (
    <svg width={size} height={size} viewBox="0 0 16 16" fill="none" className="shrink-0" aria-hidden>
      {ratio === null ? (
        <circle
          cx={8}
          cy={8}
          r={RING_RADIUS}
          stroke="currentColor"
          strokeOpacity={0.55}
          strokeWidth={1.75}
          strokeDasharray="2.5 2.5"
        />
      ) : (
        <>
          <circle cx={8} cy={8} r={RING_RADIUS} stroke="currentColor" strokeOpacity={0.22} strokeWidth={2} />
          <circle
            cx={8}
            cy={8}
            r={RING_RADIUS}
            stroke="currentColor"
            strokeWidth={2}
            strokeLinecap="round"
            strokeDasharray={RING_CIRCUMFERENCE}
            strokeDashoffset={RING_CIRCUMFERENCE * (1 - ratio)}
            transform="rotate(-90 8 8)"
          />
        </>
      )}
    </svg>
  );
}
