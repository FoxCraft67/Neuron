/**
 * Per-thread sub-agent graph state: persisted history (`get_thread_subagents`) merged with live
 * `agent://event` updates. Unlike `useActivity` (which prunes finished sub-agents from the dock after 3 s),
 * this store retains every sub-agent for the life of the chat so the "Agents" view works live and on reload.
 */
import { create } from "zustand";
import type { AgentEventEnvelope } from "@/bindings/AgentEventEnvelope";
import type { SubagentNode } from "@/bindings/SubagentNode";
import { deviceOfThread } from "@/lib/deviceRouting";
import { ipc } from "@/lib/ipc";
import { keepIfSame } from "@/lib/sameValue";
import { statusMeta } from "@/lib/status";
import { useLive } from "@/stores/live";
import { useUi } from "@/stores/ui";
import { mergeHistoryWithLive, reduceGraphEvent } from "./agentGraphReducer";
import { MAX_CACHED_THREADS, dropLru, pickLruEvictions, touchLru } from "./threadLru";

export interface ThreadAgentGraph {
  nodes: SubagentNode[];
  loaded: boolean;
  loading: boolean;
}

interface AgentGraphState {
  threads: Record<string, ThreadAgentGraph>;
  load: (threadId: string, force?: boolean) => Promise<void>;
  applyEvent: (envelope: AgentEventEnvelope) => void;
  resyncThreads: (threadIds: readonly string[], focusedThreadId: string | null) => void;
  resyncDevice: (device: string, focusedThreadId: string | null) => void;
  resyncAllRemote: (focusedThreadId: string | null) => void;
  forget: (threadId: string) => void;
}

export const EMPTY_GRAPH_NODES: SubagentNode[] = [];
const EMPTY_THREAD: ThreadAgentGraph = { nodes: EMPTY_GRAPH_NODES, loaded: false, loading: false };

const loadSeqs = new Map<string, number>();
const inFlightLoads = new Map<string, Map<number, AgentEventEnvelope[]>>();
const lruOrder: string[] = [];

export const useAgentGraph = create<AgentGraphState>((set, get) => {
  const evictStaleGraphs = (keepId: string) => {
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
      loadSeqs.set(id, (loadSeqs.get(id) ?? 0) + 1);
    }
    set((s) => {
      let next: Record<string, ThreadAgentGraph> | null = null;
      for (const id of evicted) {
        if (id in (next ?? s.threads)) {
          next ??= { ...s.threads };
          delete next[id];
        }
      }
      return next ? { threads: next } : s;
    });
  };
  const resyncIds = (ids: readonly string[], focusedThreadId: string | null) => {
    const state = get();
    for (const id of ids) {
      const cur = state.threads[id];
      if (!cur) continue;
      if (id === focusedThreadId) {
        void state.load(id, true);
      } else if (cur.loaded || cur.loading) {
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
        evictStaleGraphs(threadId);
        return;
      }
      const seq = (loadSeqs.get(threadId) ?? 0) + 1;
      loadSeqs.set(threadId, seq);
      const wasLoaded = current?.loaded ?? false;
      const eventsBuf: AgentEventEnvelope[] = [];
      let map = inFlightLoads.get(threadId);
      if (!map) {
        map = new Map();
        inFlightLoads.set(threadId, map);
      }
      map.set(seq, eventsBuf);

      set((s) => ({
        threads: {
          ...s.threads,
          [threadId]: { ...(s.threads[threadId] ?? EMPTY_THREAD), loading: true },
        },
      }));
      try {
        const persisted = await ipc.threadSubagents(threadId);
        if (loadSeqs.get(threadId) !== seq) return;
        set((s) => {
          const cur = s.threads[threadId];
          if (!cur) return s;
          // On background refresh (`wasLoaded`), authoritative DB rows replace stale pre-disconnect running nodes,
          // then any live events received while the RPC was in flight are replayed on top.
          let raw = wasLoaded ? persisted : mergeHistoryWithLive(persisted, cur.nodes);
          for (const env of eventsBuf) {
            raw = reduceGraphEvent(raw, env);
          }
          const nodes = keepIfSame(cur.nodes, raw);
          return {
            threads: {
              ...s.threads,
              [threadId]: { nodes, loaded: true, loading: false },
            },
          };
        });
        evictStaleGraphs(threadId);
      } catch {
        if (loadSeqs.get(threadId) !== seq) return;
        // Older paired host without `get_thread_subagents`: keep any live nodes received so far.
        set((s) => {
          const cur = s.threads[threadId];
          if (!cur) return s;
          return {
            threads: {
              ...s.threads,
              [threadId]: { ...cur, loaded: true, loading: false },
            },
          };
        });
      } finally {
        const loads = inFlightLoads.get(threadId);
        if (loads) {
          loads.delete(seq);
          if (loads.size === 0) inFlightLoads.delete(threadId);
        }
      }
    },

    applyEvent: (envelope) => {
      const { threadId, event } = envelope;
      if (
        event.kind !== "SubagentUpdate" &&
        event.kind !== "ToolCallStart" &&
        event.kind !== "ToolCallResult" &&
        event.kind !== "ThreadStatusChanged"
      ) {
        return;
      }
      const loads = inFlightLoads.get(threadId);
      if (loads) {
        for (const buf of loads.values()) buf.push(envelope);
      }
      set((s) => {
        const cur = s.threads[threadId];
        if (!cur && event.kind !== "SubagentUpdate" && event.kind !== "ToolCallStart") return s;
        const base = cur ?? EMPTY_THREAD;
        const nextNodes = reduceGraphEvent(base.nodes, envelope);
        if (nextNodes === base.nodes) return s;
        return { threads: { ...s.threads, [threadId]: { ...base, nodes: nextNodes } } };
      });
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
      inFlightLoads.delete(threadId);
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
