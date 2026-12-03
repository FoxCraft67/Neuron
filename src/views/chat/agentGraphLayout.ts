/**
 * Pure, dependency-free layered tree layout for the chat "Agents" SVG graph.
 *
 * Computes deterministic pill widths, non-overlapping node positions for arbitrary nesting depths
 * (main agent -> sub-agents -> nested sub-agents), and smooth cubic Bézier edges whose stroke width
 * scales with the number of messages sent along each edge. Zero DOM measurement, zero animation loops.
 */
import type { SubagentStatus } from "@/bindings/SubagentStatus";

export const ROOT_NODE_ID = "__root__";
export const NODE_HEIGHT = 48;
export const MIN_NODE_WIDTH = 156;
export const MAX_NODE_WIDTH = 228;
export const GAP_X = 28;
export const GAP_Y = 74;
export const PAD_X = 32;
export const PAD_Y = 28;
const MIN_CANVAS_WIDTH = 420;
const ARROW_TIP_GAP = 6;

export type GraphNodeStatus = SubagentStatus | "idle";

export interface GraphRootInput {
  label: string;
  subtitle: string;
  status: GraphNodeStatus;
}

export interface GraphNodeInput {
  id: string;
  parentNodeId: string | null;
  label: string;
  subtitle: string;
  status: SubagentStatus;
  messageCount: number;
  startedAt: number;
}

export interface LayoutNode {
  id: string;
  isRoot: boolean;
  depth: number;
  /** Center X in SVG coordinates. */
  x: number;
  /** Center Y in SVG coordinates. */
  y: number;
  width: number;
  height: number;
  label: string;
  subtitle: string;
  status: GraphNodeStatus;
}

export interface LayoutEdge {
  id: string;
  from: string;
  to: string;
  messages: number;
  active: boolean;
  path: string;
  strokeWidth: number;
  labelX: number;
  labelY: number;
}

export interface AgentGraphLayout {
  width: number;
  height: number;
  nodes: LayoutNode[];
  edges: LayoutEdge[];
}

/** Deterministic pill width estimate from visible text lengths (no DOM measurement). */
export function measurePillWidth(label: string, subtitle: string): number {
  const titlePx = Math.min(label.length, 28) * 6.8 + 56;
  const subPx = Math.min(subtitle.length, 32) * 5.6 + 56;
  return Math.round(Math.max(MIN_NODE_WIDTH, Math.min(MAX_NODE_WIDTH, Math.max(titlePx, subPx))));
}

/** Edge stroke width grows smoothly with message count (clamped so busy edges stay clean). */
export function edgeStrokeWidth(messages: number): number {
  const count = Math.max(1, messages);
  if (count === 1) return 1.75;
  return Math.round(Math.min(5.5, 1.75 + Math.log2(count) * 1.15) * 100) / 100;
}

/** Vertical S-curve cubic Bézier from `(x1, y1)` to `(x2, y2)`, plus its midpoint at `t = 0.5`. */
export function cubicEdgePath(
  x1: number,
  y1: number,
  x2: number,
  y2: number,
): { path: string; labelX: number; labelY: number } {
  const dy = Math.max(24, y2 - y1);
  const c1y = y1 + dy * 0.52;
  const c2y = y2 - dy * 0.52;
  // Midpoint of cubic Bézier P0(x1,y1), P1(x1,c1y), P2(x2,c2y), P3(x2,y2) at t = 0.5:
  // B(0.5) = (P0 + 3*P1 + 3*P2 + P3) / 8
  const labelX = (x1 + 3 * x1 + 3 * x2 + x2) / 8;
  const labelY = (y1 + 3 * c1y + 3 * c2y + y2) / 8;
  const fmt = (n: number) => Math.round(n * 10) / 10;
  return {
    path: `M ${fmt(x1)} ${fmt(y1)} C ${fmt(x1)} ${fmt(c1y)}, ${fmt(x2)} ${fmt(c2y)}, ${fmt(x2)} ${fmt(y2)}`,
    labelX: fmt(labelX),
    labelY: fmt(labelY),
  };
}

/**
 * Compute a clean layered top-down tree layout for the main agent and every sub-agent.
 * Cycles or unknown parents safely fall back to attaching to the main agent root.
 */
