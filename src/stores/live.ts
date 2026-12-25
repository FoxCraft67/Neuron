/**
 * Live thread state for the dock, fed by `agent://event`.
 * Components subscribe per thread (`useLive(s => s.threads[id])`) so one thread's updates never
 * re-render the others.
 */
import { create } from "zustand";
import type { AgentEventEnvelope } from "@/bindings/AgentEventEnvelope";
import type { ThreadSummary } from "@/bindings/ThreadSummary";
import { deviceOfThread } from "@/lib/deviceRouting";
import { ipc } from "@/lib/ipc";
import { rememberGroup } from "@/lib/groupMembers";
import { keepIfSame } from "@/lib/sameValue";
import { statusMeta } from "@/lib/status";
import { useAgentGraph } from "@/stores/agentGraph";
import { useChat } from "@/stores/chat";
import { useUi } from "@/stores/ui";
import {
  type Attention,
  attentionFor,
  clearThreadAttention,
  didSummaryAdvance,
  reconcileAttentionOnHydrate,
  reconcileAttentionOnStatus,
} from "./liveAttention";

export type { Attention };
export { attentionFor };

export interface LiveThread extends ThreadSummary {
  detail: string | null;
  /** When the current active run started (for the timer). */
  runStartedAt: number;
  lastEventAt: number;
  errorMessage: string | null;
  /** Background tasks currently running in this chat's live session (0 when none). */
  backgroundTasks: number;
}

/** Finished threads stay visible in the dock for this long. */
export const DOCK_LINGER_MS = 15 * 60_000;

const DOCK_DISMISSED_KEY = "neuron.dockDismissed";
const DISMISSED_TTL_MS = 24 * 60 * 60_000;

function readDismissed(): Record<string, number> {
  try {
    const raw = window.localStorage.getItem(DOCK_DISMISSED_KEY);
    if (!raw) return {};
    const parsed = JSON.parse(raw) as unknown;
    if (!parsed || typeof parsed !== "object") return {};
    const cutoff = Date.now() - DISMISSED_TTL_MS;
    const out: Record<string, number> = {};
    for (const [id, ts] of Object.entries(parsed as Record<string, unknown>)) {
      if (typeof ts === "number" && ts > cutoff) out[id] = ts;
    }
    return out;
  } catch {
    return {};
  }
}

function writeDismissed(map: Record<string, number>) {
  try {
    window.localStorage.setItem(DOCK_DISMISSED_KEY, JSON.stringify(map));
  } catch {
    // ignore storage errors
  }
}

/** Live-relevant events (high-frequency / timeline-only events never change any `LiveThread` field). */
function isLiveRelevant(event: AgentEventEnvelope["event"]): boolean {
  switch (event.kind) {
    case "MessageDelta":
    case "MessageCompleted":
    case "CommandOutput":
    case "ToolCallStart":
    case "ToolCallResult":
    case "TaskNotification":
    case "SubagentUpdate":
    case "TurnSummary":
    case "GroupItem":
      return false;
    default:
      return true;
  }
}

interface LiveState {
  threads: Record<string, LiveThread>;
  attention: Record<string, Attention>;
  /** Threads manually closed from the Live threads dock (`id -> dismissedAtMs`). */
  dockDismissed: Record<string, number>;

  hydrate: (summaries: ThreadSummary[], focusedThreadId?: string | null) => void;
  applyEvent: (envelope: AgentEventEnvelope, focusedThreadId: string | null) => void;
  setTitle: (threadId: string, title: string) => void;
  markSeen: (id: string) => void;
  clearAttention: () => void;
  /** Hide a single thread card from the Live threads dock (does not stop or delete the chat). */
  dismissFromDock: (id: string) => void;
  /** Hide multiple finished thread cards from the Live threads dock at once. */
  dismissFinishedFromDock: (ids: string[]) => void;
  /** A deleted chat leaves the dock and every live view. */
  remove: (id: string) => void;
  /** Forget every cached thread belonging to a forgotten remote device. */
  removeByDevice: (device: string) => void;
}

function fromSummary(s: ThreadSummary, previous?: LiveThread): LiveThread {
  const active = statusMeta(s.status).active;
  // Live-only fields survive a refresh only while the thread stays in the same active/inactive phase;
  // otherwise (e.g. a finished thread restarted, or data re-seeded) they are derived from the summary again.
  const samePhase = previous !== undefined && statusMeta(previous.status).active === active;
  return {
    ...s,
    planAutoApprove: s.planAutoApprove ?? false,
    taskPlan: s.taskPlan ?? [],
    detail: samePhase ? previous.detail : null,
    runStartedAt: samePhase ? previous.runStartedAt : active ? s.updatedAt : s.createdAt,
    lastEventAt: Math.max(previous?.lastEventAt ?? 0, s.updatedAt),
    errorMessage: samePhase && !active ? previous.errorMessage : null,
    backgroundTasks: previous?.backgroundTasks ?? 0,
  };
}

