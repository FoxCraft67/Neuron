/**
 * Live activity log per chat, for the "Threads live" mini terminals: tool calls (with their result),
 * the line being written, permissions, status changes — plus the sub-agents a chat launched and the
 * calls they made (`parentId`). Fed only by `useAgentEventBridge`; capped, in memory only.
 */
import { create } from "zustand";
import type { AgentEventEnvelope } from "@/bindings/AgentEventEnvelope";
import type { SubagentSource } from "@/bindings/SubagentSource";
import type { SubagentStatus } from "@/bindings/SubagentStatus";
import { t } from "@/i18n";
import { deviceOfThread } from "@/lib/deviceRouting";
import { shouldCloseSubagentOnToolResult } from "./agentGraphReducer";
import { nextFrame } from "@/lib/frame";
import { stripAppDirectives } from "@/lib/appDirectives";
import { STATUS } from "@/lib/status";

export type TermLineKind = "tool" | "text" | "thinking" | "permission" | "status" | "error";
export type TermLineState = "running" | "ok" | "error";

export interface TermLine {
  id: string;
  ts: number;
  kind: TermLineKind;
  /** One line, already shortened. */
  text: string;
  state: TermLineState | null;
  /** Tool name (kind "tool"). */
  tool: string | null;
  /** First line of the tool result (kind "tool", once finished). */
  result: string | null;
  /** Set for lines produced by a sub-agent: the tool call that launched it. */
  parentId: string | null;
}

export interface SubagentInfo {
  /** Tool call that launched the sub-agent (`proc:<pid>` when only the process tree showed it). */
  id: string;
  description: string;
  type: string | null;
  status: SubagentStatus;
  toolUses: number | null;
  tokens: number | null;
  lastTool: string | null;
  startedAt: number;
  endedAt: number | null;
  /** `task`: the CLI's own sub-agent (its tool calls are lines with `parentId`); `command` / `process`: another
   *  agent CLI the chat's agent started. */
  source: SubagentSource;
  /** Agent CLI (`claude`, `codex`, `antigravity`, `gemini`…), for `command` / `process`. */
  agent: string | null;
  /** Model running this sub-agent when known. */
  model: string | null;
  command: string | null;
  pid: number | null;
  /** Prompt or latest message sent to it. */
  prompt: string | null;
  /** Last lines it printed (once its command returned). */
  output: string | null;
  /** Line of the chat it is shown under (process-tree sub-agents: the shell call running when it appeared). */
  parentId: string | null;
}

interface ActivityState {
  lines: Record<string, TermLine[]>;
  subagents: Record<string, Record<string, SubagentInfo>>;
  apply: (envelope: AgentEventEnvelope) => void;
  clear: (threadId: string) => void;
  clearDevice: (device: string) => void;
}

/** Lines kept per chat (sub-agent lines included). */
const MAX_LINES = 120;
const MAX_TEXT = 220;
/** How long a finished sub-agent stays visible before disappearing from the dock card. */
const FINISHED_LINGER_MS = 3_000;
/** Tools that launch a sub-agent (Claude Code). */
const LAUNCHERS = new Set(["Agent", "Task"]);

export const EMPTY_LINES: TermLine[] = [];
export const EMPTY_SUBAGENTS: Record<string, SubagentInfo> = {};

function oneLine(text: string): string {
  const flat = text.replace(/\s+/g, " ").trim();
  return flat.length > MAX_TEXT ? `${flat.slice(0, MAX_TEXT - 1)}…` : flat;
}

/** Last non-empty line of a growing text. */
function lastLine(text: string): string {
  const lines = text.split("\n");
  for (let i = lines.length - 1; i >= 0; i--) {
    const l = lines[i]?.trim();
    if (l) return oneLine(l);
  }
  return "";
}

function str(value: unknown): string | null {
  return typeof value === "string" && value.trim() ? value : null;
}