export function computeAgentGraphLayout(
  root: GraphRootInput,
  subagents: readonly GraphNodeInput[],
): AgentGraphLayout {
  const byId = new Map<string, GraphNodeInput>();
  for (const sub of subagents) {
    if (sub.id !== ROOT_NODE_ID && !byId.has(sub.id)) {
      byId.set(sub.id, sub);
    }
  }

  // Resolve effective parent for every node, breaking cycles back to ROOT_NODE_ID.
  const parentOf = new Map<string, string>();
  for (const sub of byId.values()) {
    let parent = sub.parentNodeId && byId.has(sub.parentNodeId) ? sub.parentNodeId : ROOT_NODE_ID;
    const seen = new Set<string>([sub.id]);
    let cursor: string | null = parent;
    while (cursor && cursor !== ROOT_NODE_ID) {
      if (seen.has(cursor)) {
        parent = ROOT_NODE_ID;
        break;
      }
      seen.add(cursor);
      const up: string | null = byId.get(cursor)?.parentNodeId ?? null;
      cursor = up && byId.has(up) ? up : ROOT_NODE_ID;
    }
    parentOf.set(sub.id, parent);
  }

  // Adjacency list sorted by launch timestamp (preserving input order on ties).
  const childrenOf = new Map<string, string[]>();
  const ordered = [...byId.values()].sort((a, b) => a.startedAt - b.startedAt);
  for (const sub of ordered) {
    const parent = parentOf.get(sub.id) ?? ROOT_NODE_ID;
    const list = childrenOf.get(parent);
    if (list) list.push(sub.id);
    else childrenOf.set(parent, [sub.id]);
  }

  // Deterministic node widths.
  const widthOf = new Map<string, number>();
  widthOf.set(ROOT_NODE_ID, measurePillWidth(root.label, root.subtitle));
  for (const sub of ordered) {
    widthOf.set(sub.id, measurePillWidth(sub.label, sub.subtitle));
  }

  // Bottom-up subtree widths.
  const subtreeWidth = new Map<string, number>();
  const computeSubtreeWidth = (id: string): number => {
    const own = widthOf.get(id) ?? MIN_NODE_WIDTH;
    const kids = childrenOf.get(id) ?? [];
    if (kids.length === 0) {
      subtreeWidth.set(id, own);
      return own;
    }
    let kidsTotal = 0;
    for (let i = 0; i < kids.length; i++) {
      if (i > 0) kidsTotal += GAP_X;
      kidsTotal += computeSubtreeWidth(kids[i]!);
    }
    const w = Math.max(own, kidsTotal);
    subtreeWidth.set(id, w);
    return w;
  };

  const rootSpan = computeSubtreeWidth(ROOT_NODE_ID);
  const canvasWidth = Math.max(MIN_CANVAS_WIDTH, rootSpan + PAD_X * 2);

  // Top-down placement.
  const layoutNodes: LayoutNode[] = [];
  const nodePos = new Map<string, LayoutNode>();
  let maxDepth = 0;

  const place = (id: string, depth: number, leftX: number, span: number) => {
    if (depth > maxDepth) maxDepth = depth;
    const w = widthOf.get(id) ?? MIN_NODE_WIDTH;
    const x = Math.round((leftX + span / 2) * 10) / 10;
    const y = Math.round((PAD_Y + NODE_HEIGHT / 2 + depth * (NODE_HEIGHT + GAP_Y)) * 10) / 10;

    const sub = byId.get(id);
    const node: LayoutNode =
      id === ROOT_NODE_ID || !sub
        ? {
            id: ROOT_NODE_ID,
            isRoot: true,
            depth,
            x,
            y,
            width: w,
            height: NODE_HEIGHT,
            label: root.label,
            subtitle: root.subtitle,
            status: root.status,
          }
        : {
            id: sub.id,
            isRoot: false,
            depth,
            x,
            y,
            width: w,
            height: NODE_HEIGHT,
            label: sub.label,
            subtitle: sub.subtitle,
            status: sub.status,
          };

    layoutNodes.push(node);
    nodePos.set(id, node);

    const kids = childrenOf.get(id) ?? [];
    if (kids.length === 0) return;

    let kidsTotal = 0;
    for (let i = 0; i < kids.length; i++) {
      if (i > 0) kidsTotal += GAP_X;
      kidsTotal += subtreeWidth.get(kids[i]!) ?? MIN_NODE_WIDTH;
    }
    let cursorX = x - kidsTotal / 2;
    for (const kid of kids) {
      const kidSpan = subtreeWidth.get(kid) ?? MIN_NODE_WIDTH;
      place(kid, depth + 1, cursorX, kidSpan);
      cursorX += kidSpan + GAP_X;
    }
  };

  const startX = (canvasWidth - rootSpan) / 2;
  place(ROOT_NODE_ID, 0, startX, rootSpan);

  // Build curved edges.
  const edges: LayoutEdge[] = [];
  for (const sub of ordered) {
    const parentId = parentOf.get(sub.id) ?? ROOT_NODE_ID;
    const fromNode = nodePos.get(parentId);
    const toNode = nodePos.get(sub.id);
    if (!fromNode || !toNode) continue;

    const y1 = fromNode.y + fromNode.height / 2;
    const y2 = toNode.y - toNode.height / 2 - ARROW_TIP_GAP;
    const { path, labelX, labelY } = cubicEdgePath(fromNode.x, y1, toNode.x, y2);
    const messages = Math.max(1, sub.messageCount);
    edges.push({
      id: `${parentId}->${sub.id}`,
      from: parentId,
      to: sub.id,
      messages,
      active: sub.status === "running",
      path,
      strokeWidth: edgeStrokeWidth(messages),
      labelX,
      labelY,
    });
  }

  const canvasHeight = PAD_Y * 2 + NODE_HEIGHT + maxDepth * (NODE_HEIGHT + GAP_Y);
  return {
    width: Math.round(canvasWidth),
    height: Math.round(canvasHeight),
    nodes: layoutNodes,
    edges,
  };
}
