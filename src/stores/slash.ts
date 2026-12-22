/** Slash commands per device + provider + folder, fetched once (the backend caches 15 min too). */
import { create } from "zustand";
import type { AgentKind } from "@/bindings/AgentKind";
import type { SlashCommand } from "@/bindings/SlashCommand";
import { useLocale } from "@/i18n";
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
const ERROR_RETRY_MS = 15_000;
const keyGen = new Map<string, number>();
const lastFailedAt = new Map<string, number>();
let globalEpoch = 0;

export const useSlash = create<SlashState>((set, get) => ({
  entries: {},
  load: (agent, cwd, device = null) => {
    const key = slashKey(agent, cwd, device);
    if (!isTauri() || get().entries[key]) return;
    const failedAt = lastFailedAt.get(key);
    if (failedAt !== undefined && Date.now() - failedAt < ERROR_RETRY_MS) return;
    const gen = (keyGen.get(key) ?? 0) + 1;
    keyGen.set(key, gen);
    const epoch = globalEpoch;
    set((s) => ({ entries: { ...s.entries, [key]: { commands: EMPTY_COMMANDS, loading: true } } }));
    ipc
      .listSlashCommands(agent, cwd, device)
      .then((commands) => {
        if (epoch !== globalEpoch || keyGen.get(key) !== gen) return;
        lastFailedAt.delete(key);
        set((s) => ({ entries: { ...s.entries, [key]: { commands, loading: false } } }));
      })
      .catch(() => {
        if (epoch !== globalEpoch || keyGen.get(key) !== gen) return;
        lastFailedAt.set(key, Date.now());
        // Remove failed entry rather than caching empty commands forever.
        set((s) => {
          if (!(key in s.entries)) return s;
          const entries = { ...s.entries };
          delete entries[key];
          return { entries };
        });
      });
  },
  invalidate: (agent) => {
    if (!agent) {
      globalEpoch += 1;
      lastFailedAt.clear();
      set({ entries: {} });
      return;
    }
    const marker = `|${agent}|`;
    for (const key of keyGen.keys()) {
      if (key.includes(marker)) keyGen.set(key, (keyGen.get(key) ?? 0) + 1);
    }
    for (const key of lastFailedAt.keys()) {
      if (key.includes(marker)) lastFailedAt.delete(key);
    }
    set((s) => {
      const next: Record<string, Entry> = {};
      for (const [k, v] of Object.entries(s.entries)) {
        if (!k.includes(marker)) next[k] = v;
      }
      return { entries: next };
    });
  },
}));

// Drop cached localized descriptions when the interface language changes.
useLocale.subscribe((state, prev) => {
  if (state.lang !== prev.lang) useSlash.getState().invalidate();
});
