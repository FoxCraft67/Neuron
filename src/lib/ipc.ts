/**
 * The ONLY module allowed to call Tauri `invoke` / `listen`.
 * Every command and event is typed with bindings generated from Rust (`src/bindings`, via ts-rs).
 */
import { convertFileSrc, invoke } from "@tauri-apps/api/core";
import { listen, type UnlistenFn } from "@tauri-apps/api/event";
import { isAgentEnvelope } from "./envelopeGuard";
import { getCurrentWebview } from "@tauri-apps/api/webview";
import { getCurrentWindow } from "@tauri-apps/api/window";
import { open as openDialog } from "@tauri-apps/plugin-dialog";
import { isPermissionGranted, requestPermission } from "@tauri-apps/plugin-notification";
import type { AddMcpServerInput } from "@/bindings/AddMcpServerInput";
import type { AgentAccess } from "@/bindings/AgentAccess";
import type { AgentEventEnvelope } from "@/bindings/AgentEventEnvelope";
import type { AgentExtensionsSnapshot } from "@/bindings/AgentExtensionsSnapshot";
import type { CatalogPage } from "@/bindings/CatalogPage";
import type { CatalogQuery } from "@/bindings/CatalogQuery";
import type { CreateSkillInput } from "@/bindings/CreateSkillInput";
import type { InstallPluginInput } from "@/bindings/InstallPluginInput";
import type { MarketplaceList } from "@/bindings/MarketplaceList";
import type { ExtensionScope } from "@/bindings/ExtensionScope";
import type { McpHealthResult } from "@/bindings/McpHealthResult";
import type { SkillDocument } from "@/bindings/SkillDocument";
import type { CliUpdateInfo } from "@/bindings/CliUpdateInfo";
import type { AppInfo } from "@/bindings/AppInfo";
import type { ChatItem } from "@/bindings/ChatItem";
import type { SubagentNode } from "@/bindings/SubagentNode";
import type { AgyMcpStatus } from "@/bindings/AgyMcpStatus";
import type { AppSettings } from "@/bindings/AppSettings";
import type { WindowBackdrop } from "@/bindings/WindowBackdrop";
import type { Attachment } from "@/bindings/Attachment";
import type { AgentLiveQuotas } from "@/bindings/AgentLiveQuotas";
import type { AgentKind } from "@/bindings/AgentKind";
import type { SlashCommand } from "@/bindings/SlashCommand";
import type { PricingStatus } from "@/bindings/PricingStatus";
import type { GenericCliProfile } from "@/bindings/GenericCliProfile";
import type { GenericCliTest } from "@/bindings/GenericCliTest";
import type { ContextBundle } from "@/bindings/ContextBundle";
import type { ImportedMemory } from "@/bindings/ImportedMemory";
import type { LocalMemorySource } from "@/bindings/LocalMemorySource";
import type { Memory } from "@/bindings/Memory";
import type { MemoryImportOrigin } from "@/bindings/MemoryImportOrigin";
import type { MemoryCategory } from "@/bindings/MemoryCategory";
import type { MemoryHit } from "@/bindings/MemoryHit";
import type { MemoryInfo } from "@/bindings/MemoryInfo";
import type { MessageHit } from "@/bindings/MessageHit";
import type { ProjectContextFile } from "@/bindings/ProjectContextFile";
import type { ProjectOverview } from "@/bindings/ProjectOverview";
import type { NewGroupChatInput } from "@/bindings/NewGroupChatInput";
import type { NewThreadInput } from "@/bindings/NewThreadInput";
import type { ProviderCatalog } from "@/bindings/ProviderCatalog";
import type { ThreadSettingsInput } from "@/bindings/ThreadSettingsInput";
import type { DashboardSnapshot } from "@/bindings/DashboardSnapshot";
import type { IpcError } from "@/bindings/IpcError";
import type { ProjectSummary } from "@/bindings/ProjectSummary";
import type { DirListing } from "@/bindings/DirListing";
import type { ProviderUpdate } from "@/bindings/ProviderUpdate";
import type { ProviderUsage } from "@/bindings/ProviderUsage";
import type { ThreadSummary } from "@/bindings/ThreadSummary";
import type { UsageRange } from "@/bindings/UsageRange";
import type { UsageReport } from "@/bindings/UsageReport";
import type { AccessLevel } from "@/bindings/AccessLevel";
import type { NearbyDevice } from "@/bindings/NearbyDevice";
import type { PairingCode } from "@/bindings/PairingCode";
import type { RemoteCapabilities } from "@/bindings/RemoteCapabilities";
import type { RemoteDevices } from "@/bindings/RemoteDevices";
import type { RemoteEventPayload } from "@/bindings/RemoteEventPayload";
import type { RemoteStatus } from "@/bindings/RemoteStatus";
import type { WorkspaceGrant } from "@/bindings/WorkspaceGrant";
import type { WorkspaceScope } from "@/bindings/WorkspaceScope";
import type { MobileInstallOutcome } from "@/bindings/MobileInstallOutcome";
import type { MobileUpdateInfo } from "@/bindings/MobileUpdateInfo";
import type { MobileUpdateProgress } from "@/bindings/MobileUpdateProgress";
import type { UpdateInfo } from "@/bindings/UpdateInfo";
import type { UpdateProgress } from "@/bindings/UpdateProgress";
import type { UpdateResult } from "@/bindings/UpdateResult";
import type { ClipboardContent } from "@/bindings/ClipboardContent";
import type { CrashReport } from "@/bindings/CrashReport";
import type { WebviewInfo } from "@/bindings/WebviewInfo";
import {
  connectedHosts,
  deviceOfProject,
  deviceOfThread,
  rememberProject,
  rememberThread,
} from "@/lib/deviceRouting";
import { STATUS } from "@/lib/status";

/** Must match `AGENT_EVENT_CHANNEL` in `src-tauri/src/agents/events.rs`. */
export const AGENT_EVENT_CHANNEL = "agent://event";
/** memory.md edited outside the app, or an agent saved a memory through MCP. */
const MEMORY_CHANGED_CHANNEL = "memory://changed";
/** Subscription windows refreshed outside a chat turn (Antigravity `/quota`). */
const QUOTAS_CHANGED_CHANNEL = "quotas://changed";
/** A native notification was clicked; payload = the chat it was about (or null). */
const NOTIFICATION_CLICKED_CHANNEL = "notification://clicked";

