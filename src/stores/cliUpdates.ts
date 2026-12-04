/**
 * Update status of the managed agent CLIs (Claude Code, Codex, Antigravity): cached latest versions,
 * manual check, and launching the CLI's own updater in a terminal with polling until the installed version changes.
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

const POLL_MS = 5000;
const POLL_LIMIT_MS = 2 * 60_000;

interface CliUpdatesState {
  byAgent: Partial<Record<AgentKind, CliUpdateInfo>>;
  checking: boolean;
  updating: Partial<Record<AgentKind, true>>;
  load: () => Promise<void>;
  check: () => Promise<void>;
  setInfo: (info: CliUpdateInfo) => void;
  update: (agent: AgentKind) => Promise<void>;
}

const polls = new Map<AgentKind, { timer: ReturnType<typeof setInterval>; until: number }>();

function stopPolling(agent: AgentKind) {
  const poll = polls.get(agent);
  if (poll) clearInterval(poll.timer);
  polls.delete(agent);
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

export const useCliUpdateStore = create<CliUpdatesState>((set, get) => ({
  byAgent: {},
  checking: false,
  updating: {},

  load: async () => {
    if (!isTauri()) return;
    try {
      const list = await ipc.cliUpdates(false);
      set((s) => ({ byAgent: mergeList(s.byAgent, list) }));
    } catch {
      /* ignore transient read errors */
    }
  },

  check: async () => {
    if (!isTauri() || get().checking) return;
    set({ checking: true });
    try {
      const list = await ipc.cliUpdates(true);
      set((s) => ({ byAgent: mergeList(s.byAgent, list) }));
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
    if (!isTauri()) return;
    const before = get().byAgent[agent]?.installed ?? null;
    try {
      await ipc.updateCli(agent);
    } catch (err: unknown) {
      toast({
        tone: "danger",
        title: t("settings.cliUpdateFailed"),
        description: ipcErrorMessage(err),
      });
      return;
    }

    const clearUpdating = () => {
      stopPolling(agent);
      set((s) => {
        if (!s.updating[agent]) return s;
        const updating = { ...s.updating };
        delete updating[agent];
        return { updating };
      });
    };

    stopPolling(agent);
    set((s) => ({ updating: { ...s.updating, [agent]: true } }));
    const until = Date.now() + POLL_LIMIT_MS;
    const timer = setInterval(() => {
      void (async () => {
        if (Date.now() > until) {
          clearUpdating();
          return;
        }
        const list = await ipc.cliUpdates(false).catch(() => null);
        if (!list) return;
        set((s) => ({ byAgent: mergeList(s.byAgent, list) }));
        const fresh = list.find((item) => item.agent === agent);
        if (!fresh?.installed || fresh.installed === before || !get().updating[agent]) return;
        clearUpdating();
        toast({
          tone: "ok",
          title: t("settings.cliUpdated", { agent: fresh.label, version: fresh.installed }),
        });
        void useAccess.getState().check(agent);
        void useModels.getState().load(true);
      })();
    }, POLL_MS);
    polls.set(agent, { timer, until });
  },
}));
