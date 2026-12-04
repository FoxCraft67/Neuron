import { memo } from "react";
import { CornerDownRight, MessageSquare, Terminal, Wrench, Zap } from "lucide-react";
import { cn } from "cn";
import type { AgentKind } from "@/bindings/AgentKind";
import type { SubagentNode } from "@/bindings/SubagentNode";
import { VendorLogo } from "@/components/ui/AgentLogo";
import { Badge } from "@/components/ui/badge";
import { LiveTimer } from "@/components/ui/LiveTimer";
import { type MessageKey, t } from "@/i18n";
import { formatTokens } from "@/lib/format";
import { formatModelShort } from "@/lib/models";
import { type GraphNodeStatus, ROOT_NODE_ID } from "./agentGraphLayout";
import { GRAPH_STATUS_META, rootVisualMeta, subagentVisualMeta } from "./agentGraphMeta";

interface AgentNodeDetailsProps {
  chatAgent: AgentKind;
  chatModel: string | null;
  chatTokens: number;
  rootStatus: GraphNodeStatus;
  rootStartedAt: number;
  rootEndedAt: number | null;
  nodes: readonly SubagentNode[];
  selectedId: string;
  onSelect: (id: string) => void;
}

const SOURCE_LABEL: Record<SubagentNode["source"], MessageKey> = {
  task: "chat.agentsSourceTask",
  command: "chat.agentsSourceCommand",
  process: "chat.agentsSourceProcess",
};

