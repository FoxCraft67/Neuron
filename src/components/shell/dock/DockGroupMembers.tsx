import { memo } from "react";
import { cn } from "cn";
import type { GroupMember } from "@/bindings/GroupMember";
import { AgentLogo } from "@/components/ui/AgentLogo";
import { describeStatus, statusMeta, TONE_BG } from "@/lib/status";
import { useLive } from "@/stores/live";

/** Dock card of a group chat: one line per agent, what it is doing. */
export const DockGroupMembers = memo(function DockGroupMembers({ members }: { members: readonly GroupMember[] }) {
  return (
    <ul className="flex min-w-0 flex-col gap-1 rounded-lg border bg-background px-2 py-1.5">
      {members.map((m) => (
        <MemberLine key={m.threadId} member={m} />
      ))}
    </ul>
  );
});

function MemberLine({ member }: { member: GroupMember }) {
  const status = useLive((s) => s.threads[member.threadId]?.status ?? member.status);
  const detail = useLive((s) => s.threads[member.threadId]?.detail ?? null);
  return (
    <li className="flex min-w-0 items-center gap-1.5 text-xs">
      <AgentLogo agent={member.agent} size={12} className="shrink-0" />
      <span className="shrink-0 text-foreground">{member.handle}</span>
      <span className="min-w-0 flex-1 truncate text-right text-muted-foreground">{describeStatus(status, detail)}</span>
      <span className={cn("size-1.5 shrink-0 rounded-full", TONE_BG[statusMeta(status).tone])} aria-hidden />
    </li>
  );
}
