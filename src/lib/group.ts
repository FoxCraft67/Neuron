/** Group chats: helpers shared by the views (kept free of app imports: tested with `node --test`). */
import type { AgentKind } from "../bindings/AgentKind.ts";
import type { GroupState } from "../bindings/GroupState.ts";
import type { ProviderCatalog } from "../bindings/ProviderCatalog.ts";
import type { ThreadStatus } from "../bindings/ThreadStatus.ts";
import { findModel } from "./modelEffort.ts";

/** Same bounds as `group::MEMBERS` in Rust. */
export const MAX_GROUP_MEMBERS = 4;
/** Agents that can join a group (generic CLIs have no shared tools). */
export const GROUP_AGENTS: readonly AgentKind[] = ["claude_code", "antigravity", "codex"];
const TURN_LIMITS: readonly number[] = [3, 6, 10, 20, 50];

/** Choices of the turn limit, the current one included; 0 (no limit) comes last. */
export function turnChoices(current: number): number[] {
  const limits = new Set(TURN_LIMITS);
  if (current > 0) limits.add(current);
  return [...limits].sort((a, b) => a - b).concat(0);
}

const IDLE: readonly ThreadStatus[] = ["idle", "done", "error", "cancelled"];

/** Agents at work in a group; undefined for an ordinary chat. */
export function runningAgents(group: GroupState | null | undefined): number | undefined {
  return group ? group.members.filter((m) => !IDLE.includes(m.status)).length : undefined;
}

/** Name of a participant whose model is unknown. */
const PROVIDER_NAME: Record<AgentKind, string> = {
  claude_code: "Claude",
  antigravity: "Antigravity",
  codex: "Codex",
  generic: "CLI",
};

/** « Opus-5.6 », « GPT-6-Luna »: name given by a model (null: the CLI's default one). Like `names::model_name` in Rust. */
export function modelName(providers: readonly ProviderCatalog[], agent: AgentKind, model: string | null): string {
  const id = model || providers.find((p) => p.agent === agent)?.defaultModel;
  if (!id) return PROVIDER_NAME[agent];
  const known = findModel(providers, agent, id)?.label;
  const label = known ?? id;
  const name = (label.split(/[([]/)[0] ?? "")
    .trim()
    .replace(/^claude[ -]/i, "")
    .replace(/[^\p{L}\p{N}._]+/gu, "-")
    .replace(/^[-._]+|[-._]+$/g, "");
  if (!name) return PROVIDER_NAME[agent];
  if (known) return name;
  // A bare model id has no capitals: `gpt-6.1-sol` → `GPT-6.1-Sol`.
  return name
    .split("-")
    .map((word) => (word === "gpt" ? "GPT" : word.charAt(0).toUpperCase() + word.slice(1)))
    .join("-");
}

/** Names the participants will get (same rules as `group::names` in Rust). */
export function groupHandles(
  members: readonly { agent: AgentKind; model: string | null }[],
  providers: readonly ProviderCatalog[],
): string[] {
  const names: string[] = [];
  for (const m of members) {
    const base = modelName(providers, m.agent, m.model);
    let name = base;
    for (let n = 2; names.some((o) => o.toLowerCase() === name.toLowerCase()); n++) name = `${base}-${n}`;
    names.push(name);
  }
  return names;
}

/** Someone who can be mentioned. */
export interface MentionTarget {
  handle: string;
  agent: AgentKind;
}

const EVERYONE = ["all", "tous", "everyone", "everybody"];
const ALIASES: Record<string, AgentKind> = {
  claude: "claude_code",
  codex: "codex",
  chatgpt: "codex",
  gpt: "codex",
  antigravity: "antigravity",
  gemini: "antigravity",
};

function isMention(word: string, targets: readonly MentionTarget[]): boolean {
  const name = word.toLowerCase();
  if (EVERYONE.includes(name)) return true;
  if (targets.some(({ handle }) => handle.toLowerCase() === name)) return true;
  if (targets.some(({ handle }) => handle.toLowerCase().startsWith(name) && /[-._]/.test(handle[name.length] ?? ""))) return true;
  const alias = /^([a-z]+)(?:-(\d+))?$/.exec(name);
  const agent = alias?.[1] ? ALIASES[alias[1]] : undefined;
  const nth = Number(alias?.[2] ?? 1);
  return agent !== undefined && nth >= 1 && targets.filter((m) => m.agent === agent).length >= nth;
}

/** Where `text` mentions a participant or everyone (same rules as `names::mentions` in Rust). */
export function findMentions(text: string, targets: readonly MentionTarget[]): { start: number; end: number }[] {
  const found: { start: number; end: number }[] = [];
  for (const m of text.matchAll(/(?<![\p{L}\p{N}`/])@([\p{L}\p{N}._-]+)(?!\/)/gu)) {
    const raw = m[1] ?? "";
    // The lookahead may have cut `@types/node` short.
    if (text[m.index + 1 + raw.length] === "/" || /^[\p{L}\p{N}._-]/u.test(text.slice(m.index + 1 + raw.length))) continue;
    const word = raw.replace(/[-._]+$/, "");
    if (word && isMention(word, targets)) found.push({ start: m.index, end: m.index + 1 + word.length });
  }
  return found;
}

/** `@…` being typed right before the caret: where it starts and what follows the `@`. */
export function mentionAt(text: string, caret: number): { start: number; query: string } | null {
  const match = /(?:^|[\s([{,;:])@([\p{L}\p{N}._-]*)$/u.exec(text.slice(0, caret));
  if (!match) return null;
  const query = match[1] ?? "";
  return { start: caret - query.length - 1, query };
}
