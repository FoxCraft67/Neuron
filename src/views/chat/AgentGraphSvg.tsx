import { memo, useEffect, useId, useMemo, useRef, useState } from "react";
import type { AgentKind } from "@/bindings/AgentKind";
import type { SubagentNode } from "@/bindings/SubagentNode";
import { VendorLogo } from "@/components/ui/AgentLogo";
import { useNow } from "@/hooks/useNow";
import { t } from "@/i18n";
import { AGENTS } from "@/lib/agents";
import { formatElapsed } from "@/lib/format";
import { formatModelShort } from "@/lib/models";
import { IS_LINUX } from "@/lib/platform";
import {
  computeAgentGraphLayout,
  DEFAULT_MAX_WIDTH,
  type GraphNodeInput,
  type GraphNodeStatus,
  type LayoutNode,
  ROOT_NODE_ID,
} from "./agentGraphLayout";
import {
  GRAPH_STATUS_META,
  type NodeVisualMeta,
  presentAgentKinds,
  rootVisualMeta,
  subagentVisualMeta,
} from "./agentGraphMeta";

interface AgentGraphSvgProps {
  chatAgent: AgentKind;
  chatModel: string | null;
  rootStatus: GraphNodeStatus;
  rootStartedAt: number;
  rootEndedAt: number | null;
  nodes: readonly SubagentNode[];
  selectedId: string;
  onSelect: (id: string) => void;
}

function truncateText(text: string, maxChars: number): string {
  const limit = Math.max(2, maxChars);
  return text.length <= limit ? text : `${text.slice(0, limit - 1)}…`;
}

/** Leaf timer inside an SVG pill so only running nodes tick (shared clock). */
function SvgElapsed({
  startedAt,
  endedAt,
  prefix,
  x,
  y,
  maxChars,
}: {
  startedAt: number;
  endedAt: number | null;
  prefix: string;
  x: number;
  y: number;
  maxChars: number;
}) {
  if (endedAt !== null) {
    const text = `${prefix} · ${formatElapsed(endedAt - startedAt)}`;
    return (
      <text
        x={x}
        y={y}
        fontSize={10.5}
        fill="var(--muted-foreground)"
        fontFamily="var(--font-mono)"
        style={{ fontVariantNumeric: "tabular-nums" }}
      >
        {truncateText(text, maxChars)}
      </text>
    );
  }
  return <SvgRunningElapsed startedAt={startedAt} prefix={prefix} x={x} y={y} maxChars={maxChars} />;
}

function SvgRunningElapsed({
  startedAt,
  prefix,
  x,
  y,
  maxChars,
}: {
  startedAt: number;
  prefix: string;
  x: number;
  y: number;
  maxChars: number;
}) {
  const now = useNow(1000);
  const text = `${prefix} · ${formatElapsed(now - startedAt)}`;
  return (
    <text
      x={x}
      y={y}
      fontSize={10.5}
      fill="var(--muted-foreground)"
      fontFamily="var(--font-mono)"
      style={{ fontVariantNumeric: "tabular-nums" }}
    >
      {truncateText(text, maxChars)}
    </text>
  );
}

/**
 * Dependency-free SVG graph of the main agent and its sub-agents / roles.
 * Rounded pill nodes keep a fixed readable size (1:1 CSS pixels), wrap into rows matching the
 * container width (measured via ResizeObserver), and scroll vertically when tall.
 */
