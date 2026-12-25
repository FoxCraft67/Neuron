/** Group chats: helpers shared by the views (kept free of app imports: tested with `node --test`). */
import type { AgentKind } from "../bindings/AgentKind.ts";
import type { GroupState } from "../bindings/GroupState.ts";
import type { ThreadStatus } from "../bindings/ThreadStatus.ts";

/** Same bounds as `group::MEMBERS` in Rust. */
export const MAX_GROUP_MEMBERS = 4;
/** Agents that can join a group (generic CLIs have no shared tools). */
export const GROUP_AGENTS: readonly AgentKind[] = ["claude_code", "antigravity", "codex"];
/** Choices of the turn limit. */
export const TURN_LIMITS = [3, 6, 10, 20] as const;

const IDLE: readonly ThreadStatus[] = ["idle", "done", "error", "cancelled"];

/** Agents at work in a group; undefined for an ordinary chat. */
export function runningAgents(group: GroupState | null | undefined): number | undefined {
  return group ? group.members.filter((m) => !IDLE.includes(m.status)).length : undefined;
}

const HANDLES: Record<AgentKind, string> = {
  claude_code: "Claude",
  antigravity: "Antigravity",
  codex: "Codex",
  generic: "CLI",
};

/** Names the participants will get (same rule as `group::handles` in Rust). */
export function groupHandles(agents: readonly AgentKind[]): string[] {
  const used = new Map<AgentKind, number>();
  return agents.map((agent) => {
    const n = (used.get(agent) ?? 0) + 1;
    used.set(agent, n);
    return n === 1 ? HANDLES[agent] : `${HANDLES[agent]}-${n}`;
  });
}

/** `@…` being typed right before the caret: where it starts and what follows the `@`. */
export function mentionAt(text: string, caret: number): { start: number; query: string } | null {
  const match = /(?:^|[\s([{,;:])@([\p{L}\p{N}_-]*)$/u.exec(text.slice(0, caret));
  if (!match) return null;
  const query = match[1] ?? "";
  return { start: caret - query.length - 1, query };
}
