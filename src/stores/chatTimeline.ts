/**
 * Pure timeline reducer and background-refresh merger for `useChat`.
 *
 * Kept free of Tauri/zustand imports so every reconciliation case (missed replies on mobile resume,
 * dropped `MessageDelta`s in `summary` mode, in-flight streaming chunks, pending permissions,
 * optimistic user bubbles) can be verified directly with `node --test`.
 */
import type { AgentEventEnvelope } from "../bindings/AgentEventEnvelope.ts";
import type { ChatItem } from "../bindings/ChatItem.ts";
import { sameValue } from "../lib/sameValue.ts";

export interface ReduceResult {
  items: ChatItem[];
  /** True when a `MessageCompleted` arrived for a `messageId` not present in the timeline (missed deltas). */
  missedMessage: boolean;
}

function endStreaming(list: ChatItem[]): ChatItem[] {
  let changed = false;
  const next = list.map((it) => {
    if ((it.kind === "text" || it.kind === "thinking") && it.streaming) {
      changed = true;
      return { ...it, streaming: false };
    }
    return it;
  });
  return changed ? next : list;
}

function isSameTurn(
  item: ChatItem | undefined,
  usage: Extract<AgentEventEnvelope["event"], { kind: "TokenUsageUpdate" }>["delta"],
  durationMs: number | null,
): boolean {
  return (
    item?.kind === "turn" &&
    item.durationMs === durationMs &&
    sameValue(item.usage, usage)
  );
}

function isSameError(
  item: ChatItem | undefined,
  message: string,
  issue: Extract<AgentEventEnvelope["event"], { kind: "ThreadError" }>["issue"],
): boolean {
  return item?.kind === "error" && item.message === message && item.issue === issue;
}

