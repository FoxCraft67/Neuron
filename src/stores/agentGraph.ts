/**
 * Per-thread sub-agent graph state: persisted history (`get_thread_subagents`) merged with live
 * `agent://event` updates. Unlike `useActivity` (which prunes finished sub-agents from the dock after 3 s),
 * this store retains every sub-agent for the life of the chat so the "Agents" view works live and on reload.
 */
import { create } from "zustand";
import type { AgentEventEnvelope } from "@/bindings/AgentEventEnvelope";
import type { SubagentNode } from "@/bindings/SubagentNode";
import type { SubagentStatus } from "@/bindings/SubagentStatus";
import { ipc } from "@/lib/ipc";
import { STATUS } from "@/lib/status";

export interface ThreadAgentGraph {
  nodes: SubagentNode[];
  loaded: boolean;
  loading: boolean;
}

interface AgentGraphState {
  threads: Record<string, ThreadAgentGraph>;
  load: (threadId: string, force?: boolean) => Promise<void>;
  applyEvent: (envelope: AgentEventEnvelope) => void;
  forget: (threadId: string) => void;
}

export const EMPTY_GRAPH_NODES: SubagentNode[] = [];
const EMPTY_THREAD: ThreadAgentGraph = { nodes: EMPTY_GRAPH_NODES, loaded: false, loading: false };
const LAUNCHERS = new Set(["Agent", "Task"]);

function nonEmpty(value: unknown): string | null {
  return typeof value === "string" && value.trim().length > 0 ? value.trim() : null;
}

function mergeNode(prev: SubagentNode, next: SubagentNode): SubagentNode {
  return {
    id: prev.id,
    parentNodeId: next.parentNodeId ?? prev.parentNodeId,
    source: prev.source,
    agent: next.agent ?? prev.agent,
    model: next.model ?? prev.model,
    role: next.role || prev.role,
    subagentType: next.subagentType ?? prev.subagentType,
    status: next.status,
    prompt: next.prompt ?? prev.prompt,
    output: next.output ?? prev.output,
    command: next.command ?? prev.command,
    toolUses: next.toolUses ?? prev.toolUses,
    tokens: next.tokens ?? prev.tokens,
    lastTool: next.lastTool ?? prev.lastTool,
    messageCount: Math.max(prev.messageCount, next.messageCount),
    startedAt: Math.min(prev.startedAt, next.startedAt),
    endedAt: next.status === "running" ? null : (next.endedAt ?? prev.endedAt),
  };
}

function upsertNode(list: SubagentNode[], node: SubagentNode): SubagentNode[] {
  const index = list.findIndex((n) => n.id === node.id);
  if (index < 0) return [...list, node];
  const next = list.slice();
  next[index] = mergeNode(list[index]!, node);
  return next;
}

function mergeHistoryWithLive(persisted: SubagentNode[], live: SubagentNode[]): SubagentNode[] {
  if (live.length === 0) return persisted;
  let merged = persisted.slice();
  for (const node of live) {
    merged = upsertNode(merged, node);
  }
  merged.sort((a, b) => a.startedAt - b.startedAt);
  return merged;
}

