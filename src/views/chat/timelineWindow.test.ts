import assert from "node:assert/strict";
import test from "node:test";
import type { ChatItem } from "../../bindings/ChatItem.ts";
import { computeDefaultOpenDiffIds, computeWindowStart } from "./timelineWindow.ts";

function userItem(id: string): ChatItem {
  return { kind: "user", id, text: id, ts: 1, attachments: [], from: null };
}

function textItem(id: string): ChatItem {
  return { kind: "text", id, text: id, streaming: false };
}

function editToolItem(id: string): ChatItem {
  return {
    kind: "tool",
    id,
    name: "Edit",
    input: null,
    activity: null,
    status: "ok",
    output: null,
    startedAt: 1,
    endedAt: 2,
    changes: [{ path: `src/${id}.ts`, kind: "update", added: 1, removed: 0, diff: "+a", truncated: false, content: null }],
  };
}

test("computeWindowStart returns 0 when items fit inside the window", () => {
  const items = [userItem("u1"), textItem("t1"), userItem("u2"), textItem("t2")];
  assert.equal(computeWindowStart(items, 80), 0);
  assert.equal(computeWindowStart(items, 4), 0);
});

test("computeWindowStart aligns back to a nearby user turn boundary", () => {
  const items: ChatItem[] = [];
  for (let i = 0; i < 30; i++) {
    items.push(userItem(`u${i}`), textItem(`t${i}`), textItem(`t${i}b`));
  }
  // 90 items total, window 20 -> raw = 70 (t23), nearest user <= 70 is index 69 (u23).
  assert.equal(computeWindowStart(items, 20), 69);
  assert.equal(items[69]?.kind, "user");
});

test("computeDefaultOpenDiffIds opens all edits of the last turn plus at least 3 recent edits", () => {
  const items: ChatItem[] = [
    userItem("u1"),
    editToolItem("e1"),
    editToolItem("e2"),
    editToolItem("e3"),
    userItem("u2"),
    editToolItem("e4"),
    userItem("u3"),
    editToolItem("e5"),
  ];
  const open = computeDefaultOpenDiffIds(items);
  assert.deepEqual([...open].sort(), ["e3", "e4", "e5"]);
});

test("computeDefaultOpenDiffIds keeps all edits in a multi-edit latest turn open", () => {
  const items: ChatItem[] = [
    userItem("u1"),
    editToolItem("old"),
    userItem("u2"),
    editToolItem("a"),
    editToolItem("b"),
    editToolItem("c"),
    editToolItem("d"),
  ];
  const open = computeDefaultOpenDiffIds(items);
  assert.equal(open.has("old"), false);
  assert.deepEqual([...open].sort(), ["a", "b", "c", "d"]);
});
