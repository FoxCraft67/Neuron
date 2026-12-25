/** Hidden chats of the groups' participants → their group. Plain module state, filled as summaries arrive. */
import type { ThreadSummary } from "@/bindings/ThreadSummary";

const groupOf = new Map<string, string>();

export function rememberGroup(thread: ThreadSummary): void {
  if (thread.groupId) groupOf.set(thread.id, thread.groupId);
  for (const m of thread.group?.members ?? []) groupOf.set(m.threadId, thread.id);
}

/** Group a hidden chat belongs to, or undefined for a chat the user sees in the lists. */
export function groupOfMember(threadId: string): string | undefined {
  return groupOf.get(threadId);
}