export const AgentGraphSvg = memo(function AgentGraphSvg({
  chatAgent,
  chatModel,
  rootStatus,
  rootStartedAt,
  rootEndedAt,
  nodes,
  selectedId,
  onSelect,
}: AgentGraphSvgProps) {
  const uid = useId().replace(/:/g, "");
  const dotPatternId = `ag-dots-${uid}`;
  const arrowMutedId = `ag-arrow-${uid}`;
  const arrowLiveId = `ag-arrow-live-${uid}`;
  const arrowActiveId = `ag-arrow-sel-${uid}`;

  const canvasRef = useRef<HTMLDivElement>(null);
  const [containerWidth, setContainerWidth] = useState<number | null>(null);

  useEffect(() => {
    const el = canvasRef.current;
    if (!el) return;
    const applyWidth = (raw: number) => {
      const next = Math.floor(raw);
      if (next > 0) {
        setContainerWidth((prev) => (prev === next ? prev : next));
      }
    };
    if (typeof ResizeObserver === "undefined") {
      applyWidth(el.clientWidth);
      return;
    }
    const observer = new ResizeObserver((entries) => {
      for (const entry of entries) {
        applyWidth(entry.contentRect.width);
      }
    });
    observer.observe(el);
    return () => observer.disconnect();
  }, []);

  const rootMeta = useMemo(() => rootVisualMeta(chatAgent), [chatAgent]);
  const visualById = useMemo(() => {
    const map = new Map<string, NodeVisualMeta>();
    map.set(ROOT_NODE_ID, rootMeta);
    for (const node of nodes) {
      map.set(node.id, subagentVisualMeta(node, chatAgent));
    }
    return map;
  }, [nodes, chatAgent, rootMeta]);

  const nodeById = useMemo(() => {
    const map = new Map<string, SubagentNode>();
    for (const node of nodes) map.set(node.id, node);
    return map;
  }, [nodes]);

  const maxWidth = containerWidth ?? DEFAULT_MAX_WIDTH;

  const layout = useMemo(() => {
    const rootSubPrefix = chatModel ? formatModelShort(chatModel) : rootMeta.providerLabel;
    const inputs: GraphNodeInput[] = nodes.map((n) => {
      const vis = visualById.get(n.id);
      const subPrefix = n.model ? formatModelShort(n.model) : (vis?.providerLabel ?? "");
      return {
        id: n.id,
        parentNodeId: n.parentNodeId,
        label: vis?.label ?? n.role,
        subtitle: `${subPrefix} · 0:00`,
        status: n.status,
        messageCount: n.messageCount,
        startedAt: n.startedAt,
      };
    });
    return computeAgentGraphLayout(
      {
        label: rootMeta.label,
        subtitle: `${rootSubPrefix} · 0:00`,
        status: rootStatus,
      },
      inputs,
      { maxWidth },
    );
  }, [nodes, visualById, rootMeta, chatModel, rootStatus, maxWidth]);

  // Paint muted edges first so active/selected edges always appear cleanly on top of shared rails.
  const orderedEdges = useMemo(() => {
    const muted = [];
    const prominent = [];
    for (const edge of layout.edges) {
      if (edge.active || edge.from === selectedId || edge.to === selectedId) {
        prominent.push(edge);
      } else {
        muted.push(edge);
      }
    }
    return [...muted, ...prominent];
  }, [layout.edges, selectedId]);

  const legendKinds = useMemo(() => presentAgentKinds(chatAgent, nodes), [chatAgent, nodes]);
  const runningCount = useMemo(() => nodes.filter((n) => n.status === "running").length, [nodes]);
  const doneCount = useMemo(() => nodes.filter((n) => n.status === "completed").length, [nodes]);
  const failedCount = useMemo(() => nodes.filter((n) => n.status === "failed").length, [nodes]);

  const renderPill = (node: LayoutNode) => {
    const vis = visualById.get(node.id) ?? rootMeta;
    const raw = nodeById.get(node.id);
    const statusInfo = GRAPH_STATUS_META[node.status];
    const selected = selectedId === node.id;
    const left = node.x - node.width / 2;
    const top = node.y - node.height / 2;
    const radius = node.height / 2;
    const strokeColor = selected
      ? "var(--foreground)"
      : node.status === "running"
        ? "var(--live)"
        : node.status === "failed"
          ? "var(--destructive)"
          : "var(--border)";
    const maxTitleChars = Math.max(8, Math.floor((node.width - 52) / 7));
    const maxSubChars = Math.max(10, Math.floor((node.width - 40) / 6.3));
    const startedAt = node.isRoot ? rootStartedAt : (raw?.startedAt ?? rootStartedAt);
    const endedAt = node.isRoot
      ? rootStatus === "running"
        ? null
        : (rootEndedAt ?? rootStartedAt)
      : raw?.status === "running"
        ? null
        : (raw?.endedAt ?? raw?.startedAt ?? rootStartedAt);

    const fullModel = node.isRoot ? chatModel : (raw?.model ?? null);
    const subPrefix = fullModel ? formatModelShort(fullModel) : vis.providerLabel;
    const tooltipMeta = fullModel ? `${vis.providerLabel} · ${fullModel}` : vis.providerLabel;

    return (
      <g
        key={node.id}
        role="button"
        tabIndex={0}
        aria-pressed={selected}
        aria-label={`${vis.label} — ${tooltipMeta} (${t(statusInfo.label)})`}
        onClick={() => onSelect(node.id)}
        onKeyDown={(e) => {
          if (e.key === "Enter" || e.key === " ") {
            e.preventDefault();
            onSelect(node.id);
          }
        }}
        className="cursor-pointer outline-none focus-visible:opacity-95"
      >
        <title>{`${vis.label} (${tooltipMeta}) — ${t(statusInfo.label)}`}</title>
        {/* Soft selection halo (static, no blur filter for WebKitGTK perf). */}
        {selected && (
          <rect
            x={left - 3}
            y={top - 3}
            width={node.width + 6}
            height={node.height + 6}
            rx={radius + 3}
            fill="none"
            stroke="var(--ring)"
            strokeOpacity={0.55}
            strokeWidth={1.5}
          />
        )}
        <rect
          x={left}
          y={top}
          width={node.width}
          height={node.height}
          rx={radius}
          fill={selected ? "var(--accent)" : "var(--card)"}
          stroke={strokeColor}
          strokeWidth={selected ? 1.5 : 1}
          style={IS_LINUX ? undefined : { transition: "fill 150ms, stroke 150ms" }}
        />
        {/* Provider identity dot on the left rim (always paired with provider label below). */}
        <circle cx={left + 14} cy={node.y - 7} r={3} fill={vis.color} />
        {/* Agent logo */}
        <g transform={`translate(${left + 21}, ${node.y - 14})`}>
          <VendorLogo vendor={vis.vendor} size={14} className="text-foreground" />
        </g>
        {/* Role / description */}
        <text
          x={left + 40}
          y={node.y - 3}
          fontSize={12}
          fontWeight={600}
          fill="var(--foreground)"
          fontFamily="var(--font-sans)"
        >
          {truncateText(vis.label, maxTitleChars)}
        </text>
        {/* Status dot + model (or provider) label + elapsed time */}
        <circle cx={left + 18} cy={node.y + 11} r={3} fill={statusInfo.svgColor} />
        <SvgElapsed
          startedAt={startedAt}
          endedAt={endedAt}
          prefix={subPrefix}
          x={left + 26}
          y={node.y + 14.5}
          maxChars={maxSubChars}
        />
      </g>
    );
  };

  return (
    <div className="min-w-0 overflow-hidden rounded-xl border bg-card">
      {/* Legend (fixed AGENT_ORDER) + live status summary */}
      <div className="flex flex-wrap items-center justify-between gap-2 border-b px-3.5 py-2 text-xs">
        <div className="flex flex-wrap items-center gap-3">
          {legendKinds.map((kind) => (
            <span key={kind} className="inline-flex items-center gap-1.5 text-muted-foreground">
              <span
                className="size-2 shrink-0 rounded-full"
                style={{ backgroundColor: AGENTS[kind].color }}
                aria-hidden
              />
              <span>{AGENTS[kind].label}</span>
            </span>
          ))}
        </div>
        <div className="flex items-center gap-2.5 font-mono text-[11px] tabular-nums text-muted-foreground">
          {runningCount > 0 && (
            <span className="inline-flex items-center gap-1 text-live">
              <span className="size-1.5 rounded-full bg-live" aria-hidden />
              {t("chat.agentsRunningCount", { n: runningCount })}
            </span>
          )}
          {doneCount > 0 && (
            <span className="inline-flex items-center gap-1 text-ok">
              <span className="size-1.5 rounded-full bg-ok" aria-hidden />
              {t("chat.agentsDoneCount", { n: doneCount })}
            </span>
          )}
          {failedCount > 0 && (
            <span className="inline-flex items-center gap-1 text-destructive">
              <span className="size-1.5 rounded-full bg-destructive" aria-hidden />
              {t("chat.agentsFailedCount", { n: failedCount })}
            </span>
          )}
        </div>
      </div>

      {/* Vertically scrollable 1:1 canvas; width matches the container so no horizontal scrollbar appears */}
      <div ref={canvasRef} className="max-h-[min(60vh,520px)] overflow-y-auto overflow-x-auto bg-background/40">
        <svg
          role="img"
          aria-label={t("chat.agentsGraphAria")}
          viewBox={`0 0 ${layout.width} ${layout.height}`}
          width={layout.width}
          height={layout.height}
          className="mx-auto block select-none"
        >
          <defs>
            <pattern id={dotPatternId} width={18} height={18} patternUnits="userSpaceOnUse">
              <circle cx={2} cy={2} r={1} fill="var(--border)" fillOpacity={0.65} />
            </pattern>
            <marker
              id={arrowMutedId}
              viewBox="0 0 10 10"
              refX={7}
              refY={5}
              markerWidth={6}
              markerHeight={6}
              orient="auto-start-reverse"
            >
              <path d="M 1 2 L 8 5 L 1 8 z" fill="var(--muted-foreground)" fillOpacity={0.65} />
            </marker>
            <marker
              id={arrowLiveId}
              viewBox="0 0 10 10"
              refX={7}
              refY={5}
              markerWidth={6}
              markerHeight={6}
              orient="auto-start-reverse"
            >
              <path d="M 1 2 L 8 5 L 1 8 z" fill="var(--live)" />
            </marker>
            <marker
              id={arrowActiveId}
              viewBox="0 0 10 10"
              refX={7}
              refY={5}
              markerWidth={6}
              markerHeight={6}
              orient="auto-start-reverse"
            >
              <path d="M 1 2 L 8 5 L 1 8 z" fill="var(--foreground)" />
            </marker>
          </defs>

          <rect x={0} y={0} width={layout.width} height={layout.height} fill={`url(#${dotPatternId})`} />

          {/* Directed edges */}
          <g>
            {orderedEdges.map((edge) => {
              const highlighted = edge.from === selectedId || edge.to === selectedId;
              const stroke = edge.active
                ? "var(--live)"
                : highlighted
                  ? "var(--foreground)"
                  : "var(--muted-foreground)";
              const marker = edge.active
                ? `url(#${arrowLiveId})`
                : highlighted
                  ? `url(#${arrowActiveId})`
                  : `url(#${arrowMutedId})`;
              return (
                <g key={edge.id}>
                  <path
                    d={edge.path}
                    fill="none"
                    stroke={stroke}
                    strokeOpacity={edge.active || highlighted ? 0.9 : 0.45}
                    strokeWidth={edge.strokeWidth}
                    strokeLinecap="round"
                    strokeLinejoin="round"
                    markerEnd={marker}
                    style={IS_LINUX ? undefined : { transition: "stroke 150ms, stroke-opacity 150ms" }}
                  />
                  {edge.messages > 1 && (
                    <g transform={`translate(${edge.labelX}, ${edge.labelY})`}>
                      <rect
                        x={-13}
                        y={-8}
                        width={26}
                        height={16}
                        rx={8}
                        fill="var(--card)"
                        stroke={stroke}
                        strokeOpacity={0.7}
                        strokeWidth={1}
                      />
                      <text
                        x={0}
                        y={3.5}
                        textAnchor="middle"
                        fontSize={10}
                        fontWeight={600}
                        fontFamily="var(--font-mono)"
                        fill="var(--foreground)"
                        style={{ fontVariantNumeric: "tabular-nums" }}
                      >
                        {`${edge.messages}×`}
                      </text>
                    </g>
                  )}
                </g>
              );
            })}
          </g>

          {/* Pill nodes */}
          <g>{layout.nodes.map(renderPill)}</g>
        </svg>
      </div>
    </div>
  );
});
