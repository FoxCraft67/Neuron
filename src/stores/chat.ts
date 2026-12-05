/**
 * Chat timelines, one per thread, fed by history (`get_thread_history`) + live `agent://event`s.
 *
 * Performance: events are buffered and applied once per animation frame, so a fast token stream
 * produces at most ~60 store updates/s; only the thread being displayed re-renders, and within it
 * only the items whose object identity changed (ChatItem objects are replaced, never mutated).
 */
import { create } from "zustand";
import type { AgentEventEnvelope } from "@/bindings/AgentEventEnvelope";
import type { Attachment } from "@/bindings/Attachment";
import type { ChatItem } from "@/bindings/ChatItem";
import { nextFrame } from "@/lib/frame";
import { ipc, ipcErrorMessage } from "@/lib/ipc";
import { toast } from "@/stores/toast";
import { t } from "@/i18n";

export interface ChatThread {
  items: ChatItem[];
  loaded: boolean;
  loading: boolean;
  error: string | null;
}

interface ChatState {
  threads: Record<string, ChatThread>;
  /** Load history once (no-op when already loaded or loading). */
  load: (threadId: string, force?: boolean) => Promise<void>;
  send: (threadId: string, text: string, attachments?: Attachment[]) => Promise<boolean>;
  respondPermission: (
    threadId: string,
    requestId: string,
    allow: boolean,
    mode?: string | null,
    answers?: Record<string, string> | null,
  ) => Promise<void>;
  stop: (threadId: string) => Promise<void>;
  /** Called by the agent-event bridge for every event. */
  enqueue: (envelope: AgentEventEnvelope) => void;
  /** Drop a deleted chat's timeline. */
  forget: (threadId: string) => void;
}

const EMPTY: ChatThread = { items: [], loaded: false, loading: false, error: null };

let localSeq = 0;
const localId = (prefix: string) => `${prefix}-${Date.now().toString(36)}-${(localSeq++).toString(36)}`;