export const useAgentGraph = create<AgentGraphState>((set, get) => ({
  threads: {},

  load: async (threadId, force = false) => {
    const current = get().threads[threadId];
    if (!force && (current?.loaded || current?.loading)) return;
    set((s) => ({
      threads: {
        ...s.threads,
        [threadId]: { ...(s.threads[threadId] ?? EMPTY_THREAD), loading: true },
      },
    }));
    try {
      const persisted = await ipc.threadSubagents(threadId);
      set((s) => {
        const cur = s.threads[threadId];
        const nodes = mergeHistoryWithLive(persisted, cur?.nodes ?? EMPTY_GRAPH_NODES);
        return {
          threads: {
            ...s.threads,
            [threadId]: { nodes, loaded: true, loading: false },
          },
        };
      });
    } catch {
      // Older paired host without `get_thread_subagents`: keep any live nodes received so far.
      set((s) => ({
        threads: {
          ...s.threads,
          [threadId]: { ...(s.threads[threadId] ?? EMPTY_THREAD), loaded: true, loading: false },
        },
      }));
    }
  },

  applyEvent: ({ threadId, ts, event }) => {
    switch (event.kind) {
      case "SubagentUpdate": {
        set((s) => {
          const cur = s.threads[threadId] ?? EMPTY_THREAD;
          const prev = cur.nodes.find((n) => n.id === event.toolCallId);
          // Ignore orphan finish events for sub-agents never seen (e.g. session cleanup with no prior start).
          if (
            !prev &&
            event.status !== "running" &&
            !event.description &&
            !event.subagentType &&
            !event.command &&
            !event.agent
          ) {
            return s;
          }
          const role =
            nonEmpty(event.description) ??
            prev?.role ??
            nonEmpty(event.subagentType) ??
            nonEmpty(event.command) ??
            nonEmpty(event.agent) ??
            "";
          const incoming: SubagentNode = {
            id: event.toolCallId,
            parentNodeId: event.parentNodeId ?? prev?.parentNodeId ?? null,
            source: prev?.source ?? event.source ?? "task",
            agent: event.agent ?? prev?.agent ?? null,
            model: event.model ?? prev?.model ?? null,
            role,
            subagentType: event.subagentType ?? prev?.subagentType ?? null,
            status: event.status,
            prompt: event.prompt ?? prev?.prompt ?? null,
            output: event.output ?? prev?.output ?? null,
            command: event.command ?? prev?.command ?? null,
            toolUses: event.toolUses ?? prev?.toolUses ?? null,
            tokens: event.tokens ?? prev?.tokens ?? null,
            lastTool: event.lastTool ?? prev?.lastTool ?? null,
            messageCount: Math.max(prev?.messageCount ?? 1, event.messageCount ?? 1),
            startedAt: prev?.startedAt ?? event.startedAt ?? ts,
            endedAt: event.status === "running" ? null : (event.endedAt ?? prev?.endedAt ?? ts),
          };
          const nodes = upsertNode(cur.nodes, incoming);
          return { threads: { ...s.threads, [threadId]: { ...cur, nodes } } };
        });
        return;
      }

      case "ToolCallStart": {
        set((s) => {
          const cur = s.threads[threadId];
          let nodes = cur?.nodes ?? EMPTY_GRAPH_NODES;
          let changed = false;

          if (event.parentToolCallId) {
            const pIdx = nodes.findIndex((n) => n.id === event.parentToolCallId);
            if (pIdx >= 0 && nodes[pIdx]!.lastTool !== event.name) {
              nodes = nodes.slice();
              nodes[pIdx] = { ...nodes[pIdx]!, lastTool: event.name };
              changed = true;
            }
          }

          if (LAUNCHERS.has(event.name) && !nodes.some((n) => n.id === event.toolCallId)) {
            const input = (event.input && typeof event.input === "object"
              ? event.input
              : {}) as Record<string, unknown>;
            const subagentType = nonEmpty(input.subagent_type);
            const role = nonEmpty(input.description) ?? nonEmpty(input.name) ?? subagentType ?? event.name;
            nodes = upsertNode(nodes, {
              id: event.toolCallId,
              parentNodeId: event.parentToolCallId,
              source: "task",
              agent: "claude",
              model: nonEmpty(input.model),
              role,
              subagentType,
              status: "running",
              prompt: nonEmpty(input.prompt),
              output: null,
              command: null,
              toolUses: null,
              tokens: null,
              lastTool: null,
              messageCount: 1,
              startedAt: ts,
              endedAt: null,
            });
            changed = true;
          }

          if (!changed) return s;
          return { threads: { ...s.threads, [threadId]: { ...(cur ?? EMPTY_THREAD), nodes } } };
        });
        return;
      }

      case "ToolCallResult": {
        if (event.status === "background") return;
        set((s) => {
          const cur = s.threads[threadId];
          if (!cur) return s;
          const idx = cur.nodes.findIndex((n) => n.id === event.toolCallId);
          if (idx < 0) return s;
          const prev = cur.nodes[idx]!;
          if (prev.source !== "task") return s;
          const nextStatus: SubagentStatus =
            prev.status === "running" ? (event.isError ? "failed" : "completed") : prev.status;
          const nextOutput = event.output.trim() ? event.output : prev.output;
          const nextEnded = prev.endedAt ?? ts;
          if (prev.status === nextStatus && prev.output === nextOutput && prev.endedAt === nextEnded) return s;
          const nodes = cur.nodes.slice();
          nodes[idx] = { ...prev, status: nextStatus, output: nextOutput, endedAt: nextEnded };
          return { threads: { ...s.threads, [threadId]: { ...cur, nodes } } };
        });
        return;
      }

      case "ThreadStatusChanged": {
        if (STATUS[event.status].active) return;
        set((s) => {
          const cur = s.threads[threadId];
          if (!cur || !cur.nodes.some((n) => n.status === "running")) return s;
          const finalStatus: SubagentStatus =
            event.status === "error" || event.status === "cancelled" ? "failed" : "completed";
          const nodes = cur.nodes.map((n) =>
            n.status === "running" ? { ...n, status: finalStatus, endedAt: ts } : n,
          );
          return { threads: { ...s.threads, [threadId]: { ...cur, nodes } } };
        });
        return;
      }

      default:
        return;
    }
  },

  forget: (threadId) =>
    set((s) => {
      if (!(threadId in s.threads)) return s;
      const threads = { ...s.threads };
      delete threads[threadId];
      return { threads };
    }),
}));
