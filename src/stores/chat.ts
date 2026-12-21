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
import { t } from "@/i18n";
import { deviceOfThread } from "@/lib/deviceRouting";
import { nextFrame } from "@/lib/frame";
import { ipc, ipcErrorMessage } from "@/lib/ipc";
import { statusMeta } from "@/lib/status";
import { useLive } from "@/stores/live";
import { toast } from "@/stores/toast";
import { useUi } from "@/stores/ui";
import { mergeRefreshedHistory, reduceTimelineBatch } from "./chatTimeline";
import { MAX_CACHED_THREADS, dropLru, pickLruEvictions, touchLru } from "./threadLru";

export interface ChatThread {
  items: ChatItem[];
  loaded: boolean;
  loading: boolean;
  error: string | null;
}

interface ChatState {
  threads: Record<string, ChatThread>;
  /** Load history once (no-op when already loaded or loading, unless `force` is true). */
  load: (threadId: string, force?: boolean) => Promise<void>;
  send: (threadId: string, text: string, attachments?: Attachment[]) => Promise<boolean>;
  respondPermission: (
    threadId: string,
    requestId: string,
    allow: boolean,
    mode?: string | null,
    answers?: Record<string, string> | null,
  ) => Promise<boolean>;
  stop: (threadId: string) => Promise<void>;
  /** Called by the agent-event bridge for every event. */
  enqueue: (envelope: AgentEventEnvelope) => void;
  /**
   * Mobile opened an already-active remote chat whose earlier `MessageDelta`s may have been dropped
   * before `subscribe_events` took effect: do one silent history refresh when the current block/turn ends.
   */
  markMidStreamJoin: (threadId: string) => void;
  /** Re-sync specific threads (reload the open one silently, drop cached timelines of background ones). */
  resyncThreads: (threadIds: readonly string[], focusedThreadId: string | null) => void;
  /** Re-sync cached timelines belonging to a paired host (after reconnect or event-stream lag). */
  resyncDevice: (device: string, focusedThreadId: string | null) => void;
  /** Re-sync every cached remote timeline (e.g. mobile returning from background). */
  resyncAllRemote: (focusedThreadId: string | null) => void;
  /** Drop a deleted or stale chat's timeline. */
  forget: (threadId: string) => void;
}

const EMPTY: ChatThread = { items: [], loaded: false, loading: false, error: null };
/** Coalesce redundant forced refreshes triggered back-to-back (e.g. reconnect + visibilitychange) when no events arrived since. */
const REFRESH_COALESCE_MS = 400;

let localSeq = 0;
const localId = (prefix: string) => `${prefix}-${Date.now().toString(36)}-${(localSeq++).toString(36)}`;

// ---- per-frame batching & in-flight refresh tracking ------------------------------------------
const queue = new Map<string, AgentEventEnvelope[]>();
let frame: (() => void) | null = null;

interface ActiveLoad {
  seq: number;
  startedAt: number;
  events: AgentEventEnvelope[];
  promise: Promise<void>;
}

const loadSeqs = new Map<string, number>();
const inFlightLoads = new Map<string, Map<number, ActiveLoad>>();
const midStreamJoins = new Set<string>();
const lruOrder: string[] = [];

