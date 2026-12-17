import assert from "node:assert/strict";
import test from "node:test";
import type { ChatItem } from "../../bindings/ChatItem.ts";
import { shouldShowPlanFollowUp } from "./planFollowUpGuard.ts";

const USAGE = { input: 10, output: 20, cacheRead: 0, cacheWrite: 0, costUsd: 0.001 };
const PLAN_TURN: ChatItem = { kind: "turn", id: "t1", usage: USAGE, durationMs: 1000, ts: 10, permissionMode: "plan" };
const EDIT_TURN: ChatItem = { kind: "turn", id: "t2", usage: USAGE, durationMs: 1000, ts: 10, permissionMode: "acceptEdits" };
const LEGACY_TURN: ChatItem = { kind: "turn", id: "t3", usage: USAGE, durationMs: 1000, ts: 10 };

test("PlanFollowUp does NOT appear immediately when toggling Plan mode on an existing chat", () => {
  assert.equal(
    shouldShowPlanFollowUp({
      loaded: true,
      planMode: true,
      active: false,
      threadStatus: "done",
      agent: "antigravity",
      lastItem: EDIT_TURN,
    }),
    false,
  );
  assert.equal(
    shouldShowPlanFollowUp({
      loaded: true,
      planMode: true,
      active: false,
      threadStatus: "done",
      agent: "codex",
      lastItem: LEGACY_TURN,
    }),
    false,
  );
});

test("PlanFollowUp appears after a completed Plan turn on Codex or Antigravity", () => {
  for (const agent of ["codex", "antigravity"] as const) {
    assert.equal(
      shouldShowPlanFollowUp({
        loaded: true,
        planMode: true,
        active: false,
        threadStatus: "done",
        agent,
        lastItem: PLAN_TURN,
      }),
      true,
    );
  }
});

test("PlanFollowUp stays hidden while active, on cancelled/error status, or on Claude/Generic", () => {
  assert.equal(
    shouldShowPlanFollowUp({
      loaded: true,
      planMode: true,
      active: true,
      threadStatus: "thinking",
      agent: "antigravity",
      lastItem: PLAN_TURN,
    }),
    false,
  );
  assert.equal(
    shouldShowPlanFollowUp({
      loaded: true,
      planMode: true,
      active: false,
      threadStatus: "cancelled",
      agent: "codex",
      lastItem: PLAN_TURN,
    }),
    false,
  );
  assert.equal(
    shouldShowPlanFollowUp({
      loaded: true,
      planMode: true,
      active: false,
      threadStatus: "error",
      agent: "antigravity",
      lastItem: PLAN_TURN,
    }),
    false,
  );
  for (const agent of ["claude_code", "generic"] as const) {
    assert.equal(
      shouldShowPlanFollowUp({
        loaded: true,
        planMode: true,
        active: false,
        threadStatus: "done",
        agent,
        lastItem: PLAN_TURN,
      }),
      false,
    );
  }
});
