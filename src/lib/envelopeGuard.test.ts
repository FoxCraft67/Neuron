import assert from "node:assert/strict";
import test from "node:test";
import { isAgentEnvelope } from "./envelopeGuard.ts";

test("isAgentEnvelope rejects malformed payloads including event: null", () => {
  assert.equal(isAgentEnvelope(null), false);
  assert.equal(isAgentEnvelope(undefined), false);
  assert.equal(isAgentEnvelope("hello"), false);
  assert.equal(isAgentEnvelope({}), false);
  assert.equal(isAgentEnvelope({ threadId: "t1", ts: 1, event: null }), false);
  assert.equal(isAgentEnvelope({ threadId: "t1", ts: 1, event: "ThreadStatusChanged" }), false);
  assert.equal(isAgentEnvelope({ threadId: "t1", ts: 1, event: {} }), false);
  assert.equal(isAgentEnvelope({ threadId: 123, ts: 1, event: { kind: "ThreadStatusChanged" } }), false);
});

test("isAgentEnvelope accepts valid envelopes", () => {
  assert.equal(
    isAgentEnvelope({
      threadId: "t1",
      ts: 1234,
      event: { kind: "ThreadStatusChanged", status: "done", detail: null },
    }),
    true,
  );
});