/** Events buffered per unhydrated thread while its `getThread` call is in flight. */
const pendingEvents = new Map<string, AgentEventEnvelope[]>();
/** Monotonic removal counters so an in-flight `getThread` started before `remove(id)` never re-inserts a ghost thread. */
const removeSeqs = new Map<string, number>();
const MAX_QUEUED_EVENTS = 64;

export const useLive = create<LiveState>((set, get) => ({
  threads: {},
  attention: {},
  dockDismissed: readDismissed(),

  hydrate: (summaries, focusedThreadId = useUi.getState().focusedThreadId) => {
    const advancedIds: string[] = [];
    set((state) => {
      // Periodic refreshes mostly bring unchanged rows: keep those objects (and the map itself when nothing
      // changed), otherwise every chat in the sidebar, dock and header re-renders at each refresh.
      let threads: Record<string, LiveThread> | null = null;
      let dockDismissed: Record<string, number> | null = null;
      let attention = state.attention;
      for (const s of summaries) {
        rememberGroup(s);
        const prev = state.threads[s.id];
        if (didSummaryAdvance(prev, s)) {
          advancedIds.push(s.id);
        }
        // Never let an older DB snapshot overwrite fresher live state (status, tokens, timers,
        // and event-driven fields like `title`, `permissionMode`, `planAutoApprove`)…
        const next =
          prev && prev.lastEventAt > s.updatedAt
            ? // …only static fields edited outside the event stream follow the older DB snapshot.
              {
                ...prev,
                model: s.model,
                effort: s.effort,
                cwd: s.cwd,
                projectId: s.projectId,
                projectName: s.projectName,
                pinnedAt: s.pinnedAt,
                archivedAt: s.archivedAt,
                workspace: s.workspace,
                contextTokens: prev.contextTokens ?? s.contextTokens,
                contextWindow: prev.contextWindow ?? s.contextWindow,
                contextCompactPercent: prev.contextCompactPercent ?? s.contextCompactPercent,
                contextCompactedAt: prev.contextCompactedAt ?? s.contextCompactedAt,
                taskPlan: prev.taskPlan.length > 0 ? prev.taskPlan : (s.taskPlan ?? []),
              }
            : fromSummary(s, prev);
        const kept = keepIfSame(prev, next);
        if (kept !== prev) {
          threads ??= { ...state.threads };
          threads[s.id] = kept;
        }
        // A participant never asks for attention itself: its group does.
        if (s.groupId === null) {
          attention = reconcileAttentionOnHydrate(attention, s.id, prev?.status, next.status, focusedThreadId);
        }
        // A dismissed thread re-enters the dock when a new run starts after it was closed.
        const dismissedAt = state.dockDismissed[s.id];
        if (
          dismissedAt !== undefined &&
          statusMeta(s.status).active &&
          (!prev || !statusMeta(prev.status).active) &&
          s.updatedAt > dismissedAt
        ) {
          dockDismissed ??= { ...state.dockDismissed };
          delete dockDismissed[s.id];
        }
      }
      if (dockDismissed) writeDismissed(dockDismissed);
      if (!threads && !dockDismissed && attention === state.attention) return state;
      return {
        ...(threads ? { threads } : {}),
        ...(dockDismissed ? { dockDismissed } : {}),
        ...(attention !== state.attention ? { attention } : {}),
      };
    });
    if (advancedIds.length > 0) {
      useChat.getState().resyncThreads(advancedIds, focusedThreadId);
      useAgentGraph.getState().resyncThreads(advancedIds, focusedThreadId);
    }
  },

  applyEvent: (envelope, focusedThreadId) => {
    const { threadId, ts, event } = envelope;
    const current = get().threads[threadId];
    if (!current) {
      const isFirst = !pendingEvents.has(threadId);
      let queue = pendingEvents.get(threadId);
      if (!queue) {
        queue = [];
        pendingEvents.set(threadId, queue);
      }
      if (isLiveRelevant(event)) {
        if (queue.length >= MAX_QUEUED_EVENTS) queue.shift();
        queue.push(envelope);
      }
      if (isFirst) {
        const startedRemoveSeq = removeSeqs.get(threadId) ?? 0;
        ipc
          .getThread(threadId)
          .then((summary) => {
            const queued = pendingEvents.get(threadId) ?? [];
            pendingEvents.delete(threadId);
            if ((removeSeqs.get(threadId) ?? 0) !== startedRemoveSeq) return;
            get().hydrate([summary], useUi.getState().focusedThreadId);
            let latestQueuedAttention: Attention | null = null;
            for (const item of queued) {
              const ev = item.event;
              if (ev.kind === "ThreadStatusChanged") latestQueuedAttention = attentionFor(ev.status);
              else if (ev.kind === "PermissionRequest") latestQueuedAttention = "approval";
              else if (ev.kind === "PermissionResolved" && latestQueuedAttention === "approval") {
                latestQueuedAttention = null;
              } else if (ev.kind === "ThreadError" && ev.fatal) latestQueuedAttention = "error";
              else if (ev.kind === "UserMessage") latestQueuedAttention = null;

              const liveOnly =
                ev.kind === "BackgroundTasksChanged" ||
                ev.kind === "ContextUsage" ||
                ev.kind === "PermissionRequest" ||
                ev.kind === "PermissionResolved";
              if (liveOnly || item.ts > summary.updatedAt) {
                get().applyEvent(item, useUi.getState().focusedThreadId);
              }
            }
            const after = get().threads[threadId];
            const currentFocused = useUi.getState().focusedThreadId;
            if (
              after &&
              after.groupId === null &&
              latestQueuedAttention !== null &&
              attentionFor(after.status) === latestQueuedAttention &&
              threadId !== currentFocused &&
              !(threadId in get().attention)
            ) {
              set((state) => ({
                attention: reconcileAttentionOnStatus(state.attention, threadId, after.status, currentFocused),
              }));
            }
          })
          .catch(() => {
            pendingEvents.delete(threadId);
          });
      }
      return;
    }

    if (event.kind === "ThreadTitleChanged") {
      get().setTitle(threadId, event.title);
      return;
    }

    // Returning before `set` avoids cloning `threads` and re-rendering the shell/sidebar/header on every token.
    if (!isLiveRelevant(event)) return;

    set((state) => {
      const t = state.threads[threadId];
      if (!t) return state;
      let next: LiveThread = { ...t, lastEventAt: ts, updatedAt: ts };
      let attention = state.attention;
      let dockDismissed = state.dockDismissed;

      switch (event.kind) {
        case "ThreadStatusChanged": {
          const wasActive = statusMeta(t.status).active;
          const isActive = statusMeta(event.status).active;
          next = {
            ...next,
            status: event.status,
            detail: event.detail,
            runStartedAt: !wasActive && isActive ? ts : t.runStartedAt,
            endedAt: isActive ? null : ts,
          };
          if (!wasActive && isActive && threadId in dockDismissed) {
            dockDismissed = { ...dockDismissed };
            delete dockDismissed[threadId];
            writeDismissed(dockDismissed);
          }
          attention = reconcileAttentionOnStatus(attention, threadId, event.status, focusedThreadId);
          break;
        }
        case "TokenUsageUpdate":
          next = {
            ...next,
            tokens: t.tokens + event.delta.input + event.delta.output,
            costUsd: t.costUsd + event.delta.costUsd,
          };
          break;
        case "ContextUsage":
          next = {
            ...next,
            contextTokens: event.usedTokens,
            contextWindow: event.windowTokens,
            contextCompactPercent: event.compactPercent,
            contextCompactedAt: event.compactedAt ?? t.contextCompactedAt,
          };
          break;
        case "ThreadError":
          next = {
            ...next,
            errorMessage: event.message,
            ...(event.fatal ? { status: "error" as const, detail: null, endedAt: ts } : {}),
          };
          if (event.fatal) attention = reconcileAttentionOnStatus(attention, threadId, "error", focusedThreadId);
          break;
        case "PermissionRequest":
          next = { ...next, status: "awaiting_approval", detail: event.toolName };
          attention = reconcileAttentionOnStatus(attention, threadId, "awaiting_approval", focusedThreadId);
          break;
        case "PermissionResolved":
          if (attention[threadId] === "approval") {
            attention = clearThreadAttention(attention, threadId);
          }
          break;
        case "PermissionModeChanged":
          next = { ...next, permissionMode: event.mode, planAutoApprove: event.planAutoApprove ?? false };
          break;
        case "BackgroundTasksChanged":
          next = { ...next, backgroundTasks: event.running };
          break;
        case "GroupStateChanged":
          next = { ...next, group: event.group };
          rememberGroup(next);
          break;
        case "TaskPlanUpdated":
          next = { ...next, taskPlan: event.tasks };
          break;
        case "UserMessage":
          attention = clearThreadAttention(attention, threadId);
          break;
      }
      const threads = { ...state.threads, [threadId]: next };
      if (t.groupId !== null) {
        attention = state.attention;
        // The group's totals are the sum of its participants'.
        const group = threads[t.groupId];
        if (group && event.kind === "TokenUsageUpdate") {
          threads[t.groupId] = {
            ...group,
            tokens: group.tokens + event.delta.input + event.delta.output,
            costUsd: group.costUsd + event.delta.costUsd,
          };
        }
      }
      return { threads, attention, dockDismissed };
    });
  },

  setTitle: (threadId, title) =>
    set((state) => {
      const prev = state.threads[threadId];
      if (!prev || prev.title === title) return state;
      return { threads: { ...state.threads, [threadId]: { ...prev, title } } };
    }),

  markSeen: (id) =>
    set((state) => {
      if (!(id in state.attention)) return state;
      const attention = { ...state.attention };
      delete attention[id];
      return { attention };
    }),

  clearAttention: () => set({ attention: {} }),

  dismissFromDock: (id) =>
    set((state) => {
      const dockDismissed = { ...state.dockDismissed, [id]: Date.now() };
      writeDismissed(dockDismissed);
      if (id in state.attention) {
        const attention = { ...state.attention };
        delete attention[id];
        return { dockDismissed, attention };
      }
      return { dockDismissed };
    }),

  dismissFinishedFromDock: (ids) =>
    set((state) => {
      if (ids.length === 0) return state;
      const now = Date.now();
      const dockDismissed = { ...state.dockDismissed };
      let attention: Record<string, Attention> | null = null;
      let changed = false;
      for (const id of ids) {
        const thread = state.threads[id];
        if (thread && statusMeta(thread.status).active) continue;
        dockDismissed[id] = now;
        changed = true;
        if (id in state.attention) {
          attention ??= { ...state.attention };
          delete attention[id];
        }
      }
      if (!changed) return state;
      writeDismissed(dockDismissed);
      return attention ? { dockDismissed, attention } : { dockDismissed };
    }),

  remove: (id) => {
    pendingEvents.delete(id);
    removeSeqs.set(id, (removeSeqs.get(id) ?? 0) + 1);
    set((state) => {
      if (!(id in state.threads) && !(id in state.attention) && !(id in state.dockDismissed)) return state;
      const threads = { ...state.threads };
      const attention = { ...state.attention };
      const dockDismissed = { ...state.dockDismissed };
      delete threads[id];
      delete attention[id];
      if (id in dockDismissed) {
        delete dockDismissed[id];
        writeDismissed(dockDismissed);
      }
      return { threads, attention, dockDismissed };
    });
  },

  removeByDevice: (device) => {
    const ids = Object.keys(get().threads).filter((id) => deviceOfThread(id) === device);
    for (const id of ids) {
      pendingEvents.delete(id);
      removeSeqs.set(id, (removeSeqs.get(id) ?? 0) + 1);
    }
    if (ids.length === 0) return;
    const drop = new Set(ids);
    set((state) => {
      const threads = { ...state.threads };
      const attention = { ...state.attention };
      const dockDismissed = { ...state.dockDismissed };
      let dismissedChanged = false;
      for (const id of drop) {
        delete threads[id];
        delete attention[id];
        if (id in dockDismissed) {
          delete dockDismissed[id];
          dismissedChanged = true;
        }
      }
      if (dismissedChanged) writeDismissed(dockDismissed);
      return { threads, attention, dockDismissed };
    });
  },
}));

/** Ids shown in the dock: active threads first (newest run first), then recently finished. Groups, not their members. */
export function selectDockIds(state: LiveState, now: number): string[] {
  const all = Object.values(state.threads).filter((t) => t.groupId === null && !(t.id in state.dockDismissed));
  const active = all
    .filter((t) => statusMeta(t.status).active)
    .sort((a, b) => b.runStartedAt - a.runStartedAt);
  const recent = all
    .filter(
      (t) =>
        !statusMeta(t.status).active &&
        t.status !== "idle" &&
        (t.id in state.attention || t.backgroundTasks > 0 || now - (t.endedAt ?? t.updatedAt) < DOCK_LINGER_MS),
    )
    .sort((a, b) => (b.endedAt ?? b.updatedAt) - (a.endedAt ?? a.updatedAt));
  return [...active, ...recent].map((t) => t.id);
}
