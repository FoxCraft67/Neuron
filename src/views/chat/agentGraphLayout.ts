/**
 * Pure, dependency-free wrapped tree layout for the chat "Agents" SVG graph.
 *
 * Computes deterministic pill widths, non-overlapping node positions for arbitrary nesting depths
 * (main agent -> sub-agents -> nested sub-agents), wrapping wide sibling lists into rows that fit
 * the available container width without ever scaling pills below a readable size.
 * Zero DOM measurement, zero animation loops.
 */
import type { SubagentStatus } from "@/bindings/SubagentStatus";

export const ROOT_NODE_ID = "__root__";
export const NODE_HEIGHT = 48;
export const MIN_NODE_WIDTH = 144;
export const MAX_NODE_WIDTH = 228;
export const GAP_X = 12;
export const GAP_Y = 54;
export const ROW_GAP_Y = 50;
export const PAD_X = 12;
export const PAD_Y = 22;
export const DEFAULT_MAX_WIDTH = 720;

const MIN_CANVAS_WIDTH = 320;
const RAIL_GUTTER = 14;
const RAIL_OFFSET = 9;
const ARROW_TIP_GAP = 5;
const CORRIDOR_OFFSET = 36;
const EDGE_LABEL_OFFSET = 20;
const CORNER_RADIUS = 6;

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

