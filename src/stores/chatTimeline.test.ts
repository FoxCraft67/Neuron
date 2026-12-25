import assert from "node:assert/strict";
import test from "node:test";
import type { AgentEventEnvelope } from "../bindings/AgentEventEnvelope.ts";
import type { ChatItem } from "../bindings/ChatItem.ts";
import { mergeRefreshedHistory, reduceTimeline, reduceTimelineBatch } from "./chatTimeline.ts";

let seq = 0;
const makeId = (prefix: string) => `${prefix}-${++seq}`;

const ZERO_USAGE = { input: 100, output: 50, cacheRead: 0, cacheWrite: 0, costUsd: 0.01 };

function env(event: AgentEventEnvelope["event"], ts = 1000): AgentEventEnvelope {
  return { threadId: "t1", ts, event };
}

test("missed reply after mobile sleep: refresh replaces stale tail with persisted answer and turn marker", () => {
  const user: ChatItem = { kind: "user", id: "u1", text: "Regarde s'il a accepté", ts: 10, attachments: [], from: null };
  const tool: ChatItem = {
    kind: "tool",
    id: "call_134",
    name: "run_command",
    input: { command: "gh api" },
    activity: "gh api",
    status: "ok",
    output: "[]",
    startedAt: 11,
    endedAt: 12,
    changes: [],
  };
  const answer: ChatItem = { kind: "text", id: "agy:1:b1", text: "Pas encore : invitation en attente.", streaming: false };
  const turn: ChatItem = { kind: "turn", id: "db-turn-1", usage: ZERO_USAGE, durationMs: 4200, ts: 20 };

  const before = [user, tool];
  const merged = mergeRefreshedHistory([user, tool, answer, turn], before, [], before, makeId);

  assert.equal(merged.length, 4);
  // Existing items keep referential identity so React memo rows do not re-render.
  assert.equal(merged[0], user);
  assert.equal(merged[1], tool);
  assert.deepEqual(merged[2], answer);
  assert.deepEqual(merged[3], turn);
});

test("MessageCompleted for an unseen messageId flags missedMessage so caller resyncs", () => {
  const user: ChatItem = { kind: "user", id: "u1", text: "ping", ts: 10, attachments: [], from: null };
  const missed = reduceTimeline([user], env({ kind: "MessageCompleted", messageId: "m-dropped" }), makeId);
  assert.equal(missed.missedMessage, true);
  assert.equal(missed.items.length, 1);

  const streamed = reduceTimeline(
    [user],
    env({ kind: "MessageDelta", messageId: "m-seen", channel: "text", text: "pong" }),
    makeId,
  );
  assert.equal(streamed.missedMessage, false);
  const completed = reduceTimeline(streamed.items, env({ kind: "MessageCompleted", messageId: "m-seen" }), makeId);
  assert.equal(completed.missedMessage, false);
  assert.equal(completed.items[1]?.kind === "text" && completed.items[1].streaming, false);
});

test("background refresh mid-stream preserves streaming prefix and replays in-flight deltas without duplication", () => {
  const user: ChatItem = { kind: "user", id: "u1", text: "go", ts: 10, attachments: [], from: null };
  const streamingAtStart: ChatItem = { kind: "text", id: "m1", text: "Hello ", streaming: true };
  const snapshotBefore = [user, streamingAtStart];
  // Live UI may already have flushed chunk 2 into currentItemsAfterLoad while history RPC was in flight.
  const currentAfter: ChatItem[] = [user, { kind: "text", id: "m1", text: "Hello world!", streaming: true }];
  const inFlight = [env({ kind: "MessageDelta", messageId: "m1", channel: "text", text: "world!" }, 20)];

  const merged = mergeRefreshedHistory([user], snapshotBefore, inFlight, currentAfter, makeId);
  assert.equal(merged.length, 2);
  assert.deepEqual(merged[1], { kind: "text", id: "m1", text: "Hello world!", streaming: true });
  // Identical to currentAfter -> exact same array reference, zero re-render.
  assert.equal(merged, currentAfter);
});

