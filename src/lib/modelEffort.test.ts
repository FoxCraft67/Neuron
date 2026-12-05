import assert from "node:assert/strict";
import test from "node:test";
import type { ModelInfo } from "../bindings/ModelInfo.ts";
import type { ProviderCatalog } from "../bindings/ProviderCatalog.ts";
import {
  DEFAULT_EFFORTS,
  describeEffortControl,
  effectiveEffort,
  findModel,
  pickModelChoice,
  resolveModelId,
  sanitizeEffort,
} from "./modelEffort.ts";

const NEON: ModelInfo = {
  id: "gemini-4-neon",
  label: "Gemini 4 Neon",
  hint: "Google",
  vendor: "google",
  efforts: ["low", "medium", "high", "xhigh"],
  defaultEffort: "medium",
  effortModels: {
    low: "gemini-4-neon-low",
    medium: "gemini-4-neon-medium",
    high: "gemini-4-neon-high",
    xhigh: "gemini-4-neon-xhigh",
  },
};

const ORCHESTRATOR: ModelInfo = {
  id: "gemini-pro-orchestrator-neon",
  label: "Orchestrator (Neon)",
  hint: "Google",
  vendor: "google",
  efforts: [],
  defaultEffort: null,
  effortModels: null,
};

const AGY_OPUS: ModelInfo = {
  id: "claude-opus-5-5",
  label: "Claude Opus 5.5",
  hint: "Anthropic via Antigravity",
  vendor: "anthropic",
  efforts: ["low", "medium", "high"],
  defaultEffort: "medium",
  effortModels: {
    low: "claude-opus-5-5-low",
    medium: "claude-opus-5-5-medium",
    high: "claude-opus-5-5-high",
  },
};

const CLAUDE_OPUS: ModelInfo = {
  id: "claude-opus-5-5",
  label: "Claude Opus 5.5",
  hint: "Most capable",
  vendor: "anthropic",
  efforts: ["low", "medium", "high", "xhigh", "max"],
  defaultEffort: null,
  effortModels: null,
};

const PROVIDERS: ProviderCatalog[] = [
  {
    agent: "antigravity",
    label: "Antigravity",
    available: true,
    models: [NEON, ORCHESTRATOR, AGY_OPUS],
    defaultModel: "gemini-4-neon-high",
    note: null,
  },
  {
    agent: "claude_code",
    label: "Claude Code",
    available: true,
    models: [CLAUDE_OPUS],
    note: null,
  },
];

test("orchestrator model with empty efforts disables effort control", () => {
  const ctrl = describeEffortControl(PROVIDERS, "antigravity", "gemini-pro-orchestrator-neon");
  assert.equal(ctrl.supported, false);
  assert.deepEqual(ctrl.efforts, []);
  assert.equal(effectiveEffort(PROVIDERS, "antigravity", "gemini-pro-orchestrator-neon", "high"), null);
  assert.equal(sanitizeEffort(PROVIDERS, "antigravity", "gemini-pro-orchestrator-neon", "high"), null);
});

test("Antigravity family exposes only its concrete variant levels", () => {
  const ctrl = describeEffortControl(PROVIDERS, "antigravity", "claude-opus-5-5-high");
  assert.equal(ctrl.supported, true);
  assert.equal(ctrl.isFamily, true);
  assert.deepEqual(ctrl.efforts, ["low", "medium", "high"]);
  assert.equal(effectiveEffort(PROVIDERS, "antigravity", "claude-opus-5-5-high", null), "high");
  assert.equal(sanitizeEffort(PROVIDERS, "antigravity", "claude-opus-5-5-high", "xhigh"), null);
  assert.equal(sanitizeEffort(PROVIDERS, "antigravity", "claude-opus-5-5-high", "high"), "high");
});

test("default model uses provider defaultModel capabilities without switching to family mode", () => {
  const ctrl = describeEffortControl(PROVIDERS, "antigravity", null);
  assert.equal(ctrl.supported, true);
  assert.equal(ctrl.isFamily, false);
  assert.deepEqual(ctrl.efforts, ["low", "medium", "high", "xhigh"]);
  assert.equal(ctrl.defaultEffort, "high");
  assert.equal(sanitizeEffort(PROVIDERS, "antigravity", null, "max"), null);
  assert.equal(sanitizeEffort(PROVIDERS, "antigravity", null, "low"), "low");
});

test("default model disables effort control when CLI default is an orchestrator", () => {
  const providers: ProviderCatalog[] = [
    {
      ...PROVIDERS[0]!,
      defaultModel: "gemini-pro-orchestrator-neon",
    },
  ];
  const ctrl = describeEffortControl(providers, "antigravity", null);
  assert.equal(ctrl.supported, false);
  assert.equal(sanitizeEffort(providers, "antigravity", null, "high"), null);
});

test("default model without defaultModel falls back to union of provider efforts", () => {
  const providers: ProviderCatalog[] = [
    {
      agent: "antigravity",
      label: "Antigravity",
      available: true,
      models: [NEON, ORCHESTRATOR, AGY_OPUS],
      note: null,
    },
  ];
  const ctrl = describeEffortControl(providers, "antigravity", null);
  assert.equal(ctrl.supported, true);
  assert.deepEqual(ctrl.efforts, ["low", "medium", "high", "xhigh"]);
});

test("before catalog loads, default model falls back to DEFAULT_EFFORTS", () => {
  const ctrl = describeEffortControl([], "claude_code", null);
  assert.equal(ctrl.supported, true);
  assert.deepEqual(ctrl.efforts, [...DEFAULT_EFFORTS]);
  assert.equal(describeEffortControl([], "generic", null).supported, false);
});

test("pickModelChoice clears effort when switching to a model that does not support it", () => {
  assert.deepEqual(pickModelChoice(ORCHESTRATOR, "high"), {
    model: "gemini-pro-orchestrator-neon",
    effort: null,
  });
  assert.deepEqual(pickModelChoice(AGY_OPUS, "xhigh"), {
    model: "claude-opus-5-5-medium",
    effort: null,
  });
  assert.deepEqual(pickModelChoice(AGY_OPUS, "high"), {
    model: "claude-opus-5-5-high",
    effort: "high",
  });
  assert.deepEqual(pickModelChoice(null, "high"), { model: null, effort: null });
  assert.equal(findModel(PROVIDERS, "antigravity", "gemini-4-neon-low")?.id, "gemini-4-neon");
  assert.equal(resolveModelId(NEON, null), "gemini-4-neon-medium");
});