/** Short description of a tool call from its input (fallback when the backend gave no activity). */
function describeInput(name: string, input: unknown): string {
  if (input && typeof input === "object") {
    const o = input as Record<string, unknown>;
    const pick =
      str(o.command) ??
      str(o.file_path) ??
      str(o.path) ??
      str(o.pattern) ??
      str(o.url) ??
      str(o.query) ??
      str(o.description) ??
      str(o.Role) ??
      str(o.TypeName) ??
      str(o.TaskName) ??
      str(o.Task);
    if (pick) return `${name} ${oneLine(pick)}`;
  }
  return name;
}

/** Tools that run a shell command (every agent). */
const SHELL_TOOLS = new Set(["bash", "powershell", "shell", "exec", "run_command", "execute_command", "run_shell_command"]);

/** Most recent shell call still running: where an agent found among the processes was most likely started. */
function runningShellLine(lines: TermLine[]): string | null {
  for (let i = lines.length - 1; i >= 0; i--) {
    const l = lines[i];
    if (l && l.kind === "tool" && l.state === "running" && l.tool && SHELL_TOOLS.has(l.tool.toLowerCase())) return l.id;
  }
  return null;
}

let counter = 0;
const nextId = (prefix: string) => `${prefix}:${++counter}`;

function upsert(list: TermLine[], line: TermLine): TermLine[] {
  const index = list.findIndex((l) => l.id === line.id);
  const next = index >= 0 ? list.map((l, i) => (i === index ? line : l)) : [...list, line];
  return next.length > MAX_LINES ? next.slice(next.length - MAX_LINES) : next;
}

/** Rolling tail kept per streaming message (only the last non-empty line is shown in the dock). */
const MAX_ACCUM_CHARS = 2048;

// Streaming text arrives in many small deltas: accumulate them and publish at most once per frame.
const pendingText = new Map<string, { threadId: string; messageId: string; thinking: boolean; text: string }>();
const fullText = new Map<string, string>();
/** Completed messages whose last deltas are still pending: their text is forgotten once those are published. */
const completedText = new Set<string>();
let frame: (() => void) | null = null;
/** Pending removals for finished sub-agents, keyed by `<threadId>\0<subId>`. */
const pruneTimers = new Map<string, ReturnType<typeof setTimeout>>();

const pruneKey = (threadId: string, subId: string) => `${threadId}\0${subId}`;

function cancelPrune(threadId: string, subId: string): void {
  const key = pruneKey(threadId, subId);
  const timer = pruneTimers.get(key);
  if (timer !== undefined) {
    clearTimeout(timer);
    pruneTimers.delete(key);
  }
}

function cancelAllPrunes(threadId: string): void {
  const prefix = `${threadId}\0`;
  for (const [key, timer] of pruneTimers) {
    if (key.startsWith(prefix)) {
      clearTimeout(timer);
      pruneTimers.delete(key);
    }
  }
}

