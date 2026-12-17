import { useMemo, useState } from "react";
import { MessageSquarePlus, Search } from "lucide-react";
import { cn } from "cn";
import type { ThreadSummary } from "@/bindings/ThreadSummary";
import { Button } from "@/components/ui/button";
import { Input } from "@/components/ui/input";
import { Skeleton } from "@/components/ui/skeleton";
import { useNow } from "@/hooks/useNow";
import { type MessageKey, t } from "@/i18n";
import { normalize } from "@/lib/fuzzy";
import { statusMeta } from "@/lib/status";
import { useDevices } from "@/stores/devices";
import { useLive } from "@/stores/live";
import { useNav } from "@/stores/nav";
import { ChatRow } from "./ChatRow";

type Filter = "all" | "attention" | "running";
type Group = "pinned" | "today" | "yesterday" | "week" | "older";
const EMPTY: never[] = [];
const DAY_MS = 86_400_000;
const GROUP_LABEL: Record<Group, MessageKey> = {
  pinned: "mobile.groupPinned",
  today: "mobile.groupToday",
  yesterday: "mobile.groupYesterday",
  week: "mobile.groupWeek",
  older: "mobile.groupOlder",
};

function groupOf(chat: ThreadSummary, today: number): Group {
  if (chat.pinnedAt !== null) return "pinned";
  if (chat.updatedAt >= today) return "today";
  if (chat.updatedAt >= today - DAY_MS) return "yesterday";
  if (chat.updatedAt >= today - 6 * DAY_MS) return "week";
  return "older";
}

/** Every chat of the connected computers (cached in the nav store: switching tabs shows them at once), by date. */
export function ChatsScreen({ onNewChat }: { onNewChat: () => void }) {
  const [filter, setFilter] = useState<Filter>("all");
  const [query, setQuery] = useState("");
  const chats = useNav((s) => s.chats);
  const loaded = useNav((s) => s.loaded);
  const live = useLive((s) => s.threads);
  const attention = useLive((s) => s.attention);
  const multiHost = useDevices((s) => (s.devices?.hosts ?? EMPTY).length > 1);
  const now = useNow(60_000);

  const groups = useMemo(() => {
    const midnight = new Date(now);
    midnight.setHours(0, 0, 0, 0);
    const today = midnight.getTime();
    const q = normalize(query.trim());
    const out = new Map<Group, string[]>();
    for (const chat of chats) {
      if (chat.archivedAt !== null) continue;
      const status = live[chat.id]?.status ?? chat.status;
      if (filter === "attention" && attention[chat.id] === undefined) continue;
      if (filter === "running" && !statusMeta(status).active) continue;
      if (q && !normalize(`${chat.title} ${chat.projectName ?? ""}`).includes(q)) continue;
      const group = groupOf(chat, today);
      const ids = out.get(group) ?? [];
      ids.push(chat.id);
      out.set(group, ids);
    }
    return (Object.keys(GROUP_LABEL) as Group[]).flatMap((g) => {
      const ids = out.get(g);
      return ids ? [{ group: g, ids }] : [];
    });
  }, [chats, live, attention, filter, query, now]);

  return (
    <div className="flex flex-col">
      <div className="flex flex-col gap-3 px-4 pt-3 pb-2">
        <div className="relative">
          <Search className="pointer-events-none absolute top-1/2 left-3 size-4 -translate-y-1/2 text-muted-foreground" aria-hidden />
          <Input
            value={query}
            onChange={(e) => setQuery(e.target.value)}
            placeholder={t("mobile.searchChats")}
            className="h-10 pl-9"
            type="search"
            enterKeyHint="search"
          />
        </div>
        <div className="flex gap-2">
          {(["all", "attention", "running"] as const).map((f) => (
            <button
              key={f}
              type="button"
              onClick={() => setFilter(f)}
              className={cn(
                "h-8 rounded-full border px-3 text-xs transition-colors duration-150",
                filter === f ? "border-transparent bg-primary text-primary-foreground" : "border-border text-muted-foreground",
              )}
            >
              {f === "all" ? t("mobile.filterAll") : f === "attention" ? t("mobile.filterAttention") : t("mobile.filterRunning")}
            </button>
          ))}
        </div>
      </div>

      {!loaded &&
        Array.from({ length: 6 }, (_, i) => (
          <div key={i} className="flex items-center gap-3 px-4 py-3">
            <Skeleton className="size-5 rounded-full" />
            <div className="flex flex-1 flex-col gap-1.5">
              <Skeleton className="h-3.5 w-2/3" />
              <Skeleton className="h-3 w-1/3" />
            </div>
          </div>
        ))}

      {loaded && groups.length === 0 && (
        <p className="px-4 py-8 text-center text-sm text-muted-foreground">
          {filter === "all" && !query ? t("mobile.noChats") : t("mobile.noChatsFiltered")}
        </p>
      )}

      {groups.map(({ group, ids }) => (
        <section key={group}>
          <h2 className="px-4 pt-4 pb-1 text-xs font-medium text-muted-foreground uppercase">{t(GROUP_LABEL[group])}</h2>
          <ul className="flex flex-col">
            {ids.map((id) => (
              <li key={id}>
                <ChatRow id={id} now={now} showDevice={multiHost} />
              </li>
            ))}
          </ul>
        </section>
      ))}

      <div className="mobile-bottom sticky bottom-0 mt-auto flex justify-end p-4">
        <Button type="button" size="lg" className="rounded-full shadow-lg" onClick={onNewChat}>
          <MessageSquarePlus className="size-4" aria-hidden />
          <span>{t("mobile.newChat")}</span>
        </Button>
      </div>
    </div>
  );
}
