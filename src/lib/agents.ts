import type { AgentKind } from "@/bindings/AgentKind";
import { t } from "@/i18n";

export interface AgentMeta {
  label: string;
  short: string;
  /** Tailwind classes — static strings so Tailwind can detect them. */
  text: string;
  bg: string;
  border: string;
  /** CSS color value for SVG fills/strokes. */
  color: string;
}

/** FIXED order — charts stack and legends list agents in this order, never by rank. */
export const AGENT_ORDER: readonly AgentKind[] = ["claude_code", "antigravity", "codex", "generic"];

/** Brand names are never translated; `label` of the generic CLI is a getter so it follows the language. */
export const AGENTS: Record<AgentKind, AgentMeta> = {
  claude_code: {
    label: "Claude Code",
    short: "Claude",
    text: "text-agent-claude",
    bg: "bg-agent-claude",
    border: "border-agent-claude",
    color: "var(--color-agent-claude)",
  },
  antigravity: {
    label: "Antigravity",
    short: "Antigravity",
    text: "text-agent-antigravity",
    bg: "bg-agent-antigravity",
    border: "border-agent-antigravity",
    color: "var(--color-agent-antigravity)",
  },
  codex: {
    label: "Codex",
    short: "Codex",
    text: "text-agent-codex",
    bg: "bg-agent-codex",
    border: "border-agent-codex",
    color: "var(--color-agent-codex)",
  },
  generic: {
    get label() {
      return t("shell.agentGeneric");
    },
    short: "CLI",
    text: "text-agent-generic",
    bg: "bg-agent-generic",
    border: "border-agent-generic",
    color: "var(--color-agent-generic)",
  },
};

/** Safe lookup resistant to unknown agent kinds emitted by newer paired hosts. */
export function agentMeta(agent: AgentKind | string | undefined | null): AgentMeta {
  if (agent && agent in AGENTS) return AGENTS[agent as AgentKind];
  return AGENTS.generic;
}

// Costs: see `components/ui/CostLabel` — Claude Code reports its cost, Codex/Antigravity are estimated by the
// backend from the public API price (`src-tauri/src/pricing.rs`).
