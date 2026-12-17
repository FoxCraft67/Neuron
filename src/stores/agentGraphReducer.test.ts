import assert from "node:assert/strict";
import test from "node:test";
import type { AgentEventEnvelope } from "../bindings/AgentEventEnvelope.ts";
import type { SubagentNode } from "../bindings/SubagentNode.ts";
import { reduceGraphEvent, shouldCloseSubagentOnToolResult } from "./agentGraphReducer.ts";

function env(event: AgentEventEnvelope["event"], ts = 1000): AgentEventEnvelope {
  return { threadId: "t1", ts, event };
}

test("Antigravity invoke_subagent stays running after immediate ToolCallResult and finishes on SubagentUpdate", () => {
  let nodes: SubagentNode[] = [];
  // Antigravity launches an async subagent via invoke_subagent.
  nodes = reduceGraphEvent(
    nodes,
    env(
      {
        kind: "SubagentUpdate",
        toolCallId: "call_sub_1",
        status: "running",
        description: "Rust Backend Auditor",
        subagentType: "research",
        toolUses: null,
        tokens: null,
        lastTool: null,
        source: "task",
        agent: "antigravity",
        model: null,
        command: null,
        pid: null,
        prompt: "Audit backend",
        output: null,
        parentToolCallId: null,
        parentNodeId: null,
        messageCount: 1,
        startedAt: 100,
        endedAt: null,
      },
      100,
    ),
  );
  assert.equal(nodes.length, 1);
  assert.equal(nodes[0]!.status, "running");

  // ACP tool_call_update returns immediately with the conversationId while the subagent keeps running.
  nodes = reduceGraphEvent(
    nodes,
    env(
      {
        kind: "ToolCallResult",
        toolCallId: "call_sub_1",
        output: "Subagent started with conversationId: conv-123",
        isError: false,
        status: "ok",
        changes: [],
      },
      150,
    ),
  );
  assert.equal(nodes[0]!.status, "running");
  assert.equal(nodes[0]!.endedAt, null);

  // Explicit terminal SubagentUpdate marks it completed.
  nodes = reduceGraphEvent(
    nodes,
    env(
      {
        kind: "SubagentUpdate",
        toolCallId: "call_sub_1",
        status: "completed",
        description: null,
        subagentType: null,
        toolUses: null,
        tokens: null,
        lastTool: null,
        source: "task",
        agent: "antigravity",
        model: null,
        command: null,
        pid: null,
        prompt: null,
        output: "Audit finished",
        parentToolCallId: null,
        parentNodeId: null,
        messageCount: 2,
        startedAt: null,
        endedAt: 500,
      },
      500,
    ),
  );
  assert.equal(nodes[0]!.status, "completed");
  assert.equal(nodes[0]!.endedAt, 500);
  assert.equal(nodes[0]!.output, "Audit finished");
});

test("Legacy sync Claude Task subagent closes when ToolCallResult arrives", () => {
  let nodes: SubagentNode[] = [];
  nodes = reduceGraphEvent(
    nodes,
    env(
      {
        kind: "ToolCallStart",
        toolCallId: "claude_task_1",
        name: "Agent",
        input: { description: "Explore repo", subagent_type: "Explore", prompt: "Find files" },
        activity: "Explore repo",
        parentToolCallId: null,
      },
      100,
    ),
  );
  assert.equal(nodes.length, 1);
  assert.equal(nodes[0]!.status, "running");
  assert.equal(nodes[0]!.agent, "claude");

  nodes = reduceGraphEvent(
    nodes,
    env(
      {
        kind: "ToolCallResult",
        toolCallId: "claude_task_1",
        output: "Found 3 files",
        isError: false,
        status: "ok",
        changes: [],
      },
      300,
    ),
  );
  assert.equal(nodes[0]!.status, "completed");
  assert.equal(nodes[0]!.endedAt, 300);
  assert.equal(nodes[0]!.output, "Found 3 files");
});

test("shouldCloseSubagentOnToolResult discriminates async providers vs sync Claude tasks", () => {
  assert.equal(shouldCloseSubagentOnToolResult("task", null), true);
  assert.equal(shouldCloseSubagentOnToolResult("task", "claude"), true);
  assert.equal(shouldCloseSubagentOnToolResult("task", "antigravity"), false);
  assert.equal(shouldCloseSubagentOnToolResult("command", "claude"), false);
  assert.equal(shouldCloseSubagentOnToolResult("process", null), false);
});
