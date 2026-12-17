import { create } from "zustand";
import type { AgentExtensionsSnapshot } from "@/bindings/AgentExtensionsSnapshot";
import type { AgentKind } from "@/bindings/AgentKind";
import { ipc, ipcErrorMessage } from "@/lib/ipc";

const CACHE_TTL_MS = 60_000;

export interface ExtensionQuery {
  projectId?: string | null;
  threadId?: string | null;
  agent?: AgentKind | null;
  device?: string | null;
}

export interface ExtensionsEntry {
  snapshot: AgentExtensionsSnapshot | null;
  loading: boolean;
  error: string | null;
  fetchedAt: number;
}

export function extensionsCacheKey(q: ExtensionQuery = {}): string {
  const scope = q.threadId
    ? `thread:${q.threadId}`
    : q.projectId
      ? `project:${q.projectId}`
      : "global";
  const agent = q.agent ?? "all";
  const dev = q.device ?? "";
  return `${scope}|${agent}|${dev}`;
}

interface ExtensionsState {
  entries: Record<string, ExtensionsEntry>;
  load: (query?: ExtensionQuery, force?: boolean) => Promise<AgentExtensionsSnapshot | null>;
  /** Mark every cached snapshot stale so other views (settings, project, chat popovers) refetch on next view. */
  invalidateAll: () => void;
}

const inflight = new Map<string, Promise<AgentExtensionsSnapshot | null>>();
/** Monotonic generation per key (and global invalidation epoch) so stale responses never overwrite newer loads. */
const keyGen = new Map<string, number>();
let globalEpoch = 0;

/** Older paired hosts (pre-0.2.27) omit `plugins`; keep every list an array so views never throw. */
function normalizeSnapshot(raw: Partial<AgentExtensionsSnapshot>): AgentExtensionsSnapshot {
  return {
    cwd: raw.cwd ?? null,
    mcps: Array.isArray(raw.mcps) ? raw.mcps : [],
    plugins: Array.isArray(raw.plugins) ? raw.plugins : [],
    skills: Array.isArray(raw.skills) ? raw.skills : [],
    locations: Array.isArray(raw.locations) ? raw.locations : [],
    warnings: Array.isArray(raw.warnings) ? raw.warnings : [],
  };
}

export const useExtensions = create<ExtensionsState>((set, get) => ({
  entries: {},

  load: async (query = {}, force = false) => {
    const key = extensionsCacheKey(query);
    const existing = get().entries[key];
    if (!force && existing?.snapshot && Date.now() - existing.fetchedAt < CACHE_TTL_MS) {
      return existing.snapshot;
    }
    const pending = inflight.get(key);
    if (pending && !force) return pending;

    const gen = (keyGen.get(key) ?? 0) + 1;
    keyGen.set(key, gen);
    const epoch = globalEpoch;

    set((s) => ({
      entries: {
        ...s.entries,
        [key]: {
          snapshot: s.entries[key]?.snapshot ?? null,
          loading: true,
          error: null,
          fetchedAt: s.entries[key]?.fetchedAt ?? 0,
        },
      },
    }));

    const promise = ipc
      .listAgentExtensions(query)
      .then((raw) => {
        const snapshot = normalizeSnapshot(raw);
        if (epoch !== globalEpoch || keyGen.get(key) !== gen) return snapshot;
        set((s) => ({
          entries: {
            ...s.entries,
            [key]: { snapshot, loading: false, error: null, fetchedAt: Date.now() },
          },
        }));
        return snapshot;
      })
      .catch((err: unknown) => {
        if (epoch !== globalEpoch || keyGen.get(key) !== gen) return null;
        const message = ipcErrorMessage(err);
        set((s) => ({
          entries: {
            ...s.entries,
            [key]: {
              snapshot: s.entries[key]?.snapshot ?? null,
              loading: false,
              error: message,
              fetchedAt: s.entries[key]?.fetchedAt ?? 0,
            },
          },
        }));
        return null;
      })
      .finally(() => {
        if (inflight.get(key) === promise) {
          inflight.delete(key);
        }
      });

    inflight.set(key, promise);
    return promise;
  },

  invalidateAll: () => {
    globalEpoch += 1;
    inflight.clear();
    set((s) => {
      const next: Record<string, ExtensionsEntry> = {};
      for (const [k, v] of Object.entries(s.entries)) {
        next[k] = { ...v, fetchedAt: 0 };
      }
      return { entries: next };
    });
  },
}));