test("background refresh does not duplicate text or turn marker when already persisted in DB", () => {
  const user: ChatItem = { kind: "user", id: "u1", text: "go", ts: 10, attachments: [], from: null };
  const persistedText: ChatItem = { kind: "text", id: "m1", text: "Full answer", streaming: false };
  const persistedTurn: ChatItem = { kind: "turn", id: "db-turn", usage: ZERO_USAGE, durationMs: 1200, ts: 30 };

  const snapshotBefore: ChatItem[] = [user, { kind: "text", id: "m1", text: "Full ", streaming: true }];
  const inFlight = [
    env({ kind: "MessageDelta", messageId: "m1", channel: "text", text: "answer" }, 25),
    env({ kind: "MessageCompleted", messageId: "m1" }, 26),
    env({ kind: "TokenUsageUpdate", delta: ZERO_USAGE, cumulative: ZERO_USAGE, durationMs: 1200 }, 30),
  ];

  const merged = mergeRefreshedHistory([user, persistedText, persistedTurn], snapshotBefore, inFlight, snapshotBefore, makeId);
  assert.equal(merged.length, 3);
  assert.deepEqual(merged, [user, persistedText, persistedTurn]);
});

test("pending permission is preserved when host is still waiting and dropped once resolved on host", () => {
  const user: ChatItem = { kind: "user", id: "u1", text: "run", ts: 10, attachments: [], from: null };
  const toolRunning: ChatItem = {
    kind: "tool",
    id: "t1",
    name: "Bash",
    input: {},
    activity: null,
    status: "running",
    output: null,
    startedAt: 11,
    endedAt: null,
    changes: [],
  };
  const perm: ChatItem = {
    kind: "permission",
    id: "perm1",
    toolName: "Bash",
    description: "Run cmd",
    input: {},
    state: "pending",
  };
  const before = [user, toolRunning, perm];

  // Host still waiting on permission -> permission card stays visible.
  const stillWaiting = mergeRefreshedHistory([user, toolRunning], before, [], before, makeId);
  assert.equal(stillWaiting, before);

  // User approved on desktop while phone slept -> tool finished -> stale permission card is dropped.
  const toolDone: ChatItem = { ...toolRunning, status: "ok", output: "done", endedAt: 15 };
  const resolved = mergeRefreshedHistory([user, toolDone], before, [], before, makeId);
  assert.deepEqual(resolved, [user, toolDone]);
});

test("optimistic user message sent during refresh is kept until persisted and never duplicated (even with repeated text)", () => {
  const oldUser: ChatItem = { kind: "user", id: "u1", text: "ok", ts: 10, attachments: [], from: null };
  const oldReply: ChatItem = { kind: "text", id: "m1", text: "done", streaming: false };
  const optimistic: ChatItem = { kind: "user", id: "user-temp-1", text: "ok", ts: 20, attachments: [], from: null };

  // Refresh started before send(), resolved before host persisted the new "ok".
  const snapshotBefore = [oldUser, oldReply];
  const currentAfter = [oldUser, oldReply, optimistic];
  const kept = mergeRefreshedHistory([oldUser, oldReply], snapshotBefore, [], currentAfter, makeId);
  assert.equal(kept, currentAfter);

  // Host persisted the new "ok" as u2 -> optimistic bubble is replaced, not duplicated.
  const persistedNewUser: ChatItem = { kind: "user", id: "u2", text: "ok", ts: 21, attachments: [], from: null };
  const replaced = mergeRefreshedHistory([oldUser, oldReply, persistedNewUser], snapshotBefore, [], currentAfter, makeId);
  assert.deepEqual(replaced, [oldUser, oldReply, persistedNewUser]);
});

test("no-op refresh keeps existing array reference even when live turn marker has a local synthetic id", () => {
  const user: ChatItem = { kind: "user", id: "u1", text: "hi", ts: 10, attachments: [], from: null };
  const text: ChatItem = { kind: "text", id: "m1", text: "hello", streaming: false };
  const localTurn: ChatItem = { kind: "turn", id: "turn-local-1", usage: ZERO_USAGE, durationMs: 500, ts: 20 };
  const dbTurn: ChatItem = { kind: "turn", id: "uuid-db-turn", usage: ZERO_USAGE, durationMs: 500, ts: 19 };

  const current = [user, text, localTurn];
  const merged = mergeRefreshedHistory([user, text, dbTurn], current, [], current, makeId);
  assert.equal(merged, current);
});

