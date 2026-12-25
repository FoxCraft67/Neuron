import { useMemo } from "react";
import type { AgentKind } from "@/bindings/AgentKind";
import type { LiveWindow } from "@/bindings/LiveWindow";
import type { AgentLiveQuotas } from "@/bindings/AgentLiveQuotas";
import { t } from "@/i18n";
import { useDashboard } from "@/stores/dashboard";
import { useDeviceQuotas } from "@/stores/deviceQuotas";
import { findModel, useDeviceProviders } from "@/stores/models";

export function quotaLabel(window: string): string {
  if (window === "five_hour") return t("chat.quota5h");
  if (window === "seven_day") return t("chat.quotaWeekly");
  if (window === "thirty_day") return t("chat.quota30d");
  return window;
}

/** For a line that holds several quotas. */
export function quotaShortLabel(window: string): string {
  if (window === "five_hour") return t("chat.quota5hShort");
  if (window === "seven_day") return t("chat.quotaWeeklyShort");
  if (window === "thirty_day") return t("chat.quota30dShort");
  return window;
}

/** Shown in this order: the 5 h and weekly windows (30 days when the plan only has that one). */
const ORDER = ["five_hour", "seven_day", "thirty_day"];

/** Fill color of a quota bar. */
export function quotaTone(utilization: number): string {
  if (utilization >= 0.9) return "bg-destructive";
  if (utilization >= 0.7) return "bg-warn";
  return "bg-ok";
}

/**
 * Providers with several quota groups (Antigravity: « Gemini Models », « Claude and GPT models »…): the group
 * whose models match the chat's model label, else the all-models windows (Claude, Codex), else the first group
 * (Antigravity's default model is a Gemini). `null` = the windows without a group.
 */
function groupFor(windows: LiveWindow[], modelLabel: string | null): string | null {
  const label = modelLabel?.toLowerCase() ?? "";
  const match = label
    ? windows.find((w) => w.models.some((m) => label.startsWith(m.toLowerCase())))?.group
    : undefined;
  if (match) return match;
  if (windows.some((w) => w.group === null)) return null;
  return windows[0]?.group ?? null;
}

/** A subscription (or the quota group of its model) and its windows, when the provider reports any. */
export interface Subscription {
  key: string;
  agent: AgentKind;
  windows: LiveWindow[];
  reportedAt: number;
}

const NO_QUOTAS: AgentLiveQuotas[] = [];

/**
 * Subscriptions used by a chat's agents, each one once (Claude: 5 h + weekly; Codex: per plan; Antigravity: the
 * quota group of the model). A chat of a paired computer (`device`) uses that computer's subscriptions.
 */
export function useSubscriptions(
  members: readonly { agent: AgentKind; model: string | null }[],
  device: string | null,
): Subscription[] {
  const local = useDashboard((s) => s.snapshot?.liveQuotas ?? NO_QUOTAS);
  const remote = useDeviceQuotas((s) => (device ? (s.byDevice[device] ?? NO_QUOTAS) : NO_QUOTAS));
  const providers = useDeviceProviders(device);
  const quotas = device ? remote : local;
  return useMemo(() => {
    const list: Subscription[] = [];
    for (const { agent, model } of members) {
      const reported = quotas.find((q) => q.agent === agent);
      const id = model ?? providers.find((p) => p.agent === agent)?.defaultModel ?? null;
      const group = reported ? groupFor(reported.windows, findModel(providers, agent, id)?.label ?? null) : null;
      const key = `${agent}:${group ?? ""}`;
      if (list.some((s) => s.key === key)) continue;
      const windows = ORDER.map((name) => reported?.windows.find((w) => w.window === name && w.group === group)).filter(
        (w): w is LiveWindow => w !== undefined,
      );
      list.push({ key, agent, windows, reportedAt: reported?.reportedAt ?? 0 });
    }
    return list;
  }, [members, quotas, providers]);
}