/** Details panel for the selected node (main agent or sub-agent). */
export const AgentNodeDetails = memo(function AgentNodeDetails({
  chatAgent,
  chatModel,
  chatTokens,
  rootStatus,
  rootStartedAt,
  rootEndedAt,
  nodes,
  selectedId,
  onSelect,
}: AgentNodeDetailsProps) {
  const selectedSub = selectedId === ROOT_NODE_ID ? null : (nodes.find((n) => n.id === selectedId) ?? null);
  const children = nodes.filter((n) =>
    selectedSub === null
      ? !n.parentNodeId || !nodes.some((other) => other.id === n.parentNodeId)
      : n.parentNodeId === selectedSub.id,
  );

  if (!selectedSub) {
    const meta = rootVisualMeta(chatAgent);
    const statusInfo = GRAPH_STATUS_META[rootStatus];
    const totalMessages = nodes.reduce((sum, n) => sum + Math.max(1, n.messageCount), 0);
    return (
      <section className="rounded-xl border bg-card p-4">
        <div className="flex flex-wrap items-start justify-between gap-2">
          <div className="flex min-w-0 items-center gap-2.5">
            <span className="flex size-8 shrink-0 items-center justify-center rounded-lg border bg-background">
              <VendorLogo vendor={meta.vendor} size={16} />
            </span>
            <div className="min-w-0">
              <div className="flex flex-wrap items-center gap-1.5">
                <h3 className="truncate text-sm font-semibold text-foreground">{meta.label}</h3>
                <Badge variant="outline" className="text-[11px] font-normal text-muted-foreground">
                  {meta.providerLabel}
                </Badge>
                {chatModel && (
                  <Badge
                    variant="secondary"
                    className="max-w-44 truncate font-mono text-[11px] font-normal text-muted-foreground"
                    title={chatModel}
                  >
                    {formatModelShort(chatModel)}
                  </Badge>
                )}
              </div>
              <div className="mt-1 flex flex-wrap items-center gap-2 text-xs text-muted-foreground">
                <span className={cn("inline-flex items-center gap-1.5", statusInfo.textClass)}>
                  <span className={cn("size-1.5 rounded-full", statusInfo.dotClass)} aria-hidden />
                  {t(statusInfo.label)}
                </span>
                <span aria-hidden>·</span>
                <span className="font-mono tabular-nums">{t("chat.agentsTotalSubagents", { n: nodes.length })}</span>
                <span aria-hidden>·</span>
                <span className="font-mono tabular-nums">{t("chat.agentsMessages", { n: totalMessages })}</span>
                {chatTokens > 0 && (
                  <>
                    <span aria-hidden>·</span>
                    <span className="font-mono tabular-nums">{t("chat.tokens", { n: formatTokens(chatTokens) })}</span>
                  </>
                )}
              </div>
            </div>
          </div>
          <LiveTimer
            startedAt={rootStartedAt}
            endedAt={rootStatus === "running" ? null : (rootEndedAt ?? rootStartedAt)}
            className="text-xs text-muted-foreground"
          />
        </div>

        {children.length > 0 && (
          <div className="mt-4 border-t pt-3">
            <div className="mb-2 text-xs font-medium text-muted-foreground">{t("chat.agentsLaunchedSubagents")}</div>
            <div className="flex flex-wrap gap-1.5">
              {children.map((child) => {
                const cMeta = subagentVisualMeta(child, chatAgent);
                const cStatus = GRAPH_STATUS_META[child.status];
                return (
                  <button
                    key={child.id}
                    type="button"
                    onClick={() => onSelect(child.id)}
                    className="inline-flex max-w-full items-center gap-1.5 rounded-lg border bg-background/60 px-2.5 py-1 text-xs text-foreground transition-colors duration-150 hover:bg-accent focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring"
                  >
                    <span className={cn("size-1.5 shrink-0 rounded-full", cStatus.dotClass)} aria-hidden />
                    <VendorLogo vendor={cMeta.vendor} size={12} className="shrink-0" />
                    <span className="truncate">{cMeta.label}</span>
                    {child.messageCount > 1 && (
                      <span className="font-mono text-[10px] tabular-nums text-muted-foreground">
                        {`${child.messageCount}×`}
                      </span>
                    )}
                  </button>
                );
              })}
            </div>
          </div>
        )}
      </section>
    );
  }

  const meta = subagentVisualMeta(selectedSub, chatAgent);
  const statusInfo = GRAPH_STATUS_META[selectedSub.status];

  return (
    <section className="rounded-xl border bg-card p-4">
      <div className="flex flex-wrap items-start justify-between gap-2">
        <div className="flex min-w-0 items-center gap-2.5">
          <span className="flex size-8 shrink-0 items-center justify-center rounded-lg border bg-background">
            <VendorLogo vendor={meta.vendor} size={16} />
          </span>
          <div className="min-w-0">
            <div className="flex flex-wrap items-center gap-1.5">
              <h3 className="truncate text-sm font-semibold text-foreground">{meta.label}</h3>
              <Badge variant="outline" className="text-[11px] font-normal text-muted-foreground">
                {meta.providerLabel}
              </Badge>
              {selectedSub.model && (
                <Badge
                  variant="secondary"
                  className="max-w-44 truncate font-mono text-[11px] font-normal text-muted-foreground"
                  title={selectedSub.model}
                >
                  {formatModelShort(selectedSub.model)}
                </Badge>
              )}
              {selectedSub.subagentType && selectedSub.subagentType !== meta.label && (
                <Badge variant="secondary" className="font-mono text-[11px] font-normal">
                  {selectedSub.subagentType}
                </Badge>
              )}
              <Badge variant="outline" className="text-[11px] font-normal text-muted-foreground">
                {t(SOURCE_LABEL[selectedSub.source])}
              </Badge>
            </div>
            <div className="mt-1 flex flex-wrap items-center gap-x-3 gap-y-1 text-xs text-muted-foreground">
              <span className={cn("inline-flex items-center gap-1.5 font-medium", statusInfo.textClass)}>
                <span className={cn("size-1.5 rounded-full", statusInfo.dotClass)} aria-hidden />
                {t(statusInfo.label)}
              </span>
              <span className="inline-flex items-center gap-1 font-mono tabular-nums">
                <MessageSquare className="size-3 shrink-0" aria-hidden />
                {t("chat.agentsMessages", { n: selectedSub.messageCount })}
              </span>
              {selectedSub.toolUses !== null && (
                <span className="inline-flex items-center gap-1 font-mono tabular-nums">
                  <Wrench className="size-3 shrink-0" aria-hidden />
                  {t("chat.agentsToolsCount", { n: selectedSub.toolUses })}
                </span>
              )}
              {selectedSub.tokens !== null && (
                <span className="inline-flex items-center gap-1 font-mono tabular-nums">
                  <Zap className="size-3 shrink-0" aria-hidden />
                  {t("chat.tokens", { n: formatTokens(selectedSub.tokens) })}
                </span>
              )}
              {selectedSub.lastTool && (
                <span className="truncate font-mono text-[11px]">
                  {t("chat.agentsLastTool", { tool: selectedSub.lastTool })}
                </span>
              )}
            </div>
          </div>
        </div>
        <LiveTimer
          startedAt={selectedSub.startedAt}
          endedAt={selectedSub.status === "running" ? null : (selectedSub.endedAt ?? selectedSub.startedAt)}
          className="shrink-0 text-xs text-muted-foreground"
        />
      </div>

      {/* Command (for CLI / process sub-agents) */}
      {selectedSub.command && (
        <div className="mt-3">
          <div className="mb-1 flex items-center gap-1.5 text-xs font-medium text-muted-foreground">
            <Terminal className="size-3" aria-hidden />
            {t("chat.agentsCommand")}
          </div>
          <pre className="max-h-28 overflow-auto rounded-lg border bg-background/70 px-3 py-2 font-mono text-xs whitespace-pre-wrap break-words text-foreground/90 select-text">
            {selectedSub.command}
          </pre>
        </div>
      )}

      {/* Prompt */}
      <div className="mt-3">
        <div className="mb-1 text-xs font-medium text-muted-foreground">{t("chat.agentsPrompt")}</div>
        {selectedSub.prompt ? (
          <pre className="max-h-44 overflow-auto rounded-lg border bg-background/70 px-3 py-2 font-sans text-xs leading-relaxed whitespace-pre-wrap break-words text-foreground/90 select-text">
            {selectedSub.prompt}
          </pre>
        ) : (
          <p className="text-xs text-muted-foreground/80">{t("chat.agentsNoPrompt")}</p>
        )}
      </div>

      {/* Last output */}
      <div className="mt-3">
        <div className="mb-1 text-xs font-medium text-muted-foreground">{t("chat.agentsLastOutput")}</div>
        {selectedSub.output ? (
          <pre className="max-h-60 overflow-auto rounded-lg border bg-background/70 px-3 py-2 font-mono text-xs leading-relaxed whitespace-pre-wrap break-words text-foreground/90 select-text">
            {selectedSub.output}
          </pre>
        ) : (
          <p className="text-xs text-muted-foreground/80">
            {selectedSub.status === "running" ? t("chat.agentsWorkingOutput") : t("chat.agentsNoOutput")}
          </p>
        )}
      </div>

      {/* Nested child sub-agents */}
      {children.length > 0 && (
        <div className="mt-4 border-t pt-3">
          <div className="mb-2 flex items-center gap-1.5 text-xs font-medium text-muted-foreground">
            <CornerDownRight className="size-3" aria-hidden />
            {t("chat.agentsLaunchedSubagents")}
          </div>
          <div className="flex flex-wrap gap-1.5">
            {children.map((child) => {
              const cMeta = subagentVisualMeta(child, chatAgent);
              const cStatus = GRAPH_STATUS_META[child.status];
              return (
                <button
                  key={child.id}
                  type="button"
                  onClick={() => onSelect(child.id)}
                  className="inline-flex max-w-full items-center gap-1.5 rounded-lg border bg-background/60 px-2.5 py-1 text-xs text-foreground transition-colors duration-150 hover:bg-accent focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring"
                >
                  <span className={cn("size-1.5 shrink-0 rounded-full", cStatus.dotClass)} aria-hidden />
                  <VendorLogo vendor={cMeta.vendor} size={12} className="shrink-0" />
                  <span className="truncate">{cMeta.label}</span>
                  {child.messageCount > 1 && (
                    <span className="font-mono text-[10px] tabular-nums text-muted-foreground">
                      {`${child.messageCount}×`}
                    </span>
                  )}
                </button>
              );
            })}
          </div>
        </div>
      )}
    </section>
  );
});
