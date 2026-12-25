import assert from "node:assert/strict";
import test from "node:test";
import type { GroupState } from "../bindings/GroupState.ts";
import type { ProviderCatalog } from "../bindings/ProviderCatalog.ts";
import type { ThreadStatus } from "../bindings/ThreadStatus.ts";
import { findMentions, groupHandles, mentionAt, type MentionTarget, runningAgents, turnChoices } from "./group.ts";

function group(...statuses: ThreadStatus[]): GroupState {
  return {
    phase: "running",
    maxTurns: 6,
    tasks: [],
    members: statuses.map((status, i) => ({
      threadId: `m${i}`,
      handle: `A${i}`,
      agent: "codex",
      model: null,
      effort: null,
      status,
      turns: 1,
    })),
  };
}

test("counts the agents at work, waiting for an approval included", () => {
  assert.equal(runningAgents(null), undefined);
  assert.equal(runningAgents(group("done", "error", "cancelled", "idle")), 0);
  assert.equal(runningAgents(group("starting", "awaiting_approval", "done")), 2);
});

test("names participants like the backend", () => {
  const model = (id: string, label: string, effortModels: Record<string, string> | null = null) => ({
    id, label, hint: null, vendor: "other", efforts: [], defaultEffort: null, effortModels,
  });
  const providers: ProviderCatalog[] = [
    { agent: "claude_code", label: "", available: true, note: null, defaultModel: "claude-opus-5-6",
      models: [model("claude-opus-5-6", "Claude Opus 5.6 (1M)")] },
    { agent: "antigravity", label: "", available: true, note: null,
      models: [model("gemini-4-neon", "Gemini Neon", { high: "gemini-4-neon-high" })] },
  ];
  const members = [
    { agent: "claude_code" as const, model: null },
    { agent: "codex" as const, model: null },
    { agent: "claude_code" as const, model: "claude-opus-5-6" },
    { agent: "antigravity" as const, model: "gemini-4-neon-high" },
  ];
  assert.deepEqual(groupHandles(members, providers), ["Opus-5.6", "Codex", "Opus-5.6-2", "Gemini-Neon"]);
  assert.deepEqual(groupHandles(members, []), ["Claude", "Codex", "Opus-5-6", "Gemini-4-Neon-High"]);
});

test("finds mentions like the backend", () => {
  const targets: MentionTarget[] = [
    { handle: "Opus-5.6", agent: "claude_code" },
    { handle: "Opus-5.6-2", agent: "claude_code" },
    { handle: "GPT-6-Luna", agent: "codex" },
  ];
  const found = (text: string) => findMentions(text, targets).map(({ start, end }) => text.slice(start, end));
  assert.deepEqual(found("@opus-5.6, vois avec @Opus-5.6-2 et @GPT-6-Luna."), ["@opus-5.6", "@Opus-5.6-2", "@GPT-6-Luna"]);
  assert.deepEqual(found("@Tous (@claude-2, @opus)"), ["@Tous", "@claude-2", "@opus"]);
  assert.deepEqual(found("@codex/sdk moi@codex.fr @types/node @codex.com @claude-3 @gemini"), []);
});

test("offers « no limit » last", () => {
  assert.deepEqual(turnChoices(0), [3, 6, 10, 20, 50, 0]);
  assert.deepEqual(turnChoices(8), [3, 6, 8, 10, 20, 50, 0]);
});

test("finds the mention being typed", () => {
  assert.deepEqual(mentionAt("@", 1), { start: 0, query: "" });
  assert.deepEqual(mentionAt("salut @Cod, ça va", 10), { start: 6, query: "Cod" });
  assert.deepEqual(mentionAt("@Opus-5.6", 9), { start: 0, query: "Opus-5.6" });
  assert.equal(mentionAt("salut @Codex ", 13), null);
  assert.equal(mentionAt("mail@codex", 10), null);
});