/** An event of a paired device (`remote::REMOTE_EVENT_CHANNEL`). */
export const REMOTE_EVENT_CHANNEL = "remote://event";
/** Paired devices, connections, nearby devices or the pairing window changed. */
const REMOTE_STATUS_CHANNEL = "remote://status";
/** A paired device's event stream fell behind: reload its lists. */
const REMOTE_RESYNC = "remote://resync";
/** A merged list never waits longer than this for a device. */
const REMOTE_LIST_TIMEOUT_MS = 4000;
const RECENT_LIMIT = 12;

/** True when running inside the Tauri webview (false in a plain browser via `npm run dev`). */
export const isTauri = (): boolean => "__TAURI_INTERNALS__" in window;

function isIpcError(value: unknown): value is IpcError {
  return (
    typeof value === "object" &&
    value !== null &&
    "kind" in value &&
    "message" in value &&
    typeof (value as { message: unknown }).message === "string"
  );
}

/** Human-readable message for any rejected IPC call. */
export function ipcErrorMessage(err: unknown): string {
  if (isIpcError(err)) return err.message;
  if (err instanceof Error) return err.message;
  // Mobile plugins (camera, scanner…) reject with `{ message, code? }`, not an AppError.
  if (typeof err === "object" && err !== null) {
    const message = (err as { message?: unknown }).message;
    if (typeof message === "string" && message) return message;
    try {
      return JSON.stringify(err);
    } catch {
      return String(err);
    }
  }
  return String(err);
}

/** A command on this device (`device` null) or on a paired host (same name and arguments, through `remote_call`). */
function call<T>(device: string | null, cmd: string, args: Record<string, unknown> = {}): Promise<T> {
  if (!device) return invoke<T>(cmd, args);
  return invoke<T>("remote_call", { device, method: cmd, args });
}

function withTimeout<T>(promise: Promise<T>, ms: number): Promise<T> {
  return new Promise<T>((resolve, reject) => {
    const timer = window.setTimeout(() => reject(new Error("timeout")), ms);
    promise.then(
      (value) => {
        window.clearTimeout(timer);
        resolve(value);
      },
      (err: unknown) => {
        window.clearTimeout(timer);
        reject(err);
      },
    );
  });
}

/** Last answer of each device per list: a slow or unreachable device keeps showing what it had. */
const lastThreads = new Map<string, ThreadSummary[]>();
const lastProjects = new Map<string, ProjectSummary[]>();
const lastRunning = new Map<string, string[]>();

/** Drop cached list snapshots of a forgotten paired host. */
export function clearRemoteDeviceCache(device: string): void {
  lastThreads.delete(device);
  lastProjects.delete(device);
  lastRunning.delete(device);
}

/** The same command on every connected host, each bounded in time; `[device, value]` pairs. */
async function fromHosts<T>(
  cache: Map<string, T>,
  cmd: string,
  args: Record<string, unknown> = {},
): Promise<Array<[string, T]>> {
  const answers = await Promise.all(
    connectedHosts().map(async (device): Promise<[string, T] | null> => {
      try {
        const value = await withTimeout(call<T>(device, cmd, args), REMOTE_LIST_TIMEOUT_MS);
        cache.set(device, value);
        return [device, value];
      } catch {
        const last = cache.get(device);
        return last === undefined ? null : [device, last];
      }
    }),
  );
  return answers.filter((a): a is [string, T] => a !== null);
}

/**
 * A host running an older Neuron omits fields added since (`workspace`): fill them with their "absent" value so
 * the UI can rely on the generated types (`null`, never `undefined`).
 */
function normalizeThread(t: ThreadSummary): ThreadSummary {
  if (
    t.workspace !== undefined &&
    t.contextTokens !== undefined &&
    t.contextWindow !== undefined &&
    t.contextCompactPercent !== undefined &&
    t.contextCompactedAt !== undefined &&
    t.planAutoApprove !== undefined &&
    t.taskPlan !== undefined &&
    t.group !== undefined &&
    t.groupId !== undefined
  ) {
    return t;
  }
  return {
    ...t,
    workspace: t.workspace ?? null,
    contextTokens: t.contextTokens ?? null,
    contextWindow: t.contextWindow ?? null,
    contextCompactPercent: t.contextCompactPercent ?? null,
    contextCompactedAt: t.contextCompactedAt ?? null,
    planAutoApprove: t.planAutoApprove ?? false,
    taskPlan: Array.isArray(t.taskPlan) ? t.taskPlan : [],
    group: t.group ?? null,
    groupId: t.groupId ?? null,
  };
}

/** A group chat of another device: the hidden chats of its participants live there too. */
function rememberMembers(device: string, thread: ThreadSummary): void {
  for (const m of thread.group?.members ?? []) rememberThread(device, m.threadId);
}

/** `call` for a command answering one chat (normalized, see `normalizeThread`). */
async function callThread(device: string | null, cmd: string, args: Record<string, unknown>): Promise<ThreadSummary> {
  const thread = normalizeThread(await call<ThreadSummary>(device, cmd, args));
  if (device) rememberMembers(device, thread);
  return thread;
}

async function remoteThreads(limit?: number): Promise<ThreadSummary[]> {
  const lists = await fromHosts(lastThreads, "list_threads", { limit });
  for (const [device, list] of lists) {
    for (const t of list) {
      rememberThread(device, t.id);
      rememberMembers(device, t);
    }
  }
  return lists.flatMap(([, list]) => list.map(normalizeThread));
}

async function remoteProjects(): Promise<ProjectSummary[]> {
  const lists = await fromHosts(lastProjects, "list_projects");
  for (const [device, list] of lists) for (const p of list) rememberProject(device, p.id);
  return lists.flatMap(([, list]) => list);
}

/** Most recently updated first. */
function byRecent(a: ThreadSummary, b: ThreadSummary): number {
  return b.updatedAt - a.updatedAt;
}

/** Local attachments of a message for a chat of `device`: copied there first (their copies on that device). */
async function toDevice(device: string | null, attachments: Attachment[]): Promise<Attachment[]> {
  if (!device || attachments.length === 0) return attachments;
  return invoke<Attachment[]>("remote_upload_attachments", { device, attachments });
}