/** Apply one event to a timeline (pure). */
function reduce(items: ChatItem[], { ts, event }: AgentEventEnvelope): ChatItem[] {
  const indexOf = (id: string) => {
    for (let i = items.length - 1; i >= 0; i--) if (items[i]?.id === id) return i;
    return -1;
  };
  const replaceAt = (i: number, item: ChatItem) => {
    const next = items.slice();
    next[i] = item;
    return next;
  };
  const endStreaming = (list: ChatItem[]) =>
    list.map((it) => ((it.kind === "text" || it.kind === "thinking") && it.streaming ? { ...it, streaming: false } : it));

  switch (event.kind) {
    case "UserMessage": {
      if (indexOf(event.messageId) >= 0) return items;
      // Upgrade an optimistic bubble from `send()` on this device to the persisted id without duplicating it.
      for (let i = items.length - 1; i >= 0; i--) {
        const it = items[i];
        if (
          it?.kind === "user" &&
          it.id.startsWith("user-") &&
          it.text === event.text &&
          it.attachments.length === event.attachments.length
        ) {
          return replaceAt(i, {
            kind: "user",
            id: event.messageId,
            text: event.text,
            ts,
            // The sender's own copies: for a chat of another device, the event lists that device's paths.
            attachments: it.attachments,
            from: event.from ?? null,
          });
        }
      }
      return [
        ...endStreaming(items),
        { kind: "user", id: event.messageId, text: event.text, ts, attachments: event.attachments, from: event.from ?? null },
      ];
    }
    case "MessageDelta": {
      const i = indexOf(event.messageId);
      const existing = i >= 0 ? items[i] : undefined;
      if (existing && (existing.kind === "text" || existing.kind === "thinking")) {
        if (!existing.streaming) return items; // already persisted (history loaded after the stream)
        return replaceAt(i, { ...existing, text: existing.text + event.text });
      }
      const kind = event.channel === "thinking" ? "thinking" : "text";
      return [...items, { kind, id: event.messageId, text: event.text, streaming: true }];
    }
    case "MessageCompleted": {
      const i = indexOf(event.messageId);
      const it = items[i];
      if (!it || (it.kind !== "text" && it.kind !== "thinking") || !it.streaming) return items;
      return replaceAt(i, { ...it, streaming: false });
    }
    case "ToolCallStart": {
      if (indexOf(event.toolCallId) >= 0) return items;
      return [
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
      ];
    }
    case "ToolCallResult": {
      const i = indexOf(event.toolCallId);
      const it = items[i];
      if (!it || it.kind !== "tool") return items;
      const status = event.status ?? (event.isError ? "error" : "ok");
      const active = status === "running" || status === "background";
      return replaceAt(i, {
        ...it,
        status,
        output: event.output || it.output,
        endedAt: active ? null : ts,
        changes: event.changes.length > 0 ? event.changes : it.changes,
      });
    }
    case "TaskNotification":
      if (indexOf(event.messageId) >= 0) return items;
      return [
        ...endStreaming(items),
        { kind: "task_notification", id: event.messageId, status: event.status, summary: event.summary, ts },
      ];
    case "BackgroundTasksChanged":
      // Shown in ThreadHeader and DockCard via the live store.
      return items;
    case "ContextUsage":
      // Shown in ThreadHeader and DockCard via the live store.
      return items;
    case "PermissionRequest":
      if (indexOf(event.requestId) >= 0) return items;
      return [
        ...items,
        {
          kind: "permission",
          id: event.requestId,
          toolName: event.toolName,
          description: event.description,
          input: event.input,
          state: "pending",
        },
      ];
    case "PermissionResolved": {
      const i = indexOf(event.requestId);
      const it = items[i];
      if (!it || it.kind !== "permission") return items;
      const state = event.allow ? "allowed" : "denied";
      if (it.state === state) return items;
      return replaceAt(i, { ...it, state });
    }
    case "CommandOutput":
      if (indexOf(event.messageId) >= 0) return items;
      return [...endStreaming(items), { kind: "command", id: event.messageId, name: event.name, output: event.text }];
    case "TokenUsageUpdate": {
      // A local slash command (/usage, /context…) used no model: no end-of-turn marker (same rule as the backend).
      const d = event.delta;
      const free = d.input + d.output + d.cacheRead + d.cacheWrite === 0 && d.costUsd === 0;
      if (free && items[items.length - 1]?.kind === "command") return items;
      return [
        ...endStreaming(items),
        { kind: "turn", id: localId("turn"), usage: event.delta, durationMs: event.durationMs, ts },
      ];
    }
    case "ThreadError":
      return [...endStreaming(items), { kind: "error", id: localId("err"), message: event.message, issue: event.issue }];
    case "ThreadStatusChanged": {
      if (event.status === "done" || event.status === "error" || event.status === "cancelled") {
        // Unanswered permission cards can no longer be acted upon.
        const settled = items.map((it) =>
          it.kind === "permission" && it.state === "pending" ? { ...it, state: "denied" as const } : it,
        );
        return endStreaming(settled);
      }
      return items;
    }
    case "PermissionModeChanged":
      // Shown by the settings bar (live store).
      return items;
    case "TurnSummary":
      // Only used for the notification (useAgentEventBridge).
      return items;
    case "ThreadTitleChanged":
      // Handled by the live and nav stores.
      return items;
    case "SubagentUpdate":
      // Sub-agent progress is shown in the live dock; the chat timeline shows its tool calls.
      return items;
    case "TaskPlanUpdated": {
      if (!event.planId) return items;
      const i = indexOf(event.planId);
      const existing = i >= 0 ? items[i] : undefined;
      if (existing && existing.kind === "task_plan") {
        return replaceAt(i, { ...existing, tasks: event.tasks });
      }
      return [...items, { kind: "task_plan", id: event.planId, tasks: event.tasks }];
    }
  }
}

