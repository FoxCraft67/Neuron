import assert from "node:assert/strict";
import test from "node:test";
import { dropLru, pickLruEvictions, touchLru } from "./threadLru.ts";

test("touchLru promotes existing ids and pickLruEvictions skips protected threads", () => {
  const order: string[] = [];
  for (const id of ["t1", "t2", "t3", "t4", "t5"]) touchLru(order, id);
  // Promote t1 so t2 is now oldest.
  touchLru(order, "t1");
  assert.deepEqual(order, ["t2", "t3", "t4", "t5", "t1"]);

  // Cap at 3; t2 is running (protected), t1 is focused (protected) -> evicts t3 and t4.
  const protectedIds = new Set(["t2", "t1"]);
  assert.deepEqual(
    pickLruEvictions(order, 3, (id) => protectedIds.has(id)),
    ["t3", "t4"],
  );

  dropLru(order, "t3");
  assert.deepEqual(order, ["t2", "t4", "t5", "t1"]);
});