/** Files of a chat of another device (its paths), copied into a local cache so the webview can show them. */
async function fromDevice(threadId: string, attachments: Attachment[]): Promise<Attachment[]> {
  const device = deviceOfThread(threadId);
  if (!device || attachments.length === 0) return attachments;
  return invoke<Attachment[]>("remote_fetch_attachments", { device, threadId, attachments });
}

/** History of a chat of another device: its user attachments made local (fetched once, then cached). */
async function localHistory(threadId: string, items: ChatItem[]): Promise<ChatItem[]> {
  if (!deviceOfThread(threadId) || !items.some((it) => it.kind === "user" && it.attachments.length > 0)) return items;
  return Promise.all(
    items.map(async (it) =>
      it.kind === "user" && it.attachments.length > 0
        ? { ...it, attachments: await fromDevice(threadId, it.attachments).catch(() => it.attachments) }
        : it,
    ),
  );
}

export { isAgentEnvelope };

export const ipc = {
  appInfo: () => invoke<AppInfo>("app_info"),
  /** Forward a frontend diagnostic to the backend log (never throws). */
  log: (level: "error" | "warn" | "info", message: string) =>
    invoke<void>("frontend_log", { level, message }).catch(() => undefined),

  // Accueil / dock / palette
  /** This device's snapshot, with the active / recent chats and projects of the connected devices merged in
   * (usage, quotas and providers stay this device's). */
  dashboardSnapshot: async (range?: UsageRange): Promise<DashboardSnapshot> => {
    const [local, threads, projects] = await Promise.all([
      invoke<DashboardSnapshot>("dashboard_snapshot", { range }),
      remoteThreads(RECENT_LIMIT),
      remoteProjects(),
    ]);
    if (threads.length === 0 && projects.length === 0) return local;
    const active = threads.filter((t) => STATUS[t.status].active);
    return {
      ...local,
      activeThreads: [...local.activeThreads, ...active].sort(byRecent),
      recentThreads: [...local.recentThreads, ...threads].sort(byRecent).slice(0, RECENT_LIMIT),
      projects: [...local.projects, ...projects],
    };
  },
  usageReport: (range: UsageRange) => invoke<UsageReport>("usage_report", { range }),
  /** Ask the agents for fresh subscription windows (throttled; the answer arrives as `quotas://changed`). */
  refreshQuotas: () => invoke<void>("refresh_quotas"),
  /** Subscription windows of a paired computer (its own accounts). */
  deviceQuotas: async (device: string): Promise<AgentLiveQuotas[]> =>
    (await call<DashboardSnapshot>(device, "dashboard_snapshot", { range: "day" })).liveQuotas ?? [],
  /** `refreshQuotas` on a paired computer. */
  refreshDeviceQuotas: (device: string) => call<void>(device, "refresh_quotas"),
  updateProvider: (update: ProviderUpdate) => invoke<ProviderUsage>("update_provider", { update }),
  /** Projects of this device, then of the connected devices. */
  listProjects: async (): Promise<ProjectSummary[]> => {
    const [local, remote] = await Promise.all([invoke<ProjectSummary[]>("list_projects"), remoteProjects()]);
    return remote.length === 0 ? local : [...local, ...remote];
  },
  /** Chats of every connected device, most recent first. */
  listThreads: async (limit?: number): Promise<ThreadSummary[]> => {
    const [local, remote] = await Promise.all([invoke<ThreadSummary[]>("list_threads", { limit }), remoteThreads(limit)]);
    if (remote.length === 0) return local;
    const merged = [...local, ...remote].sort(byRecent);
    return limit === undefined ? merged : merged.slice(0, limit);
  },
  getThread: (id: string) => callThread(deviceOfThread(id), "get_thread", { id }),

  // Threads & chat
  /** On this device, or on `device` (a project's chats are created on the project's device). */
  createThread: async (input: NewThreadInput, device: string | null = deviceOfProject(input.projectId)) => {
    const attachments = await toDevice(device, input.attachments);
    const chat = await callThread(device, "create_thread", { input: { ...input, attachments } });
    rememberThread(device, chat.id);
    return chat;
  },
  sendMessage: async (threadId: string, text: string, attachments: Attachment[] = []) => {
    const device = deviceOfThread(threadId);
    return call<void>(device, "send_message", { threadId, text, attachments: await toDevice(device, attachments) });
  },
  /** Several agents in one conversation, all on this device or all on `device`. */
  createGroupChat: async (input: NewGroupChatInput, device: string | null = deviceOfProject(input.projectId)) => {
    const attachments = await toDevice(device, input.attachments);
    const chat = await callThread(device, "create_group_chat", { input: { ...input, attachments } });
    rememberThread(device, chat.id);
    return chat;
  },
  /** Resumes a paused / stopped group, or one participant (`memberId`: its hidden chat). */
  continueGroup: (threadId: string, memberId: string | null = null) =>
    call<void>(deviceOfThread(threadId), "continue_group", { threadId, memberId }),
  setGroupTurns: (threadId: string, maxTurns: number) =>
    call<void>(deviceOfThread(threadId), "set_group_turns", { threadId, maxTurns }),
  /** What a participant did behind one of its messages. */
  groupWork: (memberId: string, fromSeq: number, toSeq: number) =>
    call<ChatItem[]>(deviceOfThread(memberId), "get_group_work", { memberId, fromSeq, toSeq }),
  /** Slash commands of a provider in a folder (« / » menu; cached 15 min server-side). */
  listSlashCommands: (agent: AgentKind, cwd: string | null, device: string | null = null) =>
    call<SlashCommand[]>(device, "list_slash_commands", { agent, cwd }),
  /** Existing image files among the paths an agent mentioned in a chat (served to the webview). */
  agentImages: (threadId: string, paths: string[]) =>
    call<Attachment[]>(deviceOfThread(threadId), "agent_images", { threadId, paths }).then((found) =>
      fromDevice(threadId, found),
    ),
  /** Copy files into Neuron's attachments folder (« + » button). */
  importAttachments: (paths: string[]) => invoke<Attachment[]>("import_attachments", { paths }),
  /** Save a pasted image (base64 without the data: prefix). */
  /** On `device` when the message goes to a chat of another device (the attachment must live there). */
  pasteAttachment: (name: string, mime: string, data: string, device: string | null = null) =>
    call<Attachment>(device, "paste_attachment", { name, mime, data }),
  /** Native file picker (several files); resolves to [] when cancelled. */
  pickFiles: async (): Promise<string[]> => {
    const picked = await openDialog({ multiple: true, directory: false });
    if (Array.isArray(picked)) return picked;
    return typeof picked === "string" ? [picked] : [];
  },
  /** `mode`: approving a plan also picks the mode to run it in (refusing with a mode = keep planning). */
  respondPermission: (
    threadId: string,
    requestId: string,
    allow: boolean,
    mode: string | null = null,
    /** Replies to Claude's AskUserQuestion: question → answer. */
    answers: Record<string, string> | null = null,
  ) => call<void>(deviceOfThread(threadId), "respond_permission", { threadId, requestId, allow, mode, answers }),
  stopThread: (threadId: string) => call<void>(deviceOfThread(threadId), "stop_thread", { threadId }),
  threadHistory: async (threadId: string) =>
    localHistory(threadId, await call<ChatItem[]>(deviceOfThread(threadId), "get_thread_history", { threadId })),
  threadSubagents: (threadId: string) =>
    call<SubagentNode[]>(deviceOfThread(threadId), "get_thread_subagents", { threadId }),
  renameThread: (threadId: string, title: string) =>
    call<void>(deviceOfThread(threadId), "rename_thread", { threadId, title }),
  deleteThread: (threadId: string) => call<void>(deviceOfThread(threadId), "delete_thread", { threadId }),
  restoreThread: (threadId: string) => callThread(deviceOfThread(threadId), "restore_thread", { threadId }),
  setThreadPinned: (threadId: string, pinned: boolean) =>
    callThread(deviceOfThread(threadId), "set_thread_pinned", { threadId, pinned }),
  setThreadArchived: (threadId: string, archived: boolean) =>
    callThread(deviceOfThread(threadId), "set_thread_archived", { threadId, archived }),
  moveThread: (threadId: string, projectId: string | null) =>
    callThread(deviceOfThread(threadId), "move_thread", { threadId, projectId }),
  /** Full-text search across chat messages of this device and every connected device. */
  searchMessages: async (query: string, limit?: number): Promise<MessageHit[]> => {
    if (!query.trim()) return [];
    const hosts = connectedHosts();
    if (hosts.length === 0) return invoke<MessageHit[]>("search_messages", { query, limit });
    const [local, ...remotes] = await Promise.all([
      invoke<MessageHit[]>("search_messages", { query, limit }),
      ...hosts.map(async (device): Promise<MessageHit[]> => {
        try {
          const hits = await withTimeout(
            call<MessageHit[]>(device, "search_messages", { query, limit }),
            REMOTE_LIST_TIMEOUT_MS,
          );
          for (const hit of hits) {
            rememberThread(device, hit.threadId);
            if (hit.projectId) rememberProject(device, hit.projectId);
          }
          return hits;
        } catch {
          return [];
        }
      }),
    ]);
    const remote = remotes.flat();
    if (remote.length === 0) return local;
    const merged = [...local, ...remote].sort((a, b) => b.ts - a.ts);
    return limit === undefined ? merged : merged.slice(0, limit);
  },
  /** Running chats of every connected device. */
  runningThreads: async (): Promise<string[]> => {
    const [local, remote] = await Promise.all([invoke<string[]>("running_threads"), fromHosts(lastRunning, "running_threads")]);
    for (const [device, ids] of remote) for (const id of ids) rememberThread(device, id);
    return [...local, ...remote.flatMap(([, ids]) => ids)];
  },
  promptHistory: (projectId?: string | null) =>
    call<string[]>(deviceOfProject(projectId), "prompt_history", { projectId: projectId ?? null }),
  /** Folder a chat without project starts in, on this device or on `device`. */
  defaultCwd: (device: string | null = null) => call<string>(device, "default_cwd"),
  updateThreadSettings: (threadId: string, settings: ThreadSettingsInput) =>
    callThread(deviceOfThread(threadId), "update_thread_settings", { threadId, settings }),
  /** Registers an existing folder of this device (or of `device`) as a project; that device's project list. */
  createProject: async (path: string, name?: string, device: string | null = null): Promise<ProjectSummary[]> => {
    const list = await call<ProjectSummary[]>(device, "create_project", { path, name: name ?? null });
    for (const p of list) rememberProject(device, p.id);
    return list;
  },
  /** Creates the folder `parent/name` on this device (or on `device`) and registers it as a project. */
  createProjectFolder: async (parent: string, name: string, device: string | null = null): Promise<ProjectSummary[]> => {
    const list = await call<ProjectSummary[]>(device, "create_project_folder", { parent, name });
    for (const p of list) rememberProject(device, p.id);
    return list;
  },
  /** Sub-folders of `path` (home folder when null) on this device or on `device`. */
  listDirectory: (path: string | null, device: string | null = null) =>
    call<DirListing>(device, "list_directory", { path }),
  renameProject: (projectId: string, name: string) =>
    call<ProjectSummary>(deviceOfProject(projectId), "rename_project", { projectId, name }),
  deleteProject: (projectId: string) => call<ProjectSummary[]>(deviceOfProject(projectId), "delete_project", { projectId }),
  // Project context (.neuron/context.md) & injected context
  projectContext: (projectId: string) =>
    call<ProjectContextFile>(deviceOfProject(projectId), "project_context", { projectId }),
  saveProjectContext: (projectId: string, content: string) =>
    call<void>(deviceOfProject(projectId), "save_project_context", { projectId, content }),
  projectOverview: (projectId: string) =>
    call<ProjectOverview>(deviceOfProject(projectId), "project_overview", { projectId }),
  threadContext: (threadId: string) => call<ContextBundle | null>(deviceOfThread(threadId), "thread_context", { threadId }),
  // Paramètres
  getAppSettings: () => invoke<AppSettings>("get_app_settings"),
  updateAppSettings: (settings: AppSettings) => invoke<AppSettings>("update_app_settings", { settings }),
  /** Native blurred desktop behind the main window (glass theme, Windows 11): supported here, shown now. */
  windowBackdrop: () => invoke<WindowBackdrop>("window_backdrop"),
  /** Pick an image for the wallpaper, copy it into Neuron's data (returns the copy's path), or null when cancelled. */
  pickWallpaper: async (): Promise<string | null> => {
    const picked = await openDialog({
      multiple: false,
      directory: false,
      filters: [{ name: "Images", extensions: ["png", "jpg", "jpeg", "webp", "gif", "avif", "bmp"] }],
    });
    if (typeof picked !== "string") return null;
    return invoke<string>("import_wallpaper", { path: picked });
  },
  testGenericCli: (profile: GenericCliProfile) => invoke<GenericCliTest>("test_generic_cli", { profile }),
  pricingStatus: () => invoke<PricingStatus>("pricing_status"),
  refreshPrices: () => invoke<PricingStatus>("refresh_prices"),
  // Global memory (~/.neuron/memory.md ⇄ SQLite) & its MCP server
  listMemories: () => invoke<Memory[]>("list_memories"),
  createMemory: (category: MemoryCategory, content: string) => invoke<Memory>("create_memory", { category, content }),
  updateMemory: (id: string, category: MemoryCategory, content: string) =>
    invoke<Memory>("update_memory", { id, category, content }),
  deleteMemory: (id: string) => invoke<void>("delete_memory", { id }),
  searchMemories: (query: string, limit?: number) => invoke<MemoryHit[]>("search_memories", { query, limit }),
  memoryInfo: () => invoke<MemoryInfo>("memory_info"),
  openMemoryFile: () => invoke<void>("open_memory_file"),
  /** Open a folder (project, chat working directory) in the system file manager. */
  openFolder: (path: string) => invoke<void>("open_folder", { path }),
  /** Open a web / mail link (from a chat answer) in the default browser — http, https and mailto only. */
  openLink: (url: string) => invoke<void>("open_link", { url }),
  memoryImportSources: () => invoke<LocalMemorySource[]>("memory_import_sources"),
  readMemoryImportFile: (path: string) => invoke<string>("read_memory_import_file", { path }),
  splitMemoryImport: (text: string) => invoke<ImportedMemory[]>("split_memory_import", { text }),
  reformulateMemoryImport: (agent: AgentKind, text: string) =>
    invoke<ImportedMemory[]>("reformulate_memory_import", { agent, text }),
  importMemories: (items: ImportedMemory[], origin: MemoryImportOrigin) =>
    invoke<number>("import_memories", { items, origin }),
  /** One text file to import (memory export), or null when cancelled. */
  pickImportFile: async (): Promise<string | null> => {
    const picked = await openDialog({
      multiple: false,
      directory: false,
      filters: [{ name: "Texte", extensions: ["txt", "md", "json"] }],
    });
    return typeof picked === "string" ? picked : null;
  },
  antigravityMcpStatus: () => invoke<AgyMcpStatus>("antigravity_mcp_status"),
  connectAntigravityMcp: () => invoke<AgyMcpStatus>("connect_antigravity_mcp"),
  disconnectAntigravityMcp: () => invoke<AgyMcpStatus>("disconnect_antigravity_mcp"),
  /** Models per provider, read from the installed CLIs (cached 10 min server-side). */
  /** Models of the CLIs installed on this device, or on `device`. */
  listModels: (refresh = false, device: string | null = null) =>
    call<ProviderCatalog[]>(device, "list_models", { refresh }),
  /** Installed / signed-in state of the CLIs on this device, or on `device`. */
  agentAccess: (refresh = false, device: string | null = null) =>
    call<AgentAccess[]>(device, "agent_access", { refresh }),
  checkAgentAccess: (agent: AgentKind) => invoke<AgentAccess>("check_agent_access", { agent }),
  installAgent: (agent: AgentKind) => invoke<void>("install_agent", { agent }),
  loginAgent: (agent: AgentKind) => invoke<void>("login_agent", { agent }),
  /** Installed / latest version of each agent CLI (this device only); `refresh` asks the registries now. */
  cliUpdates: (refresh = false) => invoke<CliUpdateInfo[]>("cli_updates", { refresh }),
  /** Opens a terminal running the CLI's own updater (`claude update`, `codex update`, `agy update`). */
  updateCli:(agent: AgentKind) => invoke<void>("update_cli", { agent }),
  /** MCP servers, skills, and config paths (global, per-project, or per-thread; routes to paired hosts). */
  listAgentExtensions: (opts?: {
    projectId?: string | null;
    threadId?: string | null;
    agent?: AgentKind | null;
    device?: string | null;
  }): Promise<AgentExtensionsSnapshot> => {
    const projectId = opts?.projectId ?? null;
    const threadId = opts?.threadId ?? null;
    const agent = opts?.agent ?? null;
    const device =
      opts?.device ?? (threadId ? deviceOfThread(threadId) : projectId ? deviceOfProject(projectId) : null);
    return call<AgentExtensionsSnapshot>(device, "list_agent_extensions", { projectId, threadId, agent });
  },
  /** Read a skill Markdown file for in-app preview (restricted to allowed skill roots). */
  readSkillFile: (
    path: string,
    opts?: { projectId?: string | null; threadId?: string | null; device?: string | null },
  ): Promise<SkillDocument> => {
    const projectId = opts?.projectId ?? null;
    const threadId = opts?.threadId ?? null;
    const device =
      opts?.device ?? (threadId ? deviceOfThread(threadId) : projectId ? deviceOfProject(projectId) : null);
    return call<SkillDocument>(device, "read_skill_file", { path, projectId, threadId });
  },
  /** Open a local MCP config file or skill file/folder with the OS default application (local only). */
  openExtensionPath: (path: string, projectId: string | null = null, threadId: string | null = null): Promise<void> =>
    invoke<void>("open_extension_path", { path, projectId, threadId }),
  /** Add an MCP server via the agent CLI's official `mcp add` command (local only). */
  addMcpServer: (input: AddMcpServerInput): Promise<void> => invoke<void>("add_mcp_server", { input }),
  /** Remove an MCP server via the agent CLI's official `mcp remove` command (local only). */
  removeMcpServer: (
    agent: AgentKind,
    name: string,
    scope: ExtensionScope,
    projectId: string | null = null,
  ): Promise<void> => invoke<void>("remove_mcp_server", { agent, name, scope, projectId }),
  /** Enable or disable an MCP server (Antigravity global or Claude Code per project; local only). */
  setMcpEnabled: (
    agent: AgentKind,
    name: string,
    scope: ExtensionScope,
    enabled: boolean,
    projectId: string | null = null,
  ): Promise<void> => invoke<void>("set_mcp_enabled", { agent, name, scope, enabled, projectId }),
  /** Run an opt-in health check on a single MCP server (local only). */
  checkMcpHealth: (
    agent: AgentKind,
    name: string,
    projectId: string | null = null,
  ): Promise<McpHealthResult> => invoke<McpHealthResult>("check_mcp_health", { agent, name, projectId }),
  /** Create a new `<root>/<name>/SKILL.md` file (local only). Returns the created file path. */
  createSkill: (input: CreateSkillInput): Promise<string> => invoke<string>("create_skill", { input }),
  /** Delete a user/project skill folder, or unlink a symlink/junction safely (local only). */
  deleteSkill: (filePath: string, projectId: string | null = null): Promise<void> =>
    invoke<void>("delete_skill", { filePath, projectId }),
  /** Enable or disable an installed plugin via its CLI (`claude plugin enable|disable`, `agy plugin …`; local only). */
  setPluginEnabled: (
    agent: AgentKind,
    id: string,
    scope: ExtensionScope,
    enabled: boolean,
    projectId: string | null = null,
  ): Promise<void> => invoke<void>("set_plugin_enabled", { agent, id, scope, enabled, projectId }),
  /** Uninstall a plugin via its CLI (`claude plugin uninstall`, `codex plugin remove`, `agy plugin uninstall`; local only). */
  uninstallPlugin: (
    agent: AgentKind,
    id: string,
    scope: ExtensionScope,
    projectId: string | null = null,
  ): Promise<void> => invoke<void>("uninstall_plugin", { agent, id, scope, projectId }),
  /** One page of the plugin store: CLI marketplace catalogs filtered / sorted in Rust (local only). */
  searchPluginCatalog: (query: CatalogQuery): Promise<CatalogPage> =>
    invoke<CatalogPage>("search_plugin_catalog", { query }),
  /** `claude plugin details` (component inventory + projected token cost, plain text; empty for other CLIs). */
  pluginDetails: (agent: AgentKind, id: string): Promise<string> => invoke<string>("plugin_details", { agent, id }),
  /** Install a plugin through its CLI (local only). */
  installPlugin: (input: InstallPluginInput): Promise<void> => invoke<void>("install_plugin", { input }),
  /** Update a Claude plugin to its latest version (local only). */
  updatePlugin: (agent: AgentKind, id: string, projectId: string | null = null): Promise<void> =>
    invoke<void>("update_plugin", { agent, id, projectId }),
  /** Marketplaces configured in Claude Code and Codex (local only). */
  listPluginMarketplaces: (): Promise<MarketplaceList> => invoke<MarketplaceList>("list_plugin_marketplaces"),
  /** Add a marketplace (`owner/repo`, git URL or path) to a CLI (local only). */
  addPluginMarketplace: (agent: AgentKind, source: string): Promise<void> =>
    invoke<void>("add_plugin_marketplace", { agent, source }),
  /** Remove a marketplace from a CLI (local only). */
  removePluginMarketplace: (agent: AgentKind, name: string): Promise<void> =>
    invoke<void>("remove_plugin_marketplace", { agent, name }),
  /** Refresh a CLI's marketplace snapshots (local only). */
  updatePluginMarketplaces: (agent: AgentKind): Promise<void> => invoke<void>("update_plugin_marketplaces", { agent }),
  /** Antigravity: import the plugins installed in Claude Code (`agy plugin import claude`; local only). */
  importClaudePluginsIntoAntigravity: (): Promise<string> => invoke<string>("import_claude_plugins_into_antigravity"),
  /** Native folder picker; resolves to null when cancelled. */
  pickDirectory: async (defaultPath?: string): Promise<string | null> => {
    const picked = await openDialog({ directory: true, multiple: false, ...(defaultPath ? { defaultPath } : {}) });
    return typeof picked === "string" ? picked : null;
  },
} as const;

