/**
 * Update status of the managed agent CLIs (Claude Code, Codex, Antigravity): cached latest versions,
 * manual check, and running the CLI's own updater in the background (no terminal window).
 */
import { create } from "zustand";
import type { AgentKind } from "@/bindings/AgentKind";
import type { CliUpdateInfo } from "@/bindings/CliUpdateInfo";
import { t } from "@/i18n";
import { ipc, ipcErrorMessage, isTauri } from "@/lib/ipc";
import { keepIfSame } from "@/lib/sameValue";
import { useAccess } from "@/stores/access";
import { useModels } from "@/stores/models";
import { toast } from "@/stores/toast";

interface CliUpdatesState {
  byAgent: Partial<Record<AgentKind, CliUpdateInfo>>;
  checking: boolean;
  updating: Partial<Record<AgentKind, true>>;
  load: () => Promise<void>;
  check: () => Promise<void>;
  setInfo: (info: CliUpdateInfo) => void;
  update: (agent: AgentKind) => Promise<void>;
}

function mergeList(
  prev: Partial<Record<AgentKind, CliUpdateInfo>>,
  list: CliUpdateInfo[],
): Partial<Record<AgentKind, CliUpdateInfo>> {
  const next: Partial<Record<AgentKind, CliUpdateInfo>> = {};
  let changed = Object.keys(prev).length !== list.length;
  for (const item of list) {
    const kept = keepIfSame(prev[item.agent], item);
    next[item.agent] = kept;
    if (kept !== prev[item.agent]) changed = true;
  }
  return changed ? next : prev;
}

function installedVersionChanged(
  prev: Partial<Record<AgentKind, CliUpdateInfo>>,
  list: CliUpdateInfo[],
): boolean {
  return list.some((item) => {
    const before = prev[item.agent];
    return before !== undefined && before.installed !== item.installed;
  });
}

export const useCliUpdateStore = create<CliUpdatesState>((set, get) => ({
  byAgent: {},
  checking: false,
  updating: {},

  load: async () => {
    if (!isTauri()) return;
    try {
      const list = await ipc.cliUpdates(false);
      const versionMoved = installedVersionChanged(get().byAgent, list);
      set((s) => ({ byAgent: mergeList(s.byAgent, list) }));
      if (versionMoved) void useModels.getState().load(true);
    } catch {
      /* ignore transient read errors */
    }
  },

  check: async () => {
    if (!isTauri() || get().checking) return;
    set({ checking: true });
    try {
      const list = await ipc.cliUpdates(true);
      const versionMoved = installedVersionChanged(get().byAgent, list);
      set((s) => ({ byAgent: mergeList(s.byAgent, list) }));
      if (versionMoved) void useModels.getState().load(true);
    } catch (err: unknown) {
      toast({
        tone: "danger",
        title: t("settings.cliUpdatesCheckFailed"),
        description: ipcErrorMessage(err),
      });
    } finally {
      set({ checking: false });
    }
  },

  setInfo: (info) =>
    set((s) => {
      const prev = s.byAgent[info.agent];
      const kept = keepIfSame(prev, info);
      if (kept === prev) return s;
      return { byAgent: { ...s.byAgent, [info.agent]: kept } };
    }),

  update: async (agent) => {
    if (!isTauri() || get().updating[agent]) return;
    const label = get().byAgent[agent]?.label ?? agent;
    const before = get().byAgent[agent]?.installed ?? null;
    set((s) => ({ updating: { ...s.updating, [agent]: true } }));
    try {
      // Runs `<cli> update` hidden on the backend and resolves once it has finished.
      await ipc.updateCli(agent);
      const list = await ipc.cliUpdates(false).catch(() => null);
      if (list) set((s) => ({ byAgent: mergeList(s.byAgent, list) }));
      const version = list?.find((item) => item.agent === agent)?.installed ?? null;
      toast({
        tone: "ok",
        title:
          version && version !== before
            ? t("settings.cliUpdated", { agent: label, version })
            : t("settings.cliAlreadyUpToDate", { agent: label }),
      });
      void useAccess.getState().check(agent);
      void useModels.getState().load(true);
    } catch (err: unknown) {
      toast({
        tone: "danger",
        title: t("settings.cliUpdateFailed", { agent: label }),
        description: ipcErrorMessage(err),
      });
    } finally {
      set((s) => {
        if (!s.updating[agent]) return s;
        const updating = { ...s.updating };
        delete updating[agent];
        return { updating };
      });
    }
  },
}));
