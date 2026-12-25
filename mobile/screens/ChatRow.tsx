import { cn } from "cn";
import { ChatLogo } from "@/components/ui/ChatLogo";
import { runningAgents } from "@/lib/group";
import { LiveTimer } from "@/components/ui/LiveTimer";
import { StatusDot } from "@/components/ui/StatusDot";
import { formatRelative } from "@/lib/format";
import { deviceOfThread } from "@/lib/deviceRouting";
import { statusMeta } from "@/lib/status";
import { useDevices } from "@/stores/devices";
import { useLive } from "@/stores/live";
import { useUi } from "@/stores/ui";

/** One chat of the lists: live status (only this row re-renders on its events), project, computer, recency. */
export function ChatRow({ id, now, showDevice }: { id: string; now: number; showDevice: boolean }) {
  const thread = useLive((s) => s.threads[id]);
  const attention = useLive((s) => s.attention[id]);
  const device = deviceOfThread(id);
  const hostName = useDevices((s) => (device ? s.devices?.hosts.find((h) => h.nodeId === device)?.name : undefined));
  if (!thread) return null;

  const meta = statusMeta(thread.status);
  const where = [thread.projectName, showDevice ? hostName : undefined].filter(Boolean).join(" · ");

  return (
    <button
      type="button"
      onClick={() => useUi.getState().focusThread(id)}
      className="flex min-h-14 w-full items-center gap-3 px-4 py-2.5 text-left transition-colors duration-150 active:bg-muted"
    >
      <ChatLogo agent={thread.agent} group={thread.group} size={18} />
      <span className="flex min-w-0 flex-1 flex-col gap-0.5">
        <span className={cn("truncate text-sm", attention ? "font-medium text-foreground" : "text-foreground")}>
          {thread.title}
        </span>
        <span className="flex min-w-0 items-center gap-1.5 text-xs text-muted-foreground">
          <StatusDot status={thread.status} count={runningAgents(thread.group)} />
          <span className="truncate">
            {meta.active && thread.detail ? thread.detail : meta.label}
            {where ? ` · ${where}` : ""}
          </span>
        </span>
      </span>
      <span className="flex shrink-0 flex-col items-end gap-1 text-xs text-muted-foreground">
        {meta.active ? (
          <LiveTimer startedAt={thread.runStartedAt} />
        ) : (
          <span className="tabular-nums">{formatRelative(thread.updatedAt, now)}</span>
        )}
        {attention !== undefined && <span className="size-2 rounded-full bg-primary" aria-hidden />}
      </span>
    </button>
  );
}