export const events = {
  /** Subscribe to every normalized agent event. Returns the unsubscribe function. */
  /** This device's agent events and those of the connected devices (their chats are then routed to them). */
  onAgentEvent: async (handler: (payload: AgentEventEnvelope) => void): Promise<UnlistenFn> => {
    let disposed = false;
    const remoteChains = new Map<string, Promise<void>>();
    const enqueueRemote = (threadId: string, step: () => Promise<void> | void) => {
      const prev = remoteChains.get(threadId);
      const next = (prev ? prev.then(step, step) : Promise.resolve().then(step)).finally(() => {
        if (remoteChains.get(threadId) === next) remoteChains.delete(threadId);
      });
      remoteChains.set(threadId, next);
    };

    const local = await listen<AgentEventEnvelope>(AGENT_EVENT_CHANNEL, (e) => {
      if (!disposed) handler(e.payload);
    });
    let remote: UnlistenFn;
    try {
      remote = await listen<RemoteEventPayload>(REMOTE_EVENT_CHANNEL, (e) => {
        if (disposed) return;
        const { device, channel, payload } = e.payload;
        if (channel !== AGENT_EVENT_CHANNEL || !isAgentEnvelope(payload)) return;
        rememberThread(device, payload.threadId);
        const { event } = payload;
        const hasChain = remoteChains.has(payload.threadId);
        // A message with files typed on that device: fetch local copies while preserving per-thread event order.
        if (event.kind === "UserMessage" && Array.isArray(event.attachments) && event.attachments.length > 0) {
          enqueueRemote(payload.threadId, async () => {
            const attachments = await fromDevice(payload.threadId, event.attachments).catch(() => event.attachments);
            if (!disposed) handler({ ...payload, event: { ...event, attachments } });
          });
          return;
        }
        if (hasChain) {
          enqueueRemote(payload.threadId, () => {
            if (!disposed) handler(payload);
          });
          return;
        }
        handler(payload);
      });
    } catch (err) {
      local();
      throw err;
    }
    return () => {
      disposed = true;
      remoteChains.clear();
      local();
      remote();
    };
  },
  /** Paired devices or their connections changed, or a device asks to reload its lists. */
  onRemoteChanged: async (handler: () => void): Promise<UnlistenFn> => {
    const status = await listen(REMOTE_STATUS_CHANNEL, () => handler());
    let resync: UnlistenFn;
    try {
      resync = await listen<RemoteEventPayload>(REMOTE_EVENT_CHANNEL, (e) => {
        if (e.payload.channel === REMOTE_RESYNC) handler();
      });
    } catch (err) {
      status();
      throw err;
    }
    return () => {
      status();
      resync();
    };
  },
  /** A paired host reconnected or its event stream fell behind: resync cached timelines for `device`. */
  onRemoteResync: (handler: (device: string) => void): Promise<UnlistenFn> =>
    listen<RemoteEventPayload>(REMOTE_EVENT_CHANNEL, (e) => {
      if (e.payload.channel === REMOTE_RESYNC) handler(e.payload.device);
    }),
  onMemoryChanged: (handler: () => void): Promise<UnlistenFn> => listen(MEMORY_CHANGED_CHANNEL, () => handler()),
  onQuotasChanged: (handler: () => void): Promise<UnlistenFn> => listen(QUOTAS_CHANGED_CHANNEL, () => handler()),
  /** Same on a paired computer: its quotas or its usage changed. */
  onDeviceQuotasChanged: (handler: (device: string) => void): Promise<UnlistenFn> =>
    listen<RemoteEventPayload>(REMOTE_EVENT_CHANNEL, ({ payload: { device, channel } }) => {
      if (channel === QUOTAS_CHANGED_CHANNEL || channel === "usage://changed") handler(device);
    }),
  /** Usage imported from the Claude Code / Codex logs. */
  onUsageChanged: (handler: () => void): Promise<UnlistenFn> => listen("usage://changed", () => handler()),
  /** A newer version of Neuron was found (once per version, automatic check). */
  onUpdateAvailable: (handler: (info: UpdateInfo) => void): Promise<UnlistenFn> =>
    listen<UpdateInfo>("update://available", (e) => handler(e.payload)),
  /** A newer version of an agent CLI was found (once per agent and version, automatic check). */
  onCliUpdateAvailable: (handler: (info: CliUpdateInfo) => void): Promise<UnlistenFn> =>
    listen<CliUpdateInfo>("cli-updates://available", (e) => handler(e.payload)),
  /** Download of the update installer (Windows). */
  onUpdateProgress: (handler: (progress: UpdateProgress) => void): Promise<UnlistenFn> =>
    listen<UpdateProgress>("update://progress", (e) => handler(e.payload)),
  onNotificationClicked: (handler: (threadId: string | null) => void): Promise<UnlistenFn> =>
    listen<string | null>(NOTIFICATION_CLICKED_CHANNEL, (e) => handler(e.payload)),
  /** The quick prompt asks for the « Nouveau chat » screen (payload = project id or null). */
  onNewChatRequested: (handler: (projectId: string | null) => void): Promise<UnlistenFn> =>
    listen<string | null>("quick://new-chat", (e) => handler(e.payload)),
  /** Native OS file drag & drop over the current webview (`paths` is populated on `enter` and `drop`). */
  onFileDrop: (handler: (e: FileDropEvent) => void): Promise<UnlistenFn> => {
    if (!isTauri()) return Promise.resolve(() => undefined);
    return getCurrentWebview().onDragDropEvent(({ payload }) => {
      switch (payload.type) {
        case "enter":
        case "drop":
          handler({ kind: payload.type, paths: payload.paths });
          break;
        case "over":
        case "leave":
          handler({ kind: payload.type, paths: [] });
          break;
      }
    });
  },
} as const;