export const useChat = create<ChatState>((set, get) => {
  const patch = (threadId: string, fn: (t: ChatThread) => ChatThread) =>
    set((s) => ({ threads: { ...s.threads, [threadId]: fn(s.threads[threadId] ?? EMPTY) } }));

  const evictStaleThreads = (keepId: string) => {
    const focused = useUi.getState().focusedThreadId;
    const liveThreads = useLive.getState().threads;
    const evicted = pickLruEvictions(
      lruOrder,
      MAX_CACHED_THREADS,
      (id) =>
        id === keepId ||
        id === focused ||
        inFlightLoads.has(id) ||
        Boolean(liveThreads[id] && statusMeta(liveThreads[id].status).active),
    );
    if (evicted.length === 0) return;
    for (const id of evicted) {
      dropLru(lruOrder, id);
      queue.delete(id);
      midStreamJoins.delete(id);
      loadSeqs.set(id, (loadSeqs.get(id) ?? 0) + 1);
    }
    set((s) => {
      let next: Record<string, ChatThread> | null = null;
      for (const id of evicted) {
        if (id in (next ?? s.threads)) {
          next ??= { ...s.threads };
          delete next[id];
        }
      }
      return next ? { threads: next } : s;
    });
  };

  const flush = () => {
    frame = null;
    if (queue.size === 0) return;
    const pending = new Map(queue);
    queue.clear();
    const resyncNeeded: string[] = [];

    set((s) => {
      let threads: Record<string, ChatThread> | null = null;
      for (const [threadId, events] of pending) {
        const t = (threads ?? s.threads)[threadId];
        if (!t?.loaded) continue;
        const res = reduceTimelineBatch(t.items, events, localId);
        let needsResync = res.missedMessage;
        if (midStreamJoins.has(threadId)) {
          for (const e of events) {
            if (
              e.event.kind === "MessageCompleted" ||
              (e.event.kind === "ThreadStatusChanged" && !statusMeta(e.event.status).active)
            ) {
              midStreamJoins.delete(threadId);
              needsResync = true;
              break;
            }
          }
        }
        if (needsResync) resyncNeeded.push(threadId);
        if (res.items !== t.items) {
          threads ??= { ...s.threads };
          threads[threadId] = { ...t, items: res.items };
        }
      }
      return threads ? { threads } : s;
    });

    if (resyncNeeded.length > 0) {
      get().resyncThreads(resyncNeeded, useUi.getState().focusedThreadId);
    }
  };

  const resyncIds = (ids: readonly string[], focusedThreadId: string | null) => {
    const state = get();
    for (const id of ids) {
      const t = state.threads[id];
      if (!t) continue;
      if (id === focusedThreadId) {
        void state.load(id, true);
      } else if (t.loaded || t.loading) {
        state.forget(id);
      }
    }
  };

  return {
    threads: {},

    load: async (threadId, force = false) => {
      touchLru(lruOrder, threadId);
      const current = get().threads[threadId];
      if (!force && (current?.loaded || current?.loading)) {
        evictStaleThreads(threadId);
        return;
      }

      const existingLoads = inFlightLoads.get(threadId);
      if (force && existingLoads && existingLoads.size > 0) {
        const latestSeq = loadSeqs.get(threadId);
        const latest = latestSeq !== undefined ? existingLoads.get(latestSeq) : undefined;
        if (latest && latest.events.length === 0 && Date.now() - latest.startedAt < REFRESH_COALESCE_MS) {
          return latest.promise;
        }
      }

      const seq = (loadSeqs.get(threadId) ?? 0) + 1;
      loadSeqs.set(threadId, seq);

      // Snapshot timeline right before the RPC (folding any un-flushed frame-queued events into it) so live-only
      // tail items (streaming text, pending permissions) stay intact without duplicating events arriving during RPC.
      let snapshotBeforeLoad: ChatItem[] = [];
      if (current?.loaded) {
        snapshotBeforeLoad = current.items;
        const queuedBefore = queue.get(threadId);
        if (queuedBefore) {
          snapshotBeforeLoad = reduceTimelineBatch(snapshotBeforeLoad, queuedBefore, localId).items;
        }
      }

      patch(threadId, (t) => ({ ...t, loading: true, error: t.loaded ? t.error : null }));

      const eventsBuf: AgentEventEnvelope[] = [];
      let resolveDone!: () => void;
      const promise = new Promise<void>((resolve) => {
        resolveDone = resolve;
      });
      const entry: ActiveLoad = { seq, startedAt: Date.now(), events: eventsBuf, promise };
      let map = inFlightLoads.get(threadId);
      if (!map) {
        map = new Map();
        inFlightLoads.set(threadId, map);
      }
      map.set(seq, entry);

      try {
        const persisted = await ipc.threadHistory(threadId);
        // Drop result if forgotten or superseded by a newer load.
        if (loadSeqs.get(threadId) !== seq) return;
        const latest = get().threads[threadId];
        if (!latest) return;
        // Every event queued before `t=0` is in `snapshotBeforeLoad`; every event queued since is in `eventsBuf`.
        // Clearing `queue` here prevents `flush()` from re-applying buffered in-flight deltas a second time.
        queue.delete(threadId);
        const merged = mergeRefreshedHistory(persisted, snapshotBeforeLoad, eventsBuf, latest.items, localId);
        patch(threadId, () => ({ items: merged, loaded: true, loading: false, error: null }));
        evictStaleThreads(threadId);
      } catch (err) {
        if (loadSeqs.get(threadId) !== seq) return;
        patch(threadId, (t) => ({
          ...t,
          loading: false,
          // Keep an already-loaded timeline visible on transient network failures during background refresh.
          error: t.loaded ? null : ipcErrorMessage(err),
        }));
      } finally {
        const loads = inFlightLoads.get(threadId);
        if (loads) {
          loads.delete(seq);
          if (loads.size === 0) inFlightLoads.delete(threadId);
        }
        resolveDone();
      }
    },

    send: async (threadId, text, attachments = []) => {
      const trimmed = text.trim();
      if (!trimmed && attachments.length === 0) return false;
      const optimisticId = localId("user");
      patch(threadId, (t) => ({
        ...t,
        items: [...t.items, { kind: "user", id: optimisticId, text: trimmed, ts: Date.now(), attachments, from: null }],
      }));
      try {
        await ipc.sendMessage(threadId, trimmed, attachments);
        return true;
      } catch (err) {
        const message = ipcErrorMessage(err);
        // Remove the failed optimistic bubble so `Composer` restoring the draft doesn't leave a ghost item
        // that `mergeRefreshedHistory` would keep re-appending to the bottom of the timeline.
        patch(threadId, (t) => ({
          ...t,
          items: [
            ...t.items.filter((it) => it.id !== optimisticId),
            { kind: "error", id: localId("err"), message, issue: null },
          ],
        }));
        return false;
      }
    },

    respondPermission: async (threadId, requestId, allow, mode = null, answers = null) => {
      const setState = (state: "pending" | "allowed" | "denied") =>
        patch(threadId, (t) => ({
          ...t,
          items: t.items.map((it) => (it.kind === "permission" && it.id === requestId ? { ...it, state } : it)),
        }));
      try {
        await ipc.respondPermission(threadId, requestId, allow, mode, answers);
        setState(allow ? "allowed" : "denied");
        return true;
      } catch (err) {
        const isExpired =
          typeof err === "object" && err !== null && (err as { kind?: unknown }).kind === "not_found";
        setState(isExpired ? "denied" : "pending");
        toast({ tone: "danger", title: t("chat.answerFailed"), description: ipcErrorMessage(err) });
        return isExpired;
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
      const tid = envelope.threadId;
      const t = get().threads[tid];
      if (!t || (!t.loaded && !t.loading)) return; // nobody displays this thread yet
      const loads = inFlightLoads.get(tid);
      if (loads) {
        for (const active of loads.values()) active.events.push(envelope);
      }
      if (!t.loaded) return; // initial load replays from `inFlightLoads` once history arrives
      const list = queue.get(tid);
      if (list) list.push(envelope);
      else queue.set(tid, [envelope]);
      if (frame === null) frame = nextFrame(flush);
    },

    markMidStreamJoin: (threadId) => {
      midStreamJoins.add(threadId);
    },

    resyncThreads: (threadIds, focusedThreadId) => {
      if (threadIds.length === 0) return;
      resyncIds(threadIds, focusedThreadId);
    },

    resyncDevice: (device, focusedThreadId) => {
      const ids = Object.keys(get().threads).filter((id) => deviceOfThread(id) === device);
      if (ids.length > 0) resyncIds(ids, focusedThreadId);
    },

    resyncAllRemote: (focusedThreadId) => {
      const ids = Object.keys(get().threads).filter((id) => deviceOfThread(id) !== null);
      if (ids.length > 0) resyncIds(ids, focusedThreadId);
    },

    forget: (threadId) => {
      dropLru(lruOrder, threadId);
      queue.delete(threadId);
      inFlightLoads.delete(threadId);
      midStreamJoins.delete(threadId);
      loadSeqs.set(threadId, (loadSeqs.get(threadId) ?? 0) + 1);
      set((s) => {
        if (!(threadId in s.threads)) return s;
        const threads = { ...s.threads };
        delete threads[threadId];
        return { threads };
      });
    },
  };
});