test("TokenUsageUpdate propagates permissionMode onto emitted turn items", () => {
  const user: ChatItem = { kind: "user", id: "u1", text: "Plan this", ts: 10, attachments: [], from: null };
  const plan = reduceTimeline(
    [user],
    env(
      {
        kind: "TokenUsageUpdate",
        delta: ZERO_USAGE,
        cumulative: ZERO_USAGE,
        durationMs: 800,
        permissionMode: "plan",
      },
      20,
    ),
    makeId,
  );
  assert.equal(plan.items.length, 2);
  assert.equal(plan.items[1]?.kind, "turn");
  if (plan.items[1]?.kind === "turn") {
    assert.equal(plan.items[1].permissionMode, "plan");
  }

  const plain = reduceTimeline(
    [user],
    env(
      {
        kind: "TokenUsageUpdate",
        delta: ZERO_USAGE,
        cumulative: ZERO_USAGE,
        durationMs: 800,
      },
      30,
    ),
    makeId,
  );
  assert.equal(plain.items[1]?.kind, "turn");
  if (plain.items[1]?.kind === "turn") {
    assert.equal(plain.items[1].permissionMode, undefined);
  }
});

test("refresh merges backend-rehydrated pending permission without duplicating live pending card", () => {
  const user: ChatItem = { kind: "user", id: "u1", text: "go", ts: 10, attachments: [], from: null };
  const perm: ChatItem = {
    kind: "permission",
    id: "req-1",
    toolName: "ExitPlanMode",
    description: "Approuver le plan",
    input: { plan: "Step 1" },
    state: "pending",
  };
  const current = [user, perm];
  const merged = mergeRefreshedHistory([user, perm], current, [], current, makeId);
  assert.equal(merged.length, 2);
  assert.equal(merged[1]?.kind, "permission");
  assert.equal(merged[1]?.id, "req-1");
});

test("reduceTimelineBatch coalesces consecutive MessageDeltas and preserves event ordering", () => {
  const user: ChatItem = { kind: "user", id: "u1", text: "hi", ts: 10, attachments: [], from: null };
  const batch: AgentEventEnvelope[] = [
    env({ kind: "MessageDelta", messageId: "m1", channel: "thinking", text: "a" }, 11),
    env({ kind: "MessageDelta", messageId: "m1", channel: "thinking", text: "b" }, 12),
    env({ kind: "MessageCompleted", messageId: "m1" }, 13),
    env({ kind: "MessageDelta", messageId: "m2", channel: "text", text: "Hel" }, 14),
    env({ kind: "MessageDelta", messageId: "m2", channel: "text", text: "lo " }, 15),
    env({ kind: "MessageDelta", messageId: "m2", channel: "text", text: "world" }, 16),
  ];
  const res = reduceTimelineBatch([user], batch, makeId);
  assert.equal(res.missedMessage, false);
  assert.equal(res.items.length, 3);
  assert.deepEqual(res.items[1], { kind: "thinking", id: "m1", text: "ab", streaming: false });
  assert.deepEqual(res.items[2], { kind: "text", id: "m2", text: "Hello world", streaming: true });
});

test("group posts are appended once and state changes leave the timeline alone", () => {
  const item: ChatItem = {
    kind: "group_post",
    id: "p1",
    author: { threadId: "m1", handle: "Codex", agent: "codex" },
    text: "hello",
    work: null,
    ts: 1,
  };
  const event: AgentEventEnvelope = { threadId: "g", ts: 1, event: { kind: "GroupItem", item } };
  const once = reduceTimeline([], event, (p) => `${p}-1`).items;
  assert.deepEqual(once, [item]);
  assert.equal(reduceTimeline(once, event, (p) => `${p}-1`).items, once);
});