export type FileDropEvent = {
  kind: "enter" | "over" | "leave" | "drop";
  paths: string[];
};

/** Other devices: this one's access settings, pairing, paired devices. */
export const remote = {
  status: () => invoke<RemoteStatus>("remote_status"),
  /** Allow (or not) other devices to pair with and control this one. */
  setEnabled: (enabled: boolean) => invoke<RemoteStatus>("remote_set_enabled", { enabled }),
  setDeviceName: (name: string) => invoke<RemoteStatus>("remote_set_device_name", { name }),
  /** Reach / be reached by paired devices outside the local network (public relays; pairing there = invitation). */
  setInternet: (enabled: boolean) => invoke<RemoteStatus>("remote_set_internet", { enabled }),
  /** Opens a pairing window here: the 6-digit code to type on the other device (2 min, 3 attempts). */
  startPairing: (level: AccessLevel | null = null) => invoke<PairingCode>("remote_start_pairing", { level }),
  cancelPairing: () => invoke<void>("remote_cancel_pairing"),
  /** Neuron instances accepting connections on the local network. */
  nearby: () => invoke<NearbyDevice[]>("remote_nearby"),
  /** Stop the local-network discovery scanner when leaving the Devices screen. */
  stopScanning: () => invoke<void>("remote_stop_scanning"),
  /** Pairs with a nearby device showing `code`; resolves to its name. */
  pair: (nodeId: string, code: string) => invoke<string>("remote_pair", { nodeId, code }),
  /** Pairs with a device anywhere from its invitation (`neuron-pair:<id>:<code>`); needs internet mode here. */
  pairInvite: (invite: string) => invoke<string>("remote_pair_invite", { invite }),
  devices: () => invoke<RemoteDevices>("remote_devices"),
  setLevel: (nodeId: string, level: AccessLevel) => invoke<void>("remote_set_level", { nodeId, level }),
  /** Enable or disable remote workspace tool execution (files + optional shell opt-in) for paired Full peers. */
  setTools: (enabled: boolean, scope: WorkspaceScope, allowShell: boolean | null = null) =>
    invoke<RemoteStatus>("remote_set_tools", { enabled, scope, allowShell }),
  /** Active per-chat workspace grants issued by this device to paired AI hosts. */
  listGrants: () => invoke<WorkspaceGrant[]>("remote_list_grants"),
  /** Issue a scoped grant letting a paired AI host execute workspace tools in `rootCwd` on this device. */
  createGrant: (
    peerNodeId: string,
    rootCwd: string,
    scope: WorkspaceScope | null = null,
    readOnly: boolean | null = null,
  ) => invoke<WorkspaceGrant>("remote_create_grant", { peerNodeId, rootCwd, scope, readOnly }),
  /** Bind a workspace grant to the remote thread id once created on the AI host. */
  bindGrantThread: (grantId: string, threadId: string) =>
    invoke<void>("remote_bind_grant_thread", { grantId, threadId }),
  /** Revoke an active workspace grant immediately. */
  revokeGrant: (grantId: string) => invoke<void>("remote_revoke_grant", { grantId }),
  /** Revoke every local workspace grant bound to a deleted remote thread. */
  revokeGrantsForThread: (threadId: string) => invoke<void>("remote_revoke_grants_for_thread", { threadId }),
  /** Capabilities advertised by a connected paired host (null when the host is an older version). */
  hostCapabilities: (device: string) => invoke<RemoteCapabilities | null>("remote_host_capabilities", { device }),
  /** A device that controls this one loses access right away. */
  revoke: (nodeId: string) => invoke<void>("remote_revoke", { nodeId }),
  /** Stop controlling a device. */
  forget: (nodeId: string) => invoke<void>("remote_forget", { nodeId }),
  /**
   * Events a host sends this device: `summary` drops the token stream of every chat except `focus` (the phone's
   * open chat). Hosts older than 0.2.12 refuse it and keep sending everything.
   */
  subscribeEvents: (device: string, mode: "all" | "summary", focus: string[]) =>
    invoke<void>("remote_call", { device, method: "subscribe_events", args: { mode, focus } }),
  /** Phone app: reconnect the paired hosts now (back on screen). */
  reconnect: () => invoke<void>("reconnect"),
} as const;