/** Apply one live event to a timeline (pure). */
export function reduceTimeline(
  items: ChatItem[],
  { ts, event }: AgentEventEnvelope,
  makeLocalId: (prefix: string) => string,
): ReduceResult {
  const indexOf = (id: string) => {
    for (let i = items.length - 1; i >= 0; i--) if (items[i]?.id === id) return i;
    return -1;
  };
  const replaceAt = (i: number, item: ChatItem) => {
    const next = items.slice();
    next[i] = item;
    return next;
  };

  switch (event.kind) {
    case "UserMessage": {
      if (indexOf(event.messageId) >= 0) return { items, missedMessage: false };
      // Upgrade an optimistic bubble from `send()` on this device to the persisted id without duplicating it.
      for (let i = items.length - 1; i >= 0; i--) {
        const it = items[i];
        if (
          it?.kind === "user" &&
          it.id.startsWith("user-") &&
          it.text === event.text &&
          it.attachments.length === event.attachments.length
        ) {
          return {
            items: replaceAt(i, {
              kind: "user",
              id: event.messageId,
              text: event.text,
              ts,
              // The sender's own copies: for a chat of another device, the event lists that device's paths.
              attachments: it.attachments,
              from: event.from ?? null,
            }),
            missedMessage: false,
          };
        }
      }
      return {
        items: [
          ...endStreaming(items),
          { kind: "user", id: event.messageId, text: event.text, ts, attachments: event.attachments, from: event.from ?? null },
        ],
        missedMessage: false,
      };
    }
    case "MessageDelta": {
      const i = indexOf(event.messageId);
      const existing = i >= 0 ? items[i] : undefined;
      if (existing && (existing.kind === "text" || existing.kind === "thinking")) {
        if (!existing.streaming) return { items, missedMessage: false }; // already persisted (history loaded after the stream)
        return { items: replaceAt(i, { ...existing, text: existing.text + event.text }), missedMessage: false };
      }
      const kind = event.channel === "thinking" ? "thinking" : "text";
      return {
        items: [...items, { kind, id: event.messageId, text: event.text, streaming: true }],
        missedMessage: false,
      };
    }
    case "MessageCompleted": {
      const i = indexOf(event.messageId);
      if (i < 0) return { items, missedMessage: true };
      const it = items[i];
      if (!it || (it.kind !== "text" && it.kind !== "thinking") || !it.streaming) {
        return { items, missedMessage: false };
      }
      return { items: replaceAt(i, { ...it, streaming: false }), missedMessage: false };
    }
    case "ToolCallStart": {
      if (indexOf(event.toolCallId) >= 0) return { items, missedMessage: false };
      return {
        items: [
          ...items,
          {
            kind: "tool",
            id: event.toolCallId,
            name: event.name,
            input: event.input,
            activity: event.activity,
            status: "running",
            output: null,
            startedAt: ts,
            endedAt: null,
            changes: [],
          },
        ],
        missedMessage: false,
      };
    }
    case "ToolCallResult": {
      const i = indexOf(event.toolCallId);
      const it = items[i];
      if (!it || it.kind !== "tool") return { items, missedMessage: false };
      const status = event.status ?? (event.isError ? "error" : "ok");
      const active = status === "running" || status === "background";
      return {
        items: replaceAt(i, {
          ...it,
          status,
          output: event.output || it.output,
          endedAt: active ? null : ts,
          changes: event.changes.length > 0 ? event.changes : it.changes,
        }),
        missedMessage: false,
      };
    }
    case "TaskNotification":
      if (indexOf(event.messageId) >= 0) return { items, missedMessage: false };
      return {
        items: [
          ...endStreaming(items),
          { kind: "task_notification", id: event.messageId, status: event.status, summary: event.summary, ts },
        ],
        missedMessage: false,
      };
    case "BackgroundTasksChanged":
    case "ContextUsage":
    case "PermissionModeChanged":
    case "TurnSummary":
    case "ThreadTitleChanged":
    case "SubagentUpdate":
    case "GroupStateChanged":
      return { items, missedMessage: false };
    case "GroupItem":
      if (indexOf(event.item.id) >= 0) return { items, missedMessage: false };
      return { items: [...items, event.item], missedMessage: false };
    case "PermissionRequest":
      if (indexOf(event.requestId) >= 0) return { items, missedMessage: false };
      return {
        items: [
          ...items,
          {
            kind: "permission",
            id: event.requestId,
            toolName: event.toolName,
            description: event.description,
            input: event.input,
            state: "pending",
          },
        ],
        missedMessage: false,
      };
    case "PermissionResolved": {
      const i = indexOf(event.requestId);
      const it = items[i];
      if (!it || it.kind !== "permission") return { items, missedMessage: false };
      const state = event.allow ? "allowed" : "denied";
      if (it.state === state) return { items, missedMessage: false };
      return { items: replaceAt(i, { ...it, state }), missedMessage: false };
    }
    case "CommandOutput":
      if (indexOf(event.messageId) >= 0) return { items, missedMessage: false };
      return {
        items: [...endStreaming(items), { kind: "command", id: event.messageId, name: event.name, output: event.text }],
        missedMessage: false,
      };
    case "TokenUsageUpdate": {
      // A local slash command (/usage, /context…) used no model: no end-of-turn marker (same rule as the backend).
      const d = event.delta;
      const free = d.input + d.output + d.cacheRead + d.cacheWrite === 0 && d.costUsd === 0;
      if (free && items[items.length - 1]?.kind === "command") return { items, missedMessage: false };
      const settled = endStreaming(items);
      // Replaying an in-flight TokenUsageUpdate on top of a DB snapshot that already persisted the turn row.
      if (isSameTurn(settled[settled.length - 1], d, event.durationMs)) {
        return { items: settled, missedMessage: false };
      }
      return {
        items: [
          ...settled,
          {
            kind: "turn",
            id: makeLocalId("turn"),
            usage: d,
            durationMs: event.durationMs,
            ts,
            ...(event.permissionMode ? { permissionMode: event.permissionMode } : {}),
          },
        ],
        missedMessage: false,
      };
    }
    case "ThreadError": {
      const settled = endStreaming(items);
      if (isSameError(settled[settled.length - 1], event.message, event.issue)) {
        return { items: settled, missedMessage: false };
      }
      return {
        items: [...settled, { kind: "error", id: makeLocalId("err"), message: event.message, issue: event.issue }],
        missedMessage: false,
      };
    }
    case "ThreadStatusChanged": {
      if (event.status === "done" || event.status === "error" || event.status === "cancelled") {
        // Unanswered permission cards can no longer be acted upon.
        let changed = false;
        const settled = items.map((it) => {
          if (it.kind === "permission" && it.state === "pending") {
            changed = true;
            return { ...it, state: "denied" as const };
          }
          return it;
        });
        return { items: endStreaming(changed ? settled : items), missedMessage: false };
      }
      return { items, missedMessage: false };
    }
    case "TaskPlanUpdated": {
      if (!event.planId) return { items, missedMessage: false };
      const i = indexOf(event.planId);
      const existing = i >= 0 ? items[i] : undefined;
      if (existing && existing.kind === "task_plan") {
        return { items: replaceAt(i, { ...existing, tasks: event.tasks }), missedMessage: false };
      }
      return { items: [...items, { kind: "task_plan", id: event.planId, tasks: event.tasks }], missedMessage: false };
    }
  }
}

