import { cn } from "cn";
import type { AgentKind } from "@/bindings/AgentKind";
import type { GroupState } from "@/bindings/GroupState";
import { t } from "@/i18n";
import { AgentBadge } from "./AgentBadge";
import { AgentLogo } from "./AgentLogo";

interface ChatLogoProps {
  agent: AgentKind;
  /** Set for a group chat: the logos of its agents, side by side. */
  group: GroupState | null | undefined;
  size?: number;
  className?: string;
}

/** Which agent(s) a chat runs with. */
export function ChatLogo({ agent, group, size = 16, className }: ChatLogoProps) {
  if (!group) return <AgentLogo agent={agent} size={size} className={className} />;
  const agents = [...new Set(group.members.map((m) => m.agent))];
  return (
    <span
      className={cn("inline-flex shrink-0 items-center gap-0.5", className)}
      title={group.members.map((m) => m.handle).join(", ")}
    >
      {agents.map((a) => (
        <AgentLogo key={a} agent={a} size={agents.length > 1 ? Math.round(size * 0.8) : size} className="shrink-0" />
      ))}
    </span>
  );
}

/** The same with its name, for tables: « Claude », or the logos and « 3 IA ». */
export function ChatAgents({ agent, group, className }: Omit<ChatLogoProps, "size">) {
  if (!group) return <AgentBadge agent={agent} variant="short" className={className} />;
  return (
    <span className={cn("inline-flex items-center gap-1.5 text-muted-foreground", className)}>
      <ChatLogo agent={agent} group={group} size={14} />
      <span className="truncate">{t("chat.groupAgents", { n: group.members.length })}</span>
    </span>
  );
}