/** Label of the webview this code runs in: "main" (the app) or "quick" (global quick prompt). */
export const windowLabel = (): string => (isTauri() ? getCurrentWindow().label : "main");

/** Quick prompt window (global shortcut, see `desktop.rs`). */
export const quickWindow = {
  hide: (): Promise<void> => getCurrentWindow().hide(),
  /** Each time the global shortcut shows the window. */
  onOpened: (handler: () => void): Promise<UnlistenFn> => listen("quick://opened", () => handler()),
  /** Show Neuron's main window on a chat. */
  showThread: (threadId: string): Promise<void> => invoke<void>("show_thread", { threadId }),
  /** Show Neuron's main window on the « Nouveau chat » screen (in a project or not). */
  showNewChat: (projectId: string | null): Promise<void> => invoke<void>("show_new_chat", { projectId }),
};

/** Custom title bar: the native one is hidden (`decorations: false`). */
export const appWindow = {
  minimize: (): Promise<void> => getCurrentWindow().minimize(),
  toggleMaximize: (): Promise<void> => getCurrentWindow().toggleMaximize(),
  close: (): Promise<void> => getCurrentWindow().close(),
  isMaximized: (): Promise<boolean> => getCurrentWindow().isMaximized(),
  /** Fires on every resize (maximize / restore included). */
  onResized: (handler: () => void): Promise<UnlistenFn> => getCurrentWindow().onResized(() => handler()),
  onFocusChanged: (handler: (focused: boolean) => void): Promise<UnlistenFn> =>
    getCurrentWindow().onFocusChanged((e) => handler(e.payload)),
  /** Just hidden in the tray or brought back (`desktop.rs`): see `isShown`. */
  onVisibilityChanged: (handler: () => void): Promise<UnlistenFn> =>
    listen("window://visibility", () => handler()),
  /** Neither hidden in the tray nor minimized. */
  isShown: async (): Promise<boolean> => {
    const [visible, minimized] = await Promise.all([getCurrentWindow().isVisible(), getCurrentWindow().isMinimized()]);
    return visible && !minimized;
  },
};