/** Coalesce consecutive `MessageDelta` events of the same message/channel before reducing a frame batch. */
export function reduceTimelineBatch(
  items: ChatItem[],
  events: readonly AgentEventEnvelope[],
  makeLocalId: (prefix: string) => string,
): ReduceResult {
  if (events.length === 0) return { items, missedMessage: false };
  let cur = items;
  let missedMessage = false;
  let i = 0;
  while (i < events.length) {
    const env = events[i]!;
    if (env.event.kind === "MessageDelta") {
      const { messageId, channel } = env.event;
      let text = env.event.text;
      let lastTs = env.ts;
      let j = i + 1;
      while (j < events.length) {
        const next = events[j]!;
        if (
          next.event.kind === "MessageDelta" &&
          next.event.messageId === messageId &&
          next.event.channel === channel
        ) {
          text += next.event.text;
          lastTs = next.ts;
          j++;
        } else {
          break;
        }
      }
      const coalesced: AgentEventEnvelope =
        j === i + 1 ? env : { ...env, ts: lastTs, event: { kind: "MessageDelta", messageId, channel, text } };
      const res = reduceTimeline(cur, coalesced, makeLocalId);
      cur = res.items;
      if (res.missedMessage) missedMessage = true;
      i = j;
    } else {
      const res = reduceTimeline(cur, env, makeLocalId);
      cur = res.items;
      if (res.missedMessage) missedMessage = true;
      i++;
    }
  }
  return { items: cur, missedMessage };
}

/** Whether `item` has an authoritative backend id stored in SQLite (not live-only or client-synthetic). */
function isBackendPersisted(item: ChatItem): boolean {
  if (item.kind === "permission") return false;
  if ((item.kind === "text" || item.kind === "thinking") && item.streaming) return false;
  if (item.kind === "user" && item.id.startsWith("user-")) return false;
  if (item.kind === "turn" && item.id.startsWith("turn-")) return false;
  if (item.kind === "error" && item.id.startsWith("err-")) return false;
  return true;
}

function userKey(text: string, attachmentCount: number): string {
  return `${attachmentCount}:${text}`;
}

function isEquivalentSynthetic(prev: ChatItem, next: ChatItem): boolean {
  if (prev.kind === "turn" && next.kind === "turn" && prev.id.startsWith("turn-")) {
    return prev.durationMs === next.durationMs && sameValue(prev.usage, next.usage);
  }
  if (prev.kind === "error" && next.kind === "error" && prev.id.startsWith("err-")) {
    return prev.message === next.message && prev.issue === next.issue;
  }
  return false;
}

/** Reuse previous item object references wherever nothing changed so React memo rows don't re-render or flicker. */
function stabilizeItems(prev: ChatItem[], next: ChatItem[]): ChatItem[] {
  if (prev.length === 0) return next;
  const prevById = new Map<string, ChatItem>();
  for (const item of prev) prevById.set(item.id, item);

  let allSame = prev.length === next.length;
  const out = next.map((item, i) => {
    const atSame = prev[i];
    if (atSame && (sameValue(atSame, item) || isEquivalentSynthetic(atSame, item))) {
      return atSame;
    }
    const byId = prevById.get(item.id);
    if (byId && sameValue(byId, item)) {
      allSame = false;
      return byId;
    }
    allSame = false;
    return item;
  });
  return allSame ? prev : out;
}

