/** Slash commands per device + provider + folder, fetched once (the backend caches 15 min too). */
import { create } from "zustand";
import type { AgentKind } from "@/bindings/AgentKind";
import type { SlashCommand } from "@/bindings/SlashCommand";
import { ipc, isTauri } from "@/lib/ipc";

interface Entry {
  commands: SlashCommand[];
  loading: boolean;
}

interface SlashState {
  entries: Record<string, Entry>;
  load: (agent: AgentKind, cwd: string | null, device?: string | null) => void;
  invalidate: (agent?: AgentKind) => void;
}

export const slashKey = (agent: AgentKind, cwd: string | null, device: string | null = null) =>
  `${device ?? ""}|${agent}|${cwd ?? ""}`;
export const EMPTY_COMMANDS: SlashCommand[] = [];

export const useSlash = create<SlashState>((set, get) => ({
  entries: {},
  load: (agent, cwd, device = null) => {
    const key = slashKey(agent, cwd, device);
    if (!isTauri() || get().entries[key]) return;
    set((s) => ({ entries: { ...s.entries, [key]: { commands: EMPTY_COMMANDS, loading: true } } }));
    ipc
      .listSlashCommands(agent, cwd, device)
      .catch(() => EMPTY_COMMANDS)
      .then((commands) => set((s) => ({ entries: { ...s.entries, [key]: { commands, loading: false } } })));
  },
  invalidate: (agent) => {
    if (!agent) {
      set({ entries: {} });
      return;
    }
    const marker = `|${agent}|`;
    set((s) => {
      const next: Record<string, Entry> = {};
      for (const [k, v] of Object.entries(s.entries)) {
        if (!k.includes(marker)) next[k] = v;
      }
      return { entries: next };
    });
  },
}));