/** New versions of Neuron (GitHub releases). */
export const updates = {
  /** Last known answer, no network. */
  status: () => invoke<UpdateInfo | null>("update_status"),
  check: () => invoke<UpdateInfo>("update_check"),
  /** Windows: downloads, starts the silent installer and quits (Neuron restarts). Linux: installs or opens a terminal. */
  install: () => invoke<void>("update_install"),
  /** Result of a silent Windows update launched just before this startup (consumed once). */
  takeResult: () => invoke<UpdateResult | null>("take_update_result"),
  /** Phone app: latest GitHub release and its Android APK. */
  checkUpdate: () => invoke<MobileUpdateInfo>("check_update"),
  /** Phone app: downloads the APK and hands it to Android (`needsPermission`: nothing downloaded, ask first). */
  installMobile: (apkUrl: string) => invoke<MobileInstallOutcome>("install_update", { apkUrl }),
  /** Phone app: whether Android lets Neuron install its updates ("Install unknown apps"). */
  canInstallMobile: () => invoke<boolean>("can_install_updates"),
  /** Phone app: opens Android's "Install unknown apps" switch for Neuron. */
  openInstallSettings: () => invoke<void>("open_install_settings"),
  onMobileProgress: (handler: (progress: MobileUpdateProgress) => void): Promise<UnlistenFn> =>
    listen<MobileUpdateProgress>("mobile-update://progress", (e) => handler(e.payload)),
} as const;

