import { memo, useEffect, useState } from "react";
import { cn } from "cn";
import type { AgentKind } from "@/bindings/AgentKind";
import { VendorLogo } from "@/components/ui/AgentLogo";
import { t } from "@/i18n";
import { STATUS } from "@/lib/status";
import { EMPTY_GRAPH_NODES, useAgentGraph } from "@/stores/agentGraph";
import { useLive } from "@/stores/live";
import { type GraphNodeStatus, ROOT_NODE_ID } from "./agentGraphLayout";
import { GRAPH_STATUS_META, rootVisualMeta, subagentVisualMeta } from "./agentGraphMeta";
import { AgentGraphSvg } from "./AgentGraphSvg";
import { AgentNodeDetails } from "./AgentNodeDetails";

function threadToGraphStatus(status: keyof typeof STATUS | undefined): GraphNodeStatus {
  if (!status) return "idle";
  if (STATUS[status].active) return "running";
  if (status === "error" || status === "cancelled") return "failed";
  if (status === "done") return "completed";
  return "idle";
}

/**
 * Full "Agents" view of a chat:
 * - Compact scrollable row of agent chips at the top (ideal on phone / small screens & quick switching)
 * - Dependency-free SVG graph with curved message-weighted edges
 * - Selected node details panel below (prompt, output, tool count, tokens, elapsed time)
 */
export const AgentsGraphView = memo(function AgentsGraphView({
  threadId,
  agent,
}: {
  threadId: string;
  agent: AgentKind;
}) {
  const nodes = useAgentGraph((s) => s.threads[threadId]?.nodes ?? EMPTY_GRAPH_NODES);
  const liveStatus = useLive((s) => s.threads[threadId]?.status);
  const liveModel = useLive((s) => s.threads[threadId]?.model ?? null);
  const liveTokens = useLive((s) => s.threads[threadId]?.tokens ?? 0);
  const [fallbackStart] = useState(() => Date.now());
  const rawRootStartedAt = useLive((s) => s.threads[threadId]?.runStartedAt ?? null);
  const rootStartedAt = rawRootStartedAt ?? fallbackStart;
  const rootEndedAt = useLive((s) => s.threads[threadId]?.endedAt ?? null);

  const [selectedId, setSelectedId] = useState<string>(() => {
    const running = nodes.find((n) => n.status === "running");
    return running?.id ?? nodes[nodes.length - 1]?.id ?? ROOT_NODE_ID;
  });

  // Reset selection if the chat changes or the selected node disappeared.
  useEffect(() => {
    if (selectedId === ROOT_NODE_ID) return;
    if (!nodes.some((n) => n.id === selectedId)) {
      const running = nodes.find((n) => n.status === "running");
      setSelectedId(running?.id ?? nodes[nodes.length - 1]?.id ?? ROOT_NODE_ID);
    }
  }, [threadId, nodes, selectedId]);

  const rootStatus = threadToGraphStatus(liveStatus);
  const rootMeta = rootVisualMeta(agent);
  const rootStatusMeta = GRAPH_STATUS_META[rootStatus];

  return (
    <div className="flex min-w-0 flex-col gap-3 pb-2">
      {/* Compact chip bar — always handy on phone / narrow screens, and quick jumper on desktop */}
      <div
        role="listbox"
        aria-label={t("chat.agentsChipsAria")}
        className="flex items-center gap-1.5 overflow-x-auto pb-1"
      >
        <button
          type="button"
          role="option"
          aria-selected={selectedId === ROOT_NODE_ID}
          onClick={() => setSelectedId(ROOT_NODE_ID)}
          className={cn(
            "inline-flex shrink-0 items-center gap-1.5 rounded-full border px-2.5 py-1 text-xs transition-colors duration-150 focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring",
            selectedId === ROOT_NODE_ID
              ? "border-ring bg-accent text-foreground"
              : "bg-card text-muted-foreground hover:bg-accent/60 hover:text-foreground",
          )}
        >
          <span className={cn("size-1.5 shrink-0 rounded-full", rootStatusMeta.dotClass)} aria-hidden />
          <VendorLogo vendor={rootMeta.vendor} size={12} className="shrink-0" />
          <span className="font-medium">{rootMeta.label}</span>
        </button>

        {nodes.map((node) => {
          const meta = subagentVisualMeta(node, agent);
          const statusMeta = GRAPH_STATUS_META[node.status];
          const selected = selectedId === node.id;
          return (
            <button
              key={node.id}
              type="button"
              role="option"
              aria-selected={selected}
              onClick={() => setSelectedId(node.id)}
              title={meta.label}
              className={cn(
                "inline-flex max-w-48 shrink-0 items-center gap-1.5 rounded-full border px-2.5 py-1 text-xs transition-colors duration-150 focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring",
                selected
                  ? "border-ring bg-accent text-foreground"
                  : "bg-card text-muted-foreground hover:bg-accent/60 hover:text-foreground",
              )}
            >
              <span className={cn("size-1.5 shrink-0 rounded-full", statusMeta.dotClass)} aria-hidden />
              <VendorLogo vendor={meta.vendor} size={12} className="shrink-0" />
              <span className="truncate font-medium">{meta.label}</span>
              {node.messageCount > 1 && (
                <span className="font-mono text-[10px] tabular-nums opacity-75">{`${node.messageCount}×`}</span>
              )}
            </button>
          );
        })}
      </div>

      {/* SVG dependency-free layered graph */}
      <AgentGraphSvg
        chatAgent={agent}
        chatModel={liveModel}
        rootStatus={rootStatus}
        rootStartedAt={rootStartedAt}
        rootEndedAt={rootEndedAt}
        nodes={nodes}
        selectedId={selectedId}
        onSelect={setSelectedId}
      />

      {/* Selected node details panel */}
      <AgentNodeDetails
        chatAgent={agent}
        chatModel={liveModel}
        chatTokens={liveTokens}
        rootStatus={rootStatus}
        rootStartedAt={rootStartedAt}
        rootEndedAt={rootEndedAt}
        nodes={nodes}
        selectedId={selectedId}
        onSelect={setSelectedId}
      />
    </div>
  );
});
