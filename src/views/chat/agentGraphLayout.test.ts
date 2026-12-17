import test from "node:test";
import {
  columnsForWidth,
  computeAgentGraphLayout,
  cubicEdgePath,
  edgeStrokeWidth,
  type GraphNodeInput,
  type LayoutNode,
  MAX_NODE_WIDTH,
  measurePillWidth,
  MIN_NODE_WIDTH,
  NODE_HEIGHT,
  ROOT_NODE_ID,
} from "./agentGraphLayout.ts";

function assert(cond: boolean, message: string): void {
  if (!cond) throw new Error(`Assertion failed: ${message}`);
}

function assertNoOverlap(nodes: readonly LayoutNode[], label: string): void {
  for (let i = 0; i < nodes.length; i++) {
    const a = nodes[i]!;
    const aLeft = a.x - a.width / 2;
    const aRight = a.x + a.width / 2;
    const aTop = a.y - a.height / 2;
    const aBottom = a.y + a.height / 2;
    assert(a.width >= MIN_NODE_WIDTH, `${label}: node ${a.id} width >= MIN_NODE_WIDTH`);
    assert(a.height === NODE_HEIGHT, `${label}: node ${a.id} height === NODE_HEIGHT`);
    for (let j = i + 1; j < nodes.length; j++) {
      const b = nodes[j]!;
      const bLeft = b.x - b.width / 2;
      const bRight = b.x + b.width / 2;
      const bTop = b.y - b.height / 2;
      const bBottom = b.y + b.height / 2;
      const overlapsX = aLeft < bRight && aRight > bLeft;
      const overlapsY = aTop < bBottom && aBottom > bTop;
      assert(!(overlapsX && overlapsY), `${label}: nodes ${a.id} and ${b.id} overlap`);
    }
  }
}

function makeSubagents(count: number, parentNodeId: string | null = null, prefix = "sub"): GraphNodeInput[] {
  return Array.from({ length: count }, (_, idx) => ({
    id: `${prefix}-${idx + 1}`,
    parentNodeId,
    label: `Sub-agent ${idx + 1} with a descriptive task label`,
    subtitle: idx % 3 === 0 ? "Antigravity · 12s" : "Claude Code · 4s",
    status: idx === 0 ? "running" : idx === count - 1 ? "failed" : "completed",
    messageCount: idx % 4 === 0 ? 3 : 1,
    startedAt: (idx + 1) * 100,
  }));
}

