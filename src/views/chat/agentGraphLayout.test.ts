import {
  computeAgentGraphLayout,
  cubicEdgePath,
  edgeStrokeWidth,
  measurePillWidth,
  MIN_NODE_WIDTH,
  MAX_NODE_WIDTH,
  ROOT_NODE_ID,
} from "./agentGraphLayout.ts";

function assert(cond: boolean, message: string): void {
  if (!cond) throw new Error(`Assertion failed: ${message}`);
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
}
