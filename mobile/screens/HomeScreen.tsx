import type { ReactNode } from "react";
import { ChevronRight, MessageSquarePlus } from "lucide-react";
import { useShallow } from "zustand/react/shallow";
import { cn } from "cn";
import { Button } from "@/components/ui/button";
import { Skeleton } from "@/components/ui/skeleton";
import { useNow } from "@/hooks/useNow";
import { t } from "@/i18n";
import { statusMeta, TONE_BG } from "@/lib/status";
import { useDevices } from "@/stores/devices";
import { type Attention, useLive } from "@/stores/live";
import { useNav } from "@/stores/nav";
import { ChatRow } from "./ChatRow";

const EMPTY: never[] = [];
const RECENT = 5;
/** Approvals first: the agent is blocked until you answer. */
const ATTENTION_ORDER: Record<Attention, number> = { approval: 0, error: 1, done: 2 };

/** Landing screen: what needs you, what is running, the last chats and the computers — not the whole list. */
export function HomeScreen({
  onPair,
  onNewChat,
  onAllChats,
  onDevices,
}: {
  onPair: () => void;
  onNewChat: () => void;
  onAllChats: () => void;
  onDevices: () => void;
}) {
  const hosts = useDevices((s) => s.devices?.hosts ?? EMPTY);
  const loaded = useNav((s) => s.loaded);
  const now = useNow(60_000);

  // Ids only (primitives): the rows subscribe to their own chat.
  const attentionIds = useLive(
    useShallow((s) =>
      Object.keys(s.attention)
        .filter((id) => s.threads[id] && s.threads[id].archivedAt === null)
        .sort(
          (a, b) =>
            ATTENTION_ORDER[s.attention[a] ?? "done"] - ATTENTION_ORDER[s.attention[b] ?? "done"] ||
            (s.threads[b]?.updatedAt ?? 0) - (s.threads[a]?.updatedAt ?? 0),
        ),
    ),
  );
  const runningIds = useLive(
    useShallow((s) =>
      Object.values(s.threads)
        .filter((x) => statusMeta(x.status).active && s.attention[x.id] === undefined)
        .sort((a, b) => b.runStartedAt - a.runStartedAt)
        .map((x) => x.id),
    ),
  );
  const shown = new Set([...attentionIds, ...runningIds]);
  const chats = useNav((s) => s.chats);
  const visible = chats.filter((c) => c.archivedAt === null);
  const recentIds = visible
    .filter((c) => !shown.has(c.id))
    .slice(0, RECENT)
    .map((c) => c.id);
  const multiHost = hosts.length > 1;

  if (hosts.length === 0) {
    return (
      <div className="flex flex-col items-center justify-center gap-4 p-8 text-center">
        <p className="text-sm text-muted-foreground">{t("mobile.noComputer")}</p>
        <Button type="button" onClick={onPair}>
          {t("mobile.pairComputer")}
        </Button>
      </div>
    );
  }

  return (
    <div className="flex flex-col gap-6 px-4 pt-4 pb-6">
      <div className="flex gap-2 overflow-x-auto">
        {hosts.map((host) => (
          <button
            key={host.nodeId}
            type="button"
            onClick={onDevices}
            className="flex h-8 shrink-0 items-center gap-2 rounded-full border border-border px-3 text-xs text-muted-foreground active:bg-muted"
          >
            <span className={cn("size-2 rounded-full", host.connected ? TONE_BG.ok : TONE_BG.muted)} aria-hidden />
            <span className="max-w-40 truncate text-foreground">{host.name}</span>
            <span>{host.connected ? t("mobile.connected") : t("mobile.offline")}</span>
          </button>
        ))}
      </div>

      <Button type="button" size="lg" className="w-full" onClick={onNewChat}>
        <MessageSquarePlus className="size-4" aria-hidden />
        <span>{t("mobile.newChat")}</span>
      </Button>

      {attentionIds.length > 0 && (
        <Section title={t("mobile.homeAttention")} count={attentionIds.length}>
          {attentionIds.map((id) => (
            <ChatRow key={id} id={id} now={now} showDevice={multiHost} />
          ))}
        </Section>
      )}

      {runningIds.length > 0 && (
        <Section title={t("mobile.homeRunning")} count={runningIds.length}>
          {runningIds.map((id) => (
            <ChatRow key={id} id={id} now={now} showDevice={multiHost} />
          ))}
        </Section>
      )}

      {loaded && attentionIds.length === 0 && runningIds.length === 0 && (
        <p className="rounded-xl border border-dashed border-border px-4 py-5 text-center text-sm text-muted-foreground">
          {t("mobile.homeCalm")}
        </p>
      )}

      <Section title={t("mobile.homeRecent")}>
        {!loaded &&
          Array.from({ length: 3 }, (_, i) => (
            <div key={i} className="flex items-center gap-3 px-4 py-3">
              <Skeleton className="size-5 rounded-full" />
              <div className="flex flex-1 flex-col gap-1.5">
                <Skeleton className="h-3.5 w-2/3" />
                <Skeleton className="h-3 w-1/3" />
              </div>
            </div>
          ))}
        {loaded && recentIds.length === 0 && (
          <p className="px-4 py-5 text-center text-sm text-muted-foreground">{t("mobile.noChats")}</p>
        )}
        {recentIds.map((id) => (
          <ChatRow key={id} id={id} now={now} showDevice={multiHost} />
        ))}
        {loaded && visible.length > 0 && (
          <button
            type="button"
            onClick={onAllChats}
            className="flex h-12 w-full items-center justify-between px-4 text-sm text-muted-foreground active:bg-muted"
          >
            <span>{t("mobile.homeAllChats", { count: visible.length })}</span>
            <ChevronRight className="size-4" aria-hidden />
          </button>
        )}
      </Section>
    </div>
  );
}

function Section({ title, count, children }: { title: string; count?: number; children: ReactNode }) {
  return (
    <section className="flex flex-col gap-2">
      <h2 className="flex items-center gap-2 px-1 text-xs font-medium text-muted-foreground uppercase">
        <span>{title}</span>
        {count !== undefined && <span className="tabular-nums">{count}</span>}
      </h2>
      <div className="flex flex-col divide-y divide-border overflow-hidden rounded-xl border border-border bg-card">
        {children}
      </div>
    </section>
  );
}