/** Webview engine, its known bugs, and the previous run's crash (see src-tauri/src/webkit.rs, diagnostics.rs). */
export const diagnostics = {
  webview: () => invoke<WebviewInfo>("webview_info"),
  /** The previous run did not quit normally (consumed once). */
  takeCrash: () => invoke<CrashReport | null>("take_crash_marker"),
  /**
   * Clipboard read by the backend (WebKitGTK versions where the page's own paste crashes). `primary`: middle-click
   * selection; `attachments`: also copied files and images, otherwise text only.
   */
  clipboardPaste: (primary: boolean, attachments: boolean) =>
    invoke<ClipboardContent>("clipboard_paste", { primary, attachments }),
} as const;

/** `threadId` of the « update available » notification: its click opens Paramètres → Mises à jour. */
export const UPDATE_NOTIFICATION_TARGET = "neuron:update";
/** `threadId` of the « CLI update available » notification: its click opens Paramètres → Agents & MCP. */
export const CLI_UPDATE_NOTIFICATION_TARGET = "neuron:cli-update";

/** Native desktop notifications (asks the OS permission once). */
export const notify = {
  ensurePermission: async (): Promise<boolean> => {
    if (!isTauri()) return false;
    if (await isPermissionGranted()) return true;
    return (await requestPermission()) === "granted";
  },
  /** Sent by the backend under Neuron's own name and icon (Windows otherwise shows PowerShell's). */
  send: (title: string, body: string, threadId: string | null = null): void => {
    if (!isTauri()) return;
    invoke<void>("send_notification", { title, body, threadId }).catch((err: unknown) =>
      console.warn("notification failed", err),
    );
  },
};

/** URL of a local file (attachment thumbnails) through Tauri's asset protocol, scoped to the attachments folder. */
export function assetUrl(path: string): string {
  return isTauri() ? convertFileSrc(path) : path;
}
