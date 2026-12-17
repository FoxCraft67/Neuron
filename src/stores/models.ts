/** Model catalog per provider (Claude Code, Codex, Antigravity), cached per device. */
import { useEffect } from "react";
import { create } from "zustand";
import type { ProviderCatalog } from "@/bindings/ProviderCatalog";
import { ipc } from "@/lib/ipc";
export { findModel, resolveModelId } from "@/lib/modelEffort";

const EMPTY_PROVIDERS: ProviderCatalog[] = [];
/** Retry cooldown after a transient catalog failure (avoids tight retry loops while never locking empty forever). */
const ERROR_RETRY_MS = 15_000;
const lastFailedAt = new Map<string, number>();
let pendingLocalRefresh = false;
const pendingRemoteRefresh = new Set<string>();

interface ModelsState {
  providers: ProviderCatalog[];
  loading: boolean;
  loaded: boolean;
  remote: Record<string, ProviderCatalog[]>;
  remoteLoading: Record<string, boolean>;
  remoteLoaded: Record<string, boolean>;
  load: (refresh?: boolean) => Promise<void>;
  loadFor: (device: string | null, refresh?: boolean) => Promise<void>;
  forgetDevice: (device: string) => void;
}

export const useModels = create<ModelsState>((set, get) => ({
  providers: [],
  loading: false,
  loaded: false,
  remote: {},
  remoteLoading: {},
  remoteLoaded: {},
  load: async (refresh = false) => {
    if (get().loading) {
      if (refresh) pendingLocalRefresh = true;
      return;
    }
    if (get().loaded && !refresh) return;
    if (!refresh) {
      const failedAt = lastFailedAt.get("");
      if (failedAt !== undefined && Date.now() - failedAt < ERROR_RETRY_MS) return;
    }
    set({ loading: true });
    try {
      const list = await ipc.listModels(refresh);
      lastFailedAt.delete("");
      set({ providers: list, loaded: true, loading: false });
    } catch {
      lastFailedAt.set("", Date.now());
      set({ loading: false });
    }
    if (pendingLocalRefresh) {
      pendingLocalRefresh = false;
      void get().load(true);
    }
  },
  loadFor: async (device, refresh = false) => {
    if (!device) return get().load(refresh);
    const state = get();
    if (state.remoteLoading[device]) {
      if (refresh) pendingRemoteRefresh.add(device);
      return;
    }
    if (state.remoteLoaded[device] && !refresh) return;
    if (!refresh) {
      const failedAt = lastFailedAt.get(device);
      if (failedAt !== undefined && Date.now() - failedAt < ERROR_RETRY_MS) return;
    }
    set((s) => ({ remoteLoading: { ...s.remoteLoading, [device]: true } }));
    try {
      const list = await ipc.listModels(refresh, device);
      lastFailedAt.delete(device);
      set((s) => ({
        remote: { ...s.remote, [device]: list },
        remoteLoaded: { ...s.remoteLoaded, [device]: true },
        remoteLoading: { ...s.remoteLoading, [device]: false },
      }));
    } catch {
      lastFailedAt.set(device, Date.now());
      set((s) => ({
        remoteLoading: { ...s.remoteLoading, [device]: false },
      }));
    }
    if (pendingRemoteRefresh.delete(device)) {
      void get().loadFor(device, true);
    }
  },
  forgetDevice: (device) => {
    lastFailedAt.delete(device);
    pendingRemoteRefresh.delete(device);
    set((s) => {
      if (!(device in s.remote) && !(device in s.remoteLoaded) && !(device in s.remoteLoading)) return s;
      const remote = { ...s.remote };
      const remoteLoaded = { ...s.remoteLoaded };
      const remoteLoading = { ...s.remoteLoading };
      delete remote[device];
      delete remoteLoaded[device];
      delete remoteLoading[device];
      return { remote, remoteLoaded, remoteLoading };
    });
  },
}));

/** Providers available on `device` (null = this PC); triggers loading once if absent. */
export function useDeviceProviders(device: string | null = null): ProviderCatalog[] {
  const providers = useModels((s) => (device ? (s.remote[device] ?? EMPTY_PROVIDERS) : s.providers));
  const shouldLoad = useModels((s) =>
    device ? !s.remoteLoaded[device] && !s.remoteLoading[device] : !s.loaded && !s.loading,
  );

  useEffect(() => {
    if (shouldLoad) void useModels.getState().loadFor(device);
  }, [device, shouldLoad]);

  return providers;
}

/** Whether the model catalog for `device` (null = this PC) is currently loading. */
export function useDeviceModelsLoading(device: string | null = null): boolean {
  return useModels((s) => (device ? Boolean(s.remoteLoading[device]) : s.loading));
}