export const useActivity = create<ActivityState>((set, get) => {
  const flush = () => {
    frame = null;
    if (pendingText.size === 0) return;
    const batch = [...pendingText.values()];
    pendingText.clear();
    set((state) => {
      let lines: Record<string, TermLine[]> | null = null;
      for (const p of batch) {
        const key = `${p.threadId}:${p.messageId}`;
        const combined = (fullText.get(key) ?? "") + p.text;
        const tail = combined.length > MAX_ACCUM_CHARS ? combined.slice(-MAX_ACCUM_CHARS) : combined;
        if (completedText.delete(key)) fullText.delete(key);
        else fullText.set(key, tail);
        // Directives for another app (`::browser-complete{…}`) are not shown, as in the chat.
        const shown = lastLine(stripAppDirectives(tail, true));
        if (!shown) continue;
        const id = `msg:${p.messageId}`;
        const kind: TermLineKind = p.thinking ? "thinking" : "text";
        const currentList = (lines ?? state.lines)[p.threadId] ?? EMPTY_LINES;
        const prev = currentList.find((l) => l.id === id);
        if (prev && prev.text === shown && prev.kind === kind) continue;
        lines ??= { ...state.lines };
        lines[p.threadId] = upsert(currentList, {
          id,
          ts: prev?.ts ?? Date.now(),
          kind,
          text: shown,
          state: null,
          tool: null,
          result: null,
          parentId: null,
        });
      }
      return lines ? { lines } : state;
    });
  };

  const push = (threadId: string, line: TermLine) =>
    set((state) => ({ lines: { ...state.lines, [threadId]: upsert(state.lines[threadId] ?? EMPTY_LINES, line) } }));

  const setSubagent = (threadId: string, info: SubagentInfo) =>
    set((state) => ({
      subagents: { ...state.subagents, [threadId]: { ...(state.subagents[threadId] ?? EMPTY_SUBAGENTS), [info.id]: info } },
    }));

  const schedulePrune = (threadId: string, subId: string) => {
    cancelPrune(threadId, subId);
    const key = pruneKey(threadId, subId);
    pruneTimers.set(
      key,
      setTimeout(() => {
        pruneTimers.delete(key);
        set((state) => {
          const map = state.subagents[threadId];
          const current = map?.[subId];
          if (!map || !current || current.status === "running") return state;
          const nextMap = { ...map };
          delete nextMap[subId];
          const subagents = { ...state.subagents };
          if (Object.keys(nextMap).length === 0) delete subagents[threadId];
          else subagents[threadId] = nextMap;
          const prevLines = state.lines[threadId];
          const nextLines = prevLines?.some((l) => l.parentId === subId)
            ? { ...state.lines, [threadId]: prevLines.filter((l) => l.parentId !== subId) }
            : state.lines;
          return { subagents, lines: nextLines };
        });
      }, FINISHED_LINGER_MS),
    );
  };

  const base = { state: null, tool: null, result: null, parentId: null } as const;

  return {
    lines: {},
    subagents: {},

    apply: ({ threadId, ts, event }) => {
      switch (event.kind) {
        case "MessageDelta": {
          const key = `${threadId}:${event.messageId}`;
          const p = pendingText.get(key);
          if (p) p.text += event.text;
          else pendingText.set(key, { threadId, messageId: event.messageId, thinking: event.channel === "thinking", text: event.text });
          if (!frame) frame = nextFrame(flush);
          return;
        }
        case "MessageCompleted": {
          // Its last deltas may still wait for the next frame: they are added to the whole text first.
          const key = `${threadId}:${event.messageId}`;
          if (pendingText.has(key)) completedText.add(key);
          else fullText.delete(key);
          return;
        }
        case "ToolCallStart": {
          push(threadId, {
            ...base,
            id: event.toolCallId,
            ts,
            kind: "tool",
            text: oneLine(event.activity ?? describeInput(event.name, event.input)),
            state: "running",
            tool: event.name,
            parentId: event.parentToolCallId,
          });
          if (LAUNCHERS.has(event.name)) {
            const input = (event.input ?? {}) as Record<string, unknown>;
            cancelPrune(threadId, event.toolCallId);
            setSubagent(threadId, {
              id: event.toolCallId,
              description: oneLine(str(input.description) ?? t("shell.subagentFallback")),
              type: str(input.subagent_type),
              status: "running",
              toolUses: null,
              tokens: null,
              lastTool: null,
              startedAt: ts,
              endedAt: null,
              source: "task",
              agent: null,
              model: str(input.model),
              command: null,
              pid: null,
              prompt: str(input.prompt),
              output: null,
              parentId: null,
            });
          }
          return;
        }
        case "ToolCallResult": {
          const isBackground = event.status === "background";
          const prev = (get().lines[threadId] ?? EMPTY_LINES).find((l) => l.id === event.toolCallId);
          if (prev) {
            push(threadId, {
              ...prev,
              state: isBackground ? "running" : event.isError ? "error" : "ok",
              result: isBackground ? prev.result : (lastLine(event.output.split("\n").find((l) => l.trim()) ?? "") || null),
            });
          }
          if (isBackground) return;
          // `command` / `process` sub-agents and Antigravity's async `invoke_subagent` get their own terminal
          // SubagentUpdate from the backend: only legacy sync Claude `Agent`/`Task` tools close on ToolCallResult.
          const sub = get().subagents[threadId]?.[event.toolCallId];
          if (sub && sub.status === "running" && shouldCloseSubagentOnToolResult(sub.source, sub.agent)) {
            setSubagent(threadId, { ...sub, status: event.isError ? "failed" : "completed", endedAt: ts });
            schedulePrune(threadId, event.toolCallId);
          }
          return;
        }
        case "SubagentUpdate": {
          const prev = get().subagents[threadId]?.[event.toolCallId];
          // Ignore orphan finish updates for sub-agents already pruned or never seen.
          if (!prev && event.status !== "running" && !event.description && !event.command && !event.agent) {
            return;
          }
          // Older hosts send no source: a Claude Task.
          const source = prev?.source ?? event.source ?? "task";
          setSubagent(threadId, {
            id: event.toolCallId,
            description: prev?.description ?? oneLine(event.description ?? event.command ?? event.agent ?? t("shell.subagentFallback")),
            type: event.subagentType ?? prev?.type ?? null,
            status: event.status,
            toolUses: event.toolUses ?? prev?.toolUses ?? null,
            tokens: event.tokens ?? prev?.tokens ?? null,
            lastTool: event.lastTool ?? prev?.lastTool ?? null,
            startedAt: prev?.startedAt ?? ts,
            endedAt: event.status === "running" ? null : (prev?.endedAt ?? ts),
            source,
            agent: prev?.agent ?? event.agent ?? null,
            model: event.model ?? prev?.model ?? null,
            command: prev?.command ?? event.command ?? null,
            pid: event.pid ?? prev?.pid ?? null,
            prompt: event.prompt ?? prev?.prompt ?? null,
            output: event.output ?? prev?.output ?? null,
            parentId:
              prev?.parentId ??
              event.parentToolCallId ??
              (source === "process" ? runningShellLine(get().lines[threadId] ?? EMPTY_LINES) : null),
          });
          if (event.status === "running") cancelPrune(threadId, event.toolCallId);
          else schedulePrune(threadId, event.toolCallId);
          return;
        }
        case "ThreadStatusChanged": {
          if (STATUS[event.status].active) return;
          const map = get().subagents[threadId];
          if (!map) return;
          const running = Object.values(map).filter((sub) => sub.status === "running");
          if (running.length === 0) return;
          const finalStatus: SubagentStatus =
            event.status === "error" || event.status === "cancelled" ? "failed" : "completed";
          set((state) => {
            const cur = state.subagents[threadId];
            if (!cur) return state;
            let next: Record<string, SubagentInfo> | null = null;
            for (const sub of Object.values(cur)) {
              if (sub.status === "running") {
                next ??= { ...cur };
                next[sub.id] = { ...sub, status: finalStatus, endedAt: ts };
              }
            }
            return next ? { subagents: { ...state.subagents, [threadId]: next } } : state;
          });
          for (const sub of running) schedulePrune(threadId, sub.id);
          return;
        }
        case "PermissionRequest":
          push(threadId, { ...base, id: `perm:${event.requestId}`, ts, kind: "permission", text: oneLine(event.description || event.toolName), tool: event.toolName });
          return;
        case "ThreadError":
          push(threadId, { ...base, id: nextId("err"), ts, kind: "error", text: oneLine(event.message), state: "error" });
          return;
        default:
          return;
      }
    },

    clear: (threadId) => {
      cancelAllPrunes(threadId);
      set((state) => {
        const lines = { ...state.lines };
        const subagents = { ...state.subagents };
        delete lines[threadId];
        delete subagents[threadId];
        return { lines, subagents };
      });
    },

    clearDevice: (device) => {
      const state = get();
      const ids = new Set<string>();
      for (const tid of Object.keys(state.lines)) if (deviceOfThread(tid) === device) ids.add(tid);
      for (const tid of Object.keys(state.subagents)) if (deviceOfThread(tid) === device) ids.add(tid);
      if (ids.size === 0) return;
      for (const tid of ids) cancelAllPrunes(tid);
      set((s) => {
        const lines = { ...s.lines };
        const subagents = { ...s.subagents };
        for (const tid of ids) {
          delete lines[tid];
          delete subagents[tid];
        }
        return { lines, subagents };
      });
    },
  };
});
