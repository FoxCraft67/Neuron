/**
 * Pure reducer & subagent completion rules shared by `useAgentGraph` and `useActivity`.
 *
 * Kept free of Tauri/zustand imports so async Antigravity subagents (`invoke_subagent`) vs legacy
 * sync Claude `Agent`/`Task` subagents can be verified directly with `node --test`.
 */
import type { AgentEventEnvelope } from "../bindings/AgentEventEnvelope.ts";
import type { SubagentNode } from "../bindings/SubagentNode.ts";
import type { SubagentSource } from "../bindings/SubagentSource.ts";
import type { SubagentStatus } from "../bindings/SubagentStatus.ts";
import { isActiveStatus } from "./liveAttention.ts";

const LAUNCHERS = new Set(["Agent", "Task"]);

function nonEmpty(value: unknown): string | null {
  return typeof value === "string" && value.trim().length > 0 ? value.trim() : null;
}

/**
 * Only legacy synchronous Claude `Agent`/`Task` tool calls finish when their `ToolCallResult` arrives.
 * Background `command`/`process` subagents and Antigravity's asynchronous `invoke_subagent` return an
 * immediate tool result while continuing to run, so they wait for their own terminal `SubagentUpdate`.
 */
export function shouldCloseSubagentOnToolResult(source: SubagentSource, agent: string | null): boolean {
  return source === "task" && (agent === null || agent === "claude");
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

export function mergeHistoryWithLive(persisted: SubagentNode[], live: SubagentNode[]): SubagentNode[] {
  if (live.length === 0) return persisted;
  let merged = persisted.slice();
  for (const node of live) {
    merged = upsertNode(merged, node);
  }
  merged.sort((a, b) => a.startedAt - b.startedAt);
  return merged;
}

export function reduceGraphEvent(nodes: SubagentNode[], { ts, event }: AgentEventEnvelope): SubagentNode[] {
  switch (event.kind) {
    case "SubagentUpdate": {
      const prev = nodes.find((n) => n.id === event.toolCallId);
      // Ignore orphan finish events for sub-agents never seen (e.g. session cleanup with no prior start).
      if (
        !prev &&
        event.status !== "running" &&
        !event.description &&
        !event.subagentType &&
        !event.command &&
        !event.agent
      ) {
        return nodes;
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
      return upsertNode(nodes, incoming);
    }

    case "ToolCallStart": {
      let next = nodes;
      let changed = false;

      if (event.parentToolCallId) {
        const pIdx = next.findIndex((n) => n.id === event.parentToolCallId);
        if (pIdx >= 0 && next[pIdx]!.lastTool !== event.name) {
          next = next.slice();
          next[pIdx] = { ...next[pIdx]!, lastTool: event.name };
          changed = true;
        }
      }

      if (LAUNCHERS.has(event.name) && !next.some((n) => n.id === event.toolCallId)) {
        const input = (event.input && typeof event.input === "object" ? event.input : {}) as Record<string, unknown>;
        const subagentType = nonEmpty(input.subagent_type);
        const role = nonEmpty(input.description) ?? nonEmpty(input.name) ?? subagentType ?? event.name;
        next = upsertNode(next, {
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

      return changed ? next : nodes;
    }

    case "ToolCallResult": {
      if (event.status === "background") return nodes;
      const idx = nodes.findIndex((n) => n.id === event.toolCallId);
      if (idx < 0) return nodes;
      const prev = nodes[idx]!;
      if (!shouldCloseSubagentOnToolResult(prev.source, prev.agent)) return nodes;
      const nextStatus: SubagentStatus =
        prev.status === "running" ? (event.isError ? "failed" : "completed") : prev.status;
      const nextOutput = event.output.trim() ? event.output : prev.output;
      const nextEnded = prev.endedAt ?? ts;
      if (prev.status === nextStatus && prev.output === nextOutput && prev.endedAt === nextEnded) return nodes;
      const next = nodes.slice();
      next[idx] = { ...prev, status: nextStatus, output: nextOutput, endedAt: nextEnded };
      return next;
    }

    case "ThreadStatusChanged": {
      if (isActiveStatus(event.status)) return nodes;
      if (!nodes.some((n) => n.status === "running")) return nodes;
      const finalStatus: SubagentStatus =
        event.status === "error" || event.status === "cancelled" ? "failed" : "completed";
      return nodes.map((n) => (n.status === "running" ? { ...n, status: finalStatus, endedAt: ts } : n));
    }

    default:
      return nodes;
  }
}
