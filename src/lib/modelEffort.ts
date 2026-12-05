import type { AgentKind } from "../bindings/AgentKind.ts";
import type { ModelInfo } from "../bindings/ModelInfo.ts";
import type { ProviderCatalog } from "../bindings/ProviderCatalog.ts";

/** Default levels when a model or provider catalog is unavailable. */
export const DEFAULT_EFFORTS = ["low", "medium", "high", "xhigh", "max"] as const;

const CANONICAL_EFFORTS = ["minimal", "low", "medium", "high", "xhigh", "max", "ultra"] as const;

export interface EffortControl {
  /** Whether reasoning effort can be selected for this agent + model. */
  supported: boolean;
  /** Allowed effort levels (empty when `supported` is false). */
  efforts: string[];
  /** True when each effort maps to a distinct model id (Antigravity families, explicit model selected). */
  isFamily: boolean;
  /** Default level to show in parentheses next to "Par défaut", when known. */
  defaultEffort: string | null;
  /** Resolved model entry for an explicit `modelId` (undefined when `modelId === null`). */
  model: ModelInfo | undefined;
}

/** Model (or model family) for a stored id — a family also matches its per-level variant ids. */
export function findModel(
  providers: readonly ProviderCatalog[],
  agent: AgentKind,
  id: string | null,
): ModelInfo | undefined {
  if (!id) return undefined;
  return providers
    .find((p) => p.agent === agent)
    ?.models.find((m) => m.id === id || (m.effortModels != null && Object.values(m.effortModels).includes(id)));
}

/**
 * Concrete id to send to the CLI. Families whose reasoning level is a separate model (Antigravity
 * `gemini-4-neon-high`) resolve to the variant of the chosen level (or the default level).
 */
export function resolveModelId(info: ModelInfo, effort: string | null): string {
  if (!info.effortModels) return info.id;
  const level = effort ?? info.defaultEffort;
  return (level ? info.effortModels[level] : undefined) ?? Object.values(info.effortModels)[0] ?? info.id;
}

/** Reasoning level encoded by a concrete family variant id (e.g. `gemini-4-neon-high` → `high`). */
export function variantEffortOf(model: ModelInfo | undefined, modelId: string | null): string | null {
  if (!model?.effortModels || !modelId) return null;
  return Object.entries(model.effortModels).find(([, id]) => id === modelId)?.[0] ?? null;
}

function unionEfforts(models: readonly ModelInfo[]): string[] {
  const seen = new Set<string>();
  for (const m of models) {
    for (const e of m.efforts) seen.add(e);
  }
  const ordered: string[] = [];
  for (const e of CANONICAL_EFFORTS) {
    if (seen.delete(e)) ordered.push(e);
  }
  for (const e of seen) ordered.push(e);
  return ordered;
}

/**
 * Describes whether and how reasoning effort can be chosen for `(agent, modelId)`.
 *
 * - Explicit model in catalog with `efforts: []` (e.g. Antigravity `gemini-pro-orchestrator-*`) → unsupported.
 * - Explicit model with `efforts: [...]` → only those exact levels.
 * - Default model (`modelId === null`) when `provider.defaultModel` is known → uses that default model's
 *   capabilities while keeping `isFamily: false` so `modelId` stays `null` (`--effort` on CLI default).
 * - Default model when `provider.defaultModel` is unknown → union of the provider's model efforts (or
 *   `DEFAULT_EFFORTS` before the catalog loads).
 */
export function describeEffortControl(
  providers: readonly ProviderCatalog[],
  agent: AgentKind,
  modelId: string | null,
): EffortControl {
  if (agent === "generic") {
    return { supported: false, efforts: [], isFamily: false, defaultEffort: null, model: undefined };
  }
  const provider = providers.find((p) => p.agent === agent);
  if (modelId !== null) {
    const model = findModel(providers, agent, modelId);
    if (model) {
      if (model.efforts.length === 0) {
        return { supported: false, efforts: [], isFamily: false, defaultEffort: null, model };
      }
      return {
        supported: true,
        efforts: model.efforts,
        isFamily: model.effortModels != null,
        defaultEffort: model.defaultEffort,
        model,
      };
    }
    return { supported: true, efforts: [...DEFAULT_EFFORTS], isFamily: false, defaultEffort: null, model: undefined };
  }

  const defaultId = provider?.defaultModel ?? null;
  if (defaultId) {
    const defaultInfo = findModel(providers, agent, defaultId);
    if (defaultInfo) {
      if (defaultInfo.efforts.length === 0) {
        return { supported: false, efforts: [], isFamily: false, defaultEffort: null, model: undefined };
      }
      const defaultEffort = variantEffortOf(defaultInfo, defaultId) ?? defaultInfo.defaultEffort;
      return {
        supported: true,
        efforts: defaultInfo.efforts,
        isFamily: false,
        defaultEffort,
        model: undefined,
      };
    }
  }

  if (provider && provider.models.length > 0) {
    const efforts = unionEfforts(provider.models);
    if (efforts.length === 0) {
      return { supported: false, efforts: [], isFamily: false, defaultEffort: null, model: undefined };
    }
    return { supported: true, efforts, isFamily: false, defaultEffort: null, model: undefined };
  }

  return { supported: true, efforts: [...DEFAULT_EFFORTS], isFamily: false, defaultEffort: null, model: undefined };
}

/** Active reasoning level to display in pickers/headers (`null` when unsupported or invalid). */
export function effectiveEffort(
  providers: readonly ProviderCatalog[],
  agent: AgentKind,
  modelId: string | null,
  effort: string | null,
): string | null {
  const control = describeEffortControl(providers, agent, modelId);
  if (!control.supported) return null;
  if (control.isFamily) {
    return variantEffortOf(control.model, modelId) ?? (effort && control.efforts.includes(effort) ? effort : null);
  }
  return effort && control.efforts.includes(effort) ? effort : null;
}

/** Clears an effort value that is not accepted by `(agent, modelId)`. */
export function sanitizeEffort(
  providers: readonly ProviderCatalog[],
  agent: AgentKind,
  modelId: string | null,
  effort: string | null,
): string | null {
  if (!effort) return null;
  const control = describeEffortControl(providers, agent, modelId);
  if (!control.supported) return null;
  return control.efforts.includes(effort) ? effort : null;
}

/** Resolves `(model, effort)` when the user selects a new model in the picker. */
export function pickModelChoice(
  next: ModelInfo | null,
  currentEffort: string | null,
): { model: string | null; effort: string | null } {
  if (!next) return { model: null, effort: null };
  const effort = currentEffort && next.efforts.includes(currentEffort) ? currentEffort : null;
  return { model: resolveModelId(next, effort), effort };
}
