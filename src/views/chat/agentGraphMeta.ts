import type { AgentKind } from "@/bindings/AgentKind";
import type { SubagentNode } from "@/bindings/SubagentNode";
import type { Vendor } from "@/components/ui/AgentLogo";
import { type MessageKey, t } from "@/i18n";
import { AGENT_ORDER, AGENTS } from "@/lib/agents";
import type { GraphNodeStatus } from "./agentGraphLayout";

interface CliDisplay {
  label: string;
  vendor: Vendor;
  kind: AgentKind;
}

const CLI_DISPLAY: Record<string, CliDisplay> = {
  claude: { label: "Claude Code", vendor: "anthropic", kind: "claude_code" },
  antigravity: { label: "Antigravity", vendor: "google", kind: "antigravity" },
  codex: { label: "Codex", vendor: "openai", kind: "codex" },
  gemini: { label: "Gemini CLI", vendor: "google", kind: "generic" },
  cursor: { label: "Cursor Agent", vendor: "other", kind: "generic" },
  opencode: { label: "OpenCode", vendor: "other", kind: "generic" },
  aider: { label: "Aider", vendor: "other", kind: "generic" },
  qwen: { label: "Qwen Code", vendor: "other", kind: "generic" },
  goose: { label: "Goose", vendor: "other", kind: "generic" },
  amp: { label: "Amp", vendor: "other", kind: "generic" },
  crush: { label: "Crush", vendor: "other", kind: "generic" },
  copilot: { label: "Copilot CLI", vendor: "other", kind: "generic" },
};

const AGENT_TO_VENDOR: Record<AgentKind, Vendor> = {
  claude_code: "anthropic",
  antigravity: "google",
  codex: "openai",
  generic: "other",
};

export interface NodeVisualMeta {
  /** Role or short description displayed on the pill. */
  label: string;
  /** Provider/CLI name (always shown alongside color so identity never relies on color alone). */
  providerLabel: string;
  vendor: Vendor;
  kind: AgentKind;
  /** CSS token color from `AGENTS` (never hardcoded hex). */
  color: string;
}

export function rootVisualMeta(chatAgent: AgentKind): NodeVisualMeta {
  const meta = AGENTS[chatAgent];
  return {
    label: t("chat.agentsMainRole"),
    providerLabel: meta.label,
    vendor: AGENT_TO_VENDOR[chatAgent],
    kind: chatAgent,
    color: meta.color,
  };
}

export function subagentVisualMeta(node: SubagentNode, chatAgent: AgentKind): NodeVisualMeta {
  const known = node.agent ? CLI_DISPLAY[node.agent] : undefined;
  if (known) {
    return {
      label: node.role || node.subagentType || known.label,
      providerLabel: known.label,
      vendor: known.vendor,
      kind: known.kind,
      color: AGENTS[known.kind].color,
    };
  }
  if (node.source === "task") {
    const meta = AGENTS[chatAgent];
    return {
      label: node.role || node.subagentType || t("shell.subagentFallback"),
      providerLabel: meta.label,
      vendor: AGENT_TO_VENDOR[chatAgent],
      kind: chatAgent,
      color: meta.color,
    };
  }
  const kind: AgentKind = "generic";
  return {
    label: node.role || node.agent || t("shell.subagentUnknown"),
    providerLabel: node.agent ?? AGENTS.generic.label,
    vendor: "other",
    kind,
    color: AGENTS[kind].color,
  };
}

/** Agent kinds present in the graph, strictly ordered by `AGENT_ORDER`. */
export function presentAgentKinds(chatAgent: AgentKind, nodes: readonly SubagentNode[]): AgentKind[] {
  const set = new Set<AgentKind>([chatAgent]);
  for (const node of nodes) {
    set.add(subagentVisualMeta(node, chatAgent).kind);
  }
  return AGENT_ORDER.filter((k) => set.has(k));
}

export const GRAPH_STATUS_META: Record<
  GraphNodeStatus,
  { label: MessageKey; dotClass: string; textClass: string; svgColor: string }
> = {
  running: {
    label: "chat.agentsStatusRunning",
    dotClass: "bg-live",
    textClass: "text-live",
    svgColor: "var(--live)",
  },
  completed: {
    label: "chat.agentsStatusCompleted",
    dotClass: "bg-ok",
    textClass: "text-ok",
    svgColor: "var(--ok)",
  },
  failed: {
    label: "chat.agentsStatusFailed",
    dotClass: "bg-destructive",
    textClass: "text-destructive",
    svgColor: "var(--destructive)",
  },
  idle: {
    label: "chat.agentsStatusIdle",
    dotClass: "bg-muted-foreground/60",
    textClass: "text-muted-foreground",
    svgColor: "var(--muted-foreground)",
  },
};