export interface GraphLayoutOptions {
  /** Available container width in CSS pixels; controls sibling wrapping. */
  maxWidth?: number;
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

interface RowPlan {
  items: string[];
  width: number;
  height: number;
}

interface SubtreePlan {
  ownWidth: number;
  width: number;
  height: number;
  rows: RowPlan[];
  usesRail: boolean;
}

function fmt(n: number): number {
  return Math.round(n * 10) / 10;
}

/** Deterministic pill width estimate from visible text lengths (no DOM measurement). */
export function measurePillWidth(label: string, subtitle: string): number {
  const titlePx = Math.min(label.length, 28) * 6.8 + 56;
  const subPx = Math.min(subtitle.length, 32) * 5.6 + 56;
  return Math.round(Math.max(MIN_NODE_WIDTH, Math.min(MAX_NODE_WIDTH, Math.max(titlePx, subPx))));
}

/** Maximum sibling columns that fit in `maxWidth` while keeping pills >= MIN_NODE_WIDTH. */
export function columnsForWidth(maxWidth: number): number {
  const gridBudget = Math.max(MIN_NODE_WIDTH, maxWidth - PAD_X * 2 - RAIL_GUTTER);
  return Math.max(1, Math.floor((gridBudget + GAP_X) / (MIN_NODE_WIDTH + GAP_X)));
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
  return {
    path: `M ${fmt(x1)} ${fmt(y1)} C ${fmt(x1)} ${fmt(c1y)}, ${fmt(x2)} ${fmt(c2y)}, ${fmt(x2)} ${fmt(y2)}`,
    labelX: fmt(labelX),
    labelY: fmt(labelY),
  };
}

/**
 * Orthogonal rounded-elbow bus path from parent bottom `(x1, y1)` to wrapped child top `(x2, y2)`.
 * Row 0 branches horizontally along `splitY`; subsequent rows route cleanly down the left `railX`
 * gutter and enter the horizontal corridor above their row, never crossing over sibling pills.
 */
function busEdgePath(
  x1: number,
  y1: number,
  x2: number,
  y2: number,
  toNodeTop: number,
  rowIndex: number,
  railX: number,
): { path: string; labelX: number; labelY: number } {
  const splitY = y1 + (GAP_Y - CORRIDOR_OFFSET);
  const labelX = fmt(x2);
  const labelY = fmt(toNodeTop - EDGE_LABEL_OFFSET);

  if (rowIndex === 0) {
    const dx = x2 - x1;
    if (Math.abs(dx) < 1) {
      return {
        path: `M ${fmt(x1)} ${fmt(y1)} L ${fmt(x2)} ${fmt(y2)}`,
        labelX,
        labelY,
      };
    }
    const dir = dx > 0 ? 1 : -1;
    const r = Math.max(0, Math.min(CORNER_RADIUS, Math.abs(dx) / 2, splitY - y1, y2 - splitY));
    return {
      path: [
        `M ${fmt(x1)} ${fmt(y1)}`,
        `L ${fmt(x1)} ${fmt(splitY - r)}`,
        `Q ${fmt(x1)} ${fmt(splitY)}, ${fmt(x1 + dir * r)} ${fmt(splitY)}`,
        `L ${fmt(x2 - dir * r)} ${fmt(splitY)}`,
        `Q ${fmt(x2)} ${fmt(splitY)}, ${fmt(x2)} ${fmt(splitY + r)}`,
        `L ${fmt(x2)} ${fmt(y2)}`,
      ].join(" "),
      labelX,
      labelY,
    };
  }

  const corridorY = toNodeTop - CORRIDOR_OFFSET;
  const r = Math.max(
    0,
    Math.min(
      CORNER_RADIUS,
      Math.max(0, x1 - railX) / 2,
      Math.max(0, x2 - railX) / 2,
      Math.max(0, splitY - y1),
      Math.max(0, corridorY - splitY) / 2,
      Math.max(0, y2 - corridorY),
    ),
  );
  return {
    path: [
      `M ${fmt(x1)} ${fmt(y1)}`,
      `L ${fmt(x1)} ${fmt(splitY - r)}`,
      `Q ${fmt(x1)} ${fmt(splitY)}, ${fmt(x1 - r)} ${fmt(splitY)}`,
      `L ${fmt(railX + r)} ${fmt(splitY)}`,
      `Q ${fmt(railX)} ${fmt(splitY)}, ${fmt(railX)} ${fmt(splitY + r)}`,
      `L ${fmt(railX)} ${fmt(corridorY - r)}`,
      `Q ${fmt(railX)} ${fmt(corridorY)}, ${fmt(railX + r)} ${fmt(corridorY)}`,
      `L ${fmt(x2 - r)} ${fmt(corridorY)}`,
      `Q ${fmt(x2)} ${fmt(corridorY)}, ${fmt(x2)} ${fmt(corridorY + r)}`,
      `L ${fmt(x2)} ${fmt(y2)}`,
    ].join(" "),
    labelX,
    labelY,
  };
}

/**
 * Compute a clean wrapped top-down tree layout for the main agent and every sub-agent.
 * Cycles or unknown parents safely fall back to attaching to the main agent root.
 */
export function computeAgentGraphLayout(
  root: GraphRootInput,
  subagents: readonly GraphNodeInput[],
  options?: GraphLayoutOptions,
): AgentGraphLayout {
  const maxWidth =
    options?.maxWidth !== undefined && Number.isFinite(options.maxWidth) && options.maxWidth > 0
      ? Math.floor(options.maxWidth)
      : DEFAULT_MAX_WIDTH;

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

  // Natural deterministic pill widths (before budget clamping).
  const naturalWidthOf = new Map<string, number>();
  naturalWidthOf.set(ROOT_NODE_ID, measurePillWidth(root.label, root.subtitle));
  for (const sub of ordered) {
    naturalWidthOf.set(sub.id, measurePillWidth(sub.label, sub.subtitle));
  }

  // Bottom-up subtree measurement with width-aware sibling wrapping.
  const plans = new Map<string, SubtreePlan>();

  const measureSubtree = (id: string, budget: number, fixedLeafWidth?: number): SubtreePlan => {
    const effectiveBudget = Math.max(MIN_NODE_WIDTH, budget);
    const natural = naturalWidthOf.get(id) ?? MIN_NODE_WIDTH;
    const kids = childrenOf.get(id) ?? [];

    if (kids.length === 0) {
      const ownWidth =
        fixedLeafWidth !== undefined
          ? Math.max(MIN_NODE_WIDTH, Math.min(MAX_NODE_WIDTH, fixedLeafWidth))
          : Math.max(MIN_NODE_WIDTH, Math.min(natural, effectiveBudget));
      const plan: SubtreePlan = {
        ownWidth,
        width: ownWidth,
        height: NODE_HEIGHT,
        rows: [],
        usesRail: false,
      };
      plans.set(id, plan);
      return plan;
    }

    const ownWidth = Math.max(MIN_NODE_WIDTH, Math.min(natural, effectiveBudget));

    // Attempt 1: fit every direct child on a single horizontal row inside `effectiveBudget`.
    const minRowWidth = kids.length * MIN_NODE_WIDTH + (kids.length - 1) * GAP_X;
    if (minRowWidth <= effectiveBudget) {
      const singleCap = Math.max(
        MIN_NODE_WIDTH,
        Math.min(MAX_NODE_WIDTH, Math.floor((effectiveBudget - (kids.length - 1) * GAP_X) / kids.length)),
      );
      let rowWidth = 0;
      let rowHeight = 0;
      for (let i = 0; i < kids.length; i++) {
        const kid = kids[i]!;
        const kidHasChildren = (childrenOf.get(kid)?.length ?? 0) > 0;
        const kidPlan = kidHasChildren
          ? measureSubtree(kid, effectiveBudget)
          : measureSubtree(
              kid,
              effectiveBudget,
              Math.max(MIN_NODE_WIDTH, Math.min(naturalWidthOf.get(kid) ?? MIN_NODE_WIDTH, singleCap)),
            );
        if (i > 0) rowWidth += GAP_X;
        rowWidth += kidPlan.width;
        if (kidPlan.height > rowHeight) rowHeight = kidPlan.height;
      }

      if (rowWidth <= effectiveBudget) {
        const plan: SubtreePlan = {
          ownWidth,
          width: Math.max(ownWidth, rowWidth),
          height: NODE_HEIGHT + GAP_Y + rowHeight,
          rows: [{ items: kids, width: rowWidth, height: rowHeight }],
          usesRail: false,
        };
        plans.set(id, plan);
        return plan;
      }
    }

    // Attempt 2: wrap children into a grid with a left bus rail gutter.
    const gridBudget = Math.max(MIN_NODE_WIDTH, effectiveBudget - RAIL_GUTTER);
    const cols = Math.max(1, Math.floor((gridBudget + GAP_X) / (MIN_NODE_WIDTH + GAP_X)));
    const colWidth = Math.max(
      MIN_NODE_WIDTH,
      Math.min(MAX_NODE_WIDTH, Math.floor((gridBudget - (cols - 1) * GAP_X) / cols)),
    );

    const rows: RowPlan[] = [];
    let curItems: string[] = [];
    let curWidth = 0;
    let curHeight = 0;

    for (const kid of kids) {
      const kidHasChildren = (childrenOf.get(kid)?.length ?? 0) > 0;
      const kidPlan = kidHasChildren ? measureSubtree(kid, gridBudget) : measureSubtree(kid, gridBudget, colWidth);
      const nextWidth = curItems.length === 0 ? kidPlan.width : curWidth + GAP_X + kidPlan.width;
      if (curItems.length > 0 && nextWidth > gridBudget) {
        rows.push({ items: curItems, width: curWidth, height: curHeight });
        curItems = [kid];
        curWidth = kidPlan.width;
        curHeight = kidPlan.height;
      } else {
        curItems.push(kid);
        curWidth = nextWidth;
        if (kidPlan.height > curHeight) curHeight = kidPlan.height;
      }
    }
    if (curItems.length > 0) {
      rows.push({ items: curItems, width: curWidth, height: curHeight });
    }

    const usesRail = rows.length > 1;
    let maxRowWidth = 0;
    let rowsHeight = 0;
    for (let i = 0; i < rows.length; i++) {
      const r = rows[i]!;
      if (r.width > maxRowWidth) maxRowWidth = r.width;
      if (i > 0) rowsHeight += ROW_GAP_Y;
      rowsHeight += r.height;
    }

    const childrenBlockWidth = maxRowWidth + (usesRail ? RAIL_GUTTER : 0);
    const plan: SubtreePlan = {
      ownWidth,
      width: Math.max(ownWidth, childrenBlockWidth),
      height: NODE_HEIGHT + GAP_Y + rowsHeight,
      rows,
      usesRail,
    };
    plans.set(id, plan);
    return plan;
  };

  const rootBudget = Math.max(MIN_NODE_WIDTH, maxWidth - PAD_X * 2);
  const rootPlan = measureSubtree(ROOT_NODE_ID, rootBudget);

  const minCanvas = Math.min(MIN_CANVAS_WIDTH, maxWidth);
  const canvasWidth = Math.max(minCanvas, maxWidth, rootPlan.width + PAD_X * 2);

  // Top-down placement + per-child edge routing metadata.
  const layoutNodes: LayoutNode[] = [];
  const nodePos = new Map<string, LayoutNode>();
  const childEdgeMeta = new Map<string, { usesRail: boolean; rowIndex: number; railX: number }>();

  const place = (id: string, depth: number, boxLeft: number, boxTop: number) => {
    const plan = plans.get(id)!;
    const gridLeft = plan.usesRail ? boxLeft + RAIL_GUTTER : boxLeft;
    const gridWidth = plan.usesRail ? plan.width - RAIL_GUTTER : plan.width;
    const x = fmt(boxLeft + plan.width / 2);
    const y = fmt(boxTop + NODE_HEIGHT / 2);

    const sub = byId.get(id);
    const node: LayoutNode =
      id === ROOT_NODE_ID || !sub
        ? {
            id: ROOT_NODE_ID,
            isRoot: true,
            depth,
            x,
            y,
            width: plan.ownWidth,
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
            width: plan.ownWidth,
            height: NODE_HEIGHT,
            label: sub.label,
            subtitle: sub.subtitle,
            status: sub.status,
          };

    layoutNodes.push(node);
    nodePos.set(id, node);

    if (plan.rows.length === 0) return;

    const railX = gridLeft - RAIL_OFFSET;
    let rowTop = boxTop + NODE_HEIGHT + GAP_Y;

    for (let rowIndex = 0; rowIndex < plan.rows.length; rowIndex++) {
      const row = plan.rows[rowIndex]!;
      // Center single-row children under their parent; left-align wrapped grid rows so columns line up.
      let cursorX = plan.usesRail ? gridLeft : gridLeft + (gridWidth - row.width) / 2;
      for (const kid of row.items) {
        const kidPlan = plans.get(kid)!;
        childEdgeMeta.set(kid, { usesRail: plan.usesRail, rowIndex, railX });
        place(kid, depth + 1, cursorX, rowTop);
        cursorX += kidPlan.width + GAP_X;
      }
      rowTop += row.height + ROW_GAP_Y;
    }
  };

  const startX = (canvasWidth - rootPlan.width) / 2;
  place(ROOT_NODE_ID, 0, startX, PAD_Y);

  // Build edges (smooth cubic Bézier for single-row children, clean left-rail bus for wrapped grids).
  const edges: LayoutEdge[] = [];
  for (const sub of ordered) {
    const parentId = parentOf.get(sub.id) ?? ROOT_NODE_ID;
    const fromNode = nodePos.get(parentId);
    const toNode = nodePos.get(sub.id);
    if (!fromNode || !toNode) continue;

    const y1 = fromNode.y + fromNode.height / 2;
    const toTop = toNode.y - toNode.height / 2;
    const y2 = toTop - ARROW_TIP_GAP;
    const meta = childEdgeMeta.get(sub.id);
    const { path, labelX, labelY } =
      meta && meta.usesRail
        ? busEdgePath(fromNode.x, y1, toNode.x, y2, toTop, meta.rowIndex, meta.railX)
        : cubicEdgePath(fromNode.x, y1, toNode.x, y2);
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

  const canvasHeight = PAD_Y * 2 + rootPlan.height;
  return {
    width: Math.round(canvasWidth),
    height: Math.round(canvasHeight),
    nodes: layoutNodes,
    edges,
  };
}
