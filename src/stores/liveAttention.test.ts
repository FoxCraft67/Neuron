import assert from "node:assert/strict";
import test from "node:test";
import type { ThreadStatus } from "../bindings/ThreadStatus.ts";
import {
  type Attention,
  attentionFor,
  clearThreadAttention,
  reconcileAttentionOnHydrate,
  reconcileAttentionOnStatus,
} from "./liveAttention.ts";

test("attentionFor maps only done, awaiting_approval, and error", () => {
  assert.equal(attentionFor("done"), "done");
  assert.equal(attentionFor("awaiting_approval"), "approval");
  assert.equal(attentionFor("error"), "error");
  for (const status of ["idle", "starting", "thinking", "reading", "editing", "running", "cancelled"] as ThreadStatus[]) {
    assert.equal(attentionFor(status), null);
  }
});

test("reconcileAttentionOnStatus sets attention for unfocused threads", () => {
  const initial: Record<string, Attention> = {};
  assert.deepEqual(reconcileAttentionOnStatus(initial, "t1", "done", null), { t1: "done" });
  assert.deepEqual(reconcileAttentionOnStatus(initial, "t1", "awaiting_approval", "other"), { t1: "approval" });
  assert.deepEqual(reconcileAttentionOnStatus(initial, "t1", "error", "other"), { t1: "error" });
});

test("reconcileAttentionOnStatus clears stale attention when resuming or closing", () => {
  const withDone: Record<string, Attention> = { t1: "done", other: "error" };
  for (const active of ["starting", "thinking", "reading", "editing", "running", "cancelled", "idle"] as ThreadStatus[]) {
    assert.deepEqual(reconcileAttentionOnStatus(withDone, "t1", active, null), { other: "error" });
  }
});

test("reconcileAttentionOnStatus clears attention when status updates while focused", () => {
  const withDone: Record<string, Attention> = { t1: "done" };
  assert.deepEqual(reconcileAttentionOnStatus(withDone, "t1", "done", "t1"), {});
  assert.deepEqual(reconcileAttentionOnStatus(withDone, "t1", "running", "t1"), {});
});

test("reconcileAttentionOnStatus preserves referential identity when unchanged", () => {
  const initial: Record<string, Attention> = { t1: "done" };
  assert.equal(reconcileAttentionOnStatus(initial, "t1", "done", null), initial);
  assert.equal(reconcileAttentionOnStatus(initial, "t2", "running", null), initial);
});

test("reconcileAttentionOnHydrate clears stale attention when thread resumes or becomes focused", () => {
  const withDone: Record<string, Attention> = { t1: "done", keep: "done" };
  for (const nextStatus of ["starting", "thinking", "reading", "editing", "running", "idle", "cancelled"] as ThreadStatus[]) {
    assert.deepEqual(reconcileAttentionOnHydrate(withDone, "t1", "done", nextStatus, null), { keep: "done" });
  }
  assert.deepEqual(reconcileAttentionOnHydrate(withDone, "t1", "done", "done", "t1"), { keep: "done" });
  assert.deepEqual(reconcileAttentionOnHydrate(withDone, "t1", "done", "error", null), { t1: "error", keep: "done" });
});

test("reconcileAttentionOnHydrate sets attention when an active thread finishes during a missed event", () => {
  const empty: Record<string, Attention> = {};
  assert.deepEqual(reconcileAttentionOnHydrate(empty, "t1", "running", "done", null), { t1: "done" });
  assert.deepEqual(reconcileAttentionOnHydrate(empty, "t1", "thinking", "error", "other"), { t1: "error" });
  assert.deepEqual(reconcileAttentionOnHydrate(empty, "t1", "running", "awaiting_approval", null), { t1: "approval" });
  assert.equal(reconcileAttentionOnHydrate(empty, "t1", "running", "done", "t1"), empty);
});

test("reconcileAttentionOnHydrate does not set attention on initial load or already-seen finished thread", () => {
  const empty: Record<string, Attention> = {};
  assert.equal(reconcileAttentionOnHydrate(empty, "t1", undefined, "done", null), empty);
  assert.equal(reconcileAttentionOnHydrate(empty, "t1", "done", "done", null), empty);
  assert.equal(reconcileAttentionOnHydrate(empty, "t1", "error", "error", null), empty);
});

test("clearThreadAttention removes existing entry and preserves identity when absent", () => {
  const state: Record<string, Attention> = { t1: "done", t2: "approval" };
  assert.deepEqual(clearThreadAttention(state, "t1"), { t2: "approval" });
  assert.equal(clearThreadAttention(state, "missing"), state);
});