export function runAgentGraphLayoutTests(): void {
  // 1. Pill widths are clamped cleanly.
  assert(measurePillWidth("a", "b") === MIN_NODE_WIDTH, "short labels clamp to MIN_NODE_WIDTH");
  assert(
    measurePillWidth("A very long sub-agent description that exceeds the pill width", "Claude Code") === MAX_NODE_WIDTH,
    "long labels clamp to MAX_NODE_WIDTH",
  );

  // 2. Stroke width increases strictly with message count and is bounded.
  assert(edgeStrokeWidth(1) < edgeStrokeWidth(2), "2 messages thicker than 1");
  assert(edgeStrokeWidth(2) < edgeStrokeWidth(4), "4 messages thicker than 2");
  assert(edgeStrokeWidth(100) <= 5.5, "stroke width bounded at 5.5");

  // 3. Cubic Bézier path starts at parent bottom and ends at child top.
  const curve = cubicEdgePath(200, 70, 320, 160);
  assert(curve.path.startsWith("M 200 70 C "), "path starts at source");
  assert(curve.path.endsWith("320 160"), "path ends at target");
  assert(curve.labelX === 260, "midpoint X is centered between 200 and 320");
  assert(curve.labelY === 115, "midpoint Y is centered between 70 and 160");

  // 4. Layered layout with nested sub-agents has zero sibling overlap and preserves depths.
  const layout = computeAgentGraphLayout(
    { label: "Main", subtitle: "Claude Code", status: "running" },
    [
      {
        id: "s1",
        parentNodeId: null,
        label: "Courses",
        subtitle: "Claude · 4s",
        status: "running",
        messageCount: 3,
        startedAt: 100,
      },
      {
        id: "s2",
        parentNodeId: null,
        label: "Engine",
        subtitle: "Antigravity · 8s",
        status: "completed",
        messageCount: 1,
        startedAt: 200,
      },
      {
        id: "s3",
        parentNodeId: "s1",
        label: "Shaders",
        subtitle: "Codex · 2s",
        status: "failed",
        messageCount: 2,
        startedAt: 300,
      },
    ],
  );

  assert(layout.nodes.length === 4, "root + 3 subagents");
  assert(layout.edges.length === 3, "3 directed edges");
  assertNoOverlap(layout.nodes, "basic nested");
  const root = layout.nodes.find((n) => n.id === ROOT_NODE_ID);
  const s1 = layout.nodes.find((n) => n.id === "s1");
  const s2 = layout.nodes.find((n) => n.id === "s2");
  const s3 = layout.nodes.find((n) => n.id === "s3");
  assert(Boolean(root && s1 && s2 && s3), "all nodes placed");
  assert(root!.depth === 0 && s1!.depth === 1 && s2!.depth === 1 && s3!.depth === 2, "expected depths 0/1/1/2");
  assert(s1!.x + s1!.width / 2 < s2!.x - s2!.width / 2, "siblings s1 and s2 do not overlap");
  assert(s3!.y > s1!.y && s1!.y > root!.y, "layers descend monotonically");

  const edgeToS1 = layout.edges.find((e) => e.to === "s1");
  const edgeToS3 = layout.edges.find((e) => e.to === "s3");
  assert(edgeToS1?.from === ROOT_NODE_ID && edgeToS1.messages === 3 && edgeToS1.active, "root -> s1 active edge");
  assert(edgeToS3?.from === "s1" && edgeToS3.messages === 2 && !edgeToS3.active, "nested edge s1 -> s3");

  // 5. Cycles and unknown parent ids safely attach to the root without hanging.
  const cyclic = computeAgentGraphLayout(
    { label: "Main", subtitle: "Antigravity", status: "completed" },
    [
      { id: "a", parentNodeId: "b", label: "A", subtitle: "Antigravity", status: "completed", messageCount: 1, startedAt: 1 },
      { id: "b", parentNodeId: "a", label: "B", subtitle: "Antigravity", status: "completed", messageCount: 1, startedAt: 2 },
      { id: "c", parentNodeId: "missing", label: "C", subtitle: "Codex", status: "completed", messageCount: 1, startedAt: 3 },
    ],
  );
  assert(cyclic.nodes.length === 4, "cycle broken safely");
  assert(cyclic.edges.every((e) => e.from === ROOT_NODE_ID), "cyclic & orphan nodes attach to root");
  assertNoOverlap(cyclic.nodes, "cyclic");

  // 6. 19 children wrap cleanly into multiple rows at desktop width (~720px), zero overlap, fits container width.
  const desktopWidth = 720;
  const nineteen = computeAgentGraphLayout(
    { label: "Main agent", subtitle: "Claude Code", status: "running" },
    makeSubagents(19),
    { maxWidth: desktopWidth },
  );
  assert(nineteen.nodes.length === 20, "19 children + root = 20 nodes");
  assert(nineteen.edges.length === 19, "19 edges from root");
  assert(nineteen.width <= desktopWidth, `19 children fit desktop width (${nineteen.width} <= ${desktopWidth})`);
  assertNoOverlap(nineteen.nodes, "19 children desktop");

  const desktopChildRows = new Map<number, LayoutNode[]>();
  for (const node of nineteen.nodes) {
    if (node.isRoot) continue;
    const row = desktopChildRows.get(node.y);
    if (row) row.push(node);
    else desktopChildRows.set(node.y, [node]);
  }
  assert(desktopChildRows.size === 5, `19 children at 720px wrap into 5 rows of <=4 (got ${desktopChildRows.size})`);
  for (const [y, row] of desktopChildRows) {
    assert(row.length <= 4, `row at y=${y} has at most 4 columns (got ${row.length})`);
  }
  const desktopRoot = nineteen.nodes.find((n) => n.id === ROOT_NODE_ID)!;
  for (const node of nineteen.nodes) {
    if (!node.isRoot) {
      assert(node.y > desktopRoot.y, `child ${node.id} placed below root`);
      assert(node.x - node.width / 2 >= 0 && node.x + node.width / 2 <= nineteen.width, `child ${node.id} inside canvas`);
    }
  }

  // 7. Nested grandchildren inside a wrapped 19-child tree go below their own parent with zero overlap.
  const mixedInputs: GraphNodeInput[] = [
    ...makeSubagents(19),
    {
      id: "g-1",
      parentNodeId: "sub-2",
      label: "Nested worker A",
      subtitle: "Codex · 5s",
      status: "completed",
      messageCount: 2,
      startedAt: 250,
    },
    {
      id: "g-2",
      parentNodeId: "sub-2",
      label: "Nested worker B",
      subtitle: "Antigravity · 7s",
      status: "running",
      messageCount: 1,
      startedAt: 260,
    },
    {
      id: "g-3",
      parentNodeId: "sub-9",
      label: "Deep nested worker",
      subtitle: "Claude Code · 3s",
      status: "completed",
      messageCount: 1,
      startedAt: 950,
    },
  ];
  const nestedWrapped = computeAgentGraphLayout(
    { label: "Main agent", subtitle: "Claude Code", status: "running" },
    mixedInputs,
    { maxWidth: desktopWidth },
  );
  assert(nestedWrapped.nodes.length === 23, "root + 19 children + 3 grandchildren");
  assert(nestedWrapped.edges.length === 22, "22 directed edges");
  assert(nestedWrapped.width <= desktopWidth, "nested wrapped layout fits desktop width");
  assertNoOverlap(nestedWrapped.nodes, "nested wrapped");

  const sub2 = nestedWrapped.nodes.find((n) => n.id === "sub-2")!;
  const g1 = nestedWrapped.nodes.find((n) => n.id === "g-1")!;
  const g2 = nestedWrapped.nodes.find((n) => n.id === "g-2")!;
  const sub9 = nestedWrapped.nodes.find((n) => n.id === "sub-9")!;
  const g3 = nestedWrapped.nodes.find((n) => n.id === "g-3")!;
  assert(g1.y > sub2.y + NODE_HEIGHT / 2 && g2.y > sub2.y + NODE_HEIGHT / 2, "g-1 & g-2 placed below sub-2");
  assert(g1.depth === 2 && g2.depth === 2 && sub2.depth === 1, "expected nested depths");
  assert(g3.y > sub9.y + NODE_HEIGHT / 2, "g-3 placed below sub-9");
  assert(
    nestedWrapped.edges.some((e) => e.from === "sub-2" && e.to === "g-1") &&
      nestedWrapped.edges.some((e) => e.from === "sub-2" && e.to === "g-2") &&
      nestedWrapped.edges.some((e) => e.from === "sub-9" && e.to === "g-3"),
    "edges connect grandchildren to their own parents",
  );

  // 8. Narrow phone width (~380px) wraps into 2 columns with zero horizontal overflow and readable pills.
  const phoneWidth = 380;
  assert(columnsForWidth(phoneWidth) === 2, `380px width yields 2 columns (got ${columnsForWidth(phoneWidth)})`);
  const phoneLayout = computeAgentGraphLayout(
    { label: "Main agent", subtitle: "Claude Code", status: "running" },
    makeSubagents(19),
    { maxWidth: phoneWidth },
  );
  assert(phoneLayout.width <= phoneWidth, `phone layout fits 380px (${phoneLayout.width} <= ${phoneWidth})`);
  assertNoOverlap(phoneLayout.nodes, "phone 380px");

  const phoneRows = new Map<number, LayoutNode[]>();
  for (const node of phoneLayout.nodes) {
    if (node.isRoot) continue;
    const row = phoneRows.get(node.y);
    if (row) row.push(node);
    else phoneRows.set(node.y, [node]);
  }
  assert(phoneRows.size === 10, `19 children at 380px wrap into 10 rows (got ${phoneRows.size})`);
  const rowSizes = [...phoneRows.values()].map((r) => r.length);
  assert(rowSizes.slice(0, 9).every((len) => len === 2) && rowSizes[9] === 1, "9 rows of 2 + 1 row of 1");
}

test("agent graph layout invariants", () => {
  runAgentGraphLayoutTests();
});
