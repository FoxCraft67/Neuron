import assert from "node:assert/strict";
import test from "node:test";
import type { GroupState } from "../bindings/GroupState.ts";
import type { ThreadStatus } from "../bindings/ThreadStatus.ts";
import { groupHandles, mentionAt, runningAgents } from "./group.ts";

function group(...statuses: ThreadStatus[]): GroupState {
  return {
    phase: "running",
    maxTurns: 6,
    tasks: [],
    members: statuses.map((status, i) => ({
      threadId: `m${i}`,
      handle: `A${i}`,
      agent: "codex",
      model: null,
      effort: null,
      status,
      turns: 1,
    })),
  };
}

test("counts the agents at work, waiting for an approval included", () => {
  assert.equal(runningAgents(null), undefined);
  assert.equal(runningAgents(group("done", "error", "cancelled", "idle")), 0);
  assert.equal(runningAgents(group("starting", "awaiting_approval", "done")), 2);
});

test("names participants like the backend", () => {
  assert.deepEqual(groupHandles(["claude_code", "codex", "claude_code"]), ["Claude", "Codex", "Claude-2"]);
});

test("finds the mention being typed", () => {
  assert.deepEqual(mentionAt("@", 1), { start: 0, query: "" });
  assert.deepEqual(mentionAt("salut @Cod, ça va", 10), { start: 6, query: "Cod" });
  assert.equal(mentionAt("salut @Codex ", 13), null);
  assert.equal(mentionAt("mail@codex", 10), null);
});