// ---- per-frame batching -----------------------------------------------------------------------
const queue = new Map<string, AgentEventEnvelope[]>();
let frame: (() => void) | null = null;

export const useChat = create<ChatState>((set, get) => {
  const patch = (threadId: string, fn: (t: ChatThread) => ChatThread) =>
    set((s) => ({ threads: { ...s.threads, [threadId]: fn(s.threads[threadId] ?? EMPTY) } }));

  const flush = () => {
    frame = null;
    if (queue.size === 0) return;
    const pending = new Map(queue);
    queue.clear();
    set((s) => {
      let threads: Record<string, ChatThread> | null = null;
      for (const [threadId, events] of pending) {
        const t = (threads ?? s.threads)[threadId];
        if (!t?.loaded) {
          // History still loading (another chat's events triggered this frame): `load` replays them once done.
          if (t?.loading) queue.set(threadId, events);
          continue;
        }
        let items = t.items;
        for (const e of events) items = reduce(items, e);
        if (items !== t.items) {
          threads ??= { ...s.threads };
          threads[threadId] = { ...t, items };
        }
      }
      return threads ? { threads } : s;
    });
  };

  return {
    threads: {},

    load: async (threadId, force = false) => {
      const current = get().threads[threadId];
      if (!force && (current?.loaded || current?.loading)) return;
      patch(threadId, (t) => ({ ...t, loading: true, error: null }));
      try {
        const items = await ipc.threadHistory(threadId);
        // Replay events that arrived during the load (dedup is handled by `reduce`).
        const buffered = queue.get(threadId) ?? [];
        queue.delete(threadId);
        patch(threadId, () => ({ items: buffered.reduce(reduce, items), loaded: true, loading: false, error: null }));
      } catch (err) {
        patch(threadId, (t) => ({ ...t, loading: false, error: ipcErrorMessage(err) }));
      }
    },

    send: async (threadId, text, attachments = []) => {
      const trimmed = text.trim();
      if (!trimmed && attachments.length === 0) return false;
      patch(threadId, (t) => ({
        ...t,
        items: [...t.items, { kind: "user", id: localId("user"), text: trimmed, ts: Date.now(), attachments, from: null }],
      }));
      try {
        await ipc.sendMessage(threadId, trimmed, attachments);
        return true;
      } catch (err) {
        const message = ipcErrorMessage(err);
        patch(threadId, (t) => ({ ...t, items: [...t.items, { kind: "error", id: localId("err"), message, issue: null }] }));
        return false;
      }
    },

    respondPermission: async (threadId, requestId, allow, mode = null, answers = null) => {
      const setState = (state: "pending" | "allowed" | "denied") =>
        patch(threadId, (t) => ({
          ...t,
          items: t.items.map((it) => (it.kind === "permission" && it.id === requestId ? { ...it, state } : it)),
        }));
      setState(allow ? "allowed" : "denied");
      try {
        await ipc.respondPermission(threadId, requestId, allow, mode, answers);
      } catch (err) {
        setState("denied");
        toast({ tone: "danger", title: t("chat.answerFailed"), description: ipcErrorMessage(err) });
      }
    },

    stop: async (threadId) => {
      try {
        await ipc.stopThread(threadId);
      } catch (err) {
        toast({ tone: "danger", title: t("chat.stopFailed"), description: ipcErrorMessage(err) });
      }
    },

    enqueue: (envelope) => {
      const t = get().threads[envelope.threadId];
      if (!t || (!t.loaded && !t.loading)) return; // nobody displays this thread yet
      const list = queue.get(envelope.threadId);
      if (list) list.push(envelope);
      else queue.set(envelope.threadId, [envelope]);
      if (t.loaded && frame === null) frame = nextFrame(flush);
    },

    forget: (threadId) => {
      queue.delete(threadId);
      set((s) => {
        if (!(threadId in s.threads)) return s;
        const threads = { ...s.threads };
        delete threads[threadId];
        return { threads };
      });
    },
  };
});