/**
 * Reconciles a freshly fetched SQLite `persisted` timeline with:
 * - `snapshotBeforeLoad`: timeline right when `load()` started (for live-only tail items: streaming text, pending perms),
 * - `inFlightEvents`: events that arrived while `get_thread_history` was in flight,
 * - `currentItemsAfterLoad`: current items when `load()` resolved (to preserve optimistic `user-` sends and item refs).
 */
export function mergeRefreshedHistory(
  persisted: ChatItem[],
  snapshotBeforeLoad: ChatItem[],
  inFlightEvents: readonly AgentEventEnvelope[],
  currentItemsAfterLoad: ChatItem[],
  makeLocalId: (prefix: string) => string,
): ChatItem[] {
  let merged: ChatItem[] = persisted.slice();

  // 1. Carry forward live-only tail items (streaming text/thinking, pending permissions) from `snapshotBeforeLoad`
  //    only when the host DB has NOT moved past the last backend-persisted item we already had.
  if (snapshotBeforeLoad.length > 0) {
    let lastPersistedIdx = -1;
    for (let i = snapshotBeforeLoad.length - 1; i >= 0; i--) {
      if (isBackendPersisted(snapshotBeforeLoad[i]!)) {
        lastPersistedIdx = i;
        break;
      }
    }
    const lastBase = lastPersistedIdx >= 0 ? snapshotBeforeLoad[lastPersistedIdx] : undefined;
    const lastDb = persisted[persisted.length - 1];
    const sameTail =
      lastBase === undefined
        ? persisted.length === 0
        : lastDb !== undefined &&
          lastDb.id === lastBase.id &&
          (lastBase.kind !== "tool" || (lastDb.kind === "tool" && lastDb.status === lastBase.status));

    if (sameTail) {
      const persistedIds = new Set(persisted.map((it) => it.id));
      for (let i = lastPersistedIdx + 1; i < snapshotBeforeLoad.length; i++) {
        const it = snapshotBeforeLoad[i]!;
        if (persistedIds.has(it.id)) continue;
        if ((it.kind === "text" || it.kind === "thinking") && it.streaming) {
          merged.push(it);
        } else if (it.kind === "permission" && it.state === "pending") {
          merged.push(it);
        }
      }
    }
  }

  // 2. Replay every event received while the history RPC was in flight.
  for (const env of inFlightEvents) {
    merged = reduceTimeline(merged, env, makeLocalId).items;
  }

  // 3. Preserve any optimistic `user-` bubble whose `send_message` RPC has not been persisted on the host yet.
  const optimistic = currentItemsAfterLoad.filter(
    (it): it is Extract<ChatItem, { kind: "user" }> => it.kind === "user" && it.id.startsWith("user-"),
  );
  if (optimistic.length > 0) {
    const prevPersistedUsers = new Map<string, number>();
    for (const it of snapshotBeforeLoad) {
      if (it.kind === "user" && !it.id.startsWith("user-")) {
        const key = userKey(it.text, it.attachments.length);
        prevPersistedUsers.set(key, (prevPersistedUsers.get(key) ?? 0) + 1);
      }
    }
    const mergedPersistedUsers = new Map<string, number>();
    for (const it of merged) {
      if (it.kind === "user" && !it.id.startsWith("user-")) {
        const key = userKey(it.text, it.attachments.length);
        mergedPersistedUsers.set(key, (mergedPersistedUsers.get(key) ?? 0) + 1);
      }
    }
    const surplus = new Map<string, number>();
    for (const [key, count] of mergedPersistedUsers) {
      const extra = count - (prevPersistedUsers.get(key) ?? 0);
      if (extra > 0) surplus.set(key, extra);
    }
    for (const bubble of optimistic) {
      const key = userKey(bubble.text, bubble.attachments.length);
      const avail = surplus.get(key) ?? 0;
      if (avail > 0) {
        surplus.set(key, avail - 1);
      } else {
        merged = [...merged, bubble];
      }
    }
  }

  return stabilizeItems(currentItemsAfterLoad, merged);
}
