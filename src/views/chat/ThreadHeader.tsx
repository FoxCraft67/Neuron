import { IS_LINUX, IS_PHONE_APP } from "@/lib/platform";
import { type KeyboardEvent, memo, useEffect, useMemo, useRef, useState } from "react";
import { cn } from "cn";
import { useScrollerHeightVar } from "@/hooks/useScrollerHeightVar";
import { ThreadContextSheet } from "@/components/context/ThreadContextSheet";
import { ExtensionsIndicator } from "@/components/extensions/ExtensionsIndicator";
import {
  Archive,
  ArchiveRestore,
  ArrowRight,
  ChevronLeft,
  Folder,
  FolderInput,
  FolderKanban,
  FolderMinus,
  FolderOpen,
  Layers,
  MessageSquare,
  Monitor,
  MoreHorizontal,
  Network,
  Pencil,
  Pin,
  PinOff,
  Square,
  Trash2,
} from "lucide-react";
import type { WorkspaceTarget } from "@/bindings/WorkspaceTarget";
import { ChatLogo } from "@/components/ui/ChatLogo";
import { Badge } from "@/components/ui/badge";
import { Button } from "@/components/ui/button";
import { DeviceBadge } from "@/components/ui/DeviceBadge";
import {
  DropdownMenu,
  DropdownMenuContent,
  DropdownMenuItem,
  DropdownMenuPortal,
  DropdownMenuSeparator,
  DropdownMenuSub,
  DropdownMenuSubContent,
  DropdownMenuSubTrigger,
  DropdownMenuTrigger,
} from "@/components/ui/dropdown-menu";
import { Input } from "@/components/ui/input";
import { LiveTimer } from "@/components/ui/LiveTimer";
import { Skeleton } from "@/components/ui/skeleton";
import { StatusDot } from "@/components/ui/StatusDot";
import { Tabs, TabsList, TabsTrigger } from "@/components/ui/tabs";
import {
  Tooltip,
  TooltipContent,
  TooltipProvider,
  TooltipTrigger,
} from "@/components/ui/tooltip";
import { agentMeta } from "@/lib/agents";
import { RENAME_CHAT_EVENT, moveChatToProject, renameChat, setChatArchived, setChatPinned } from "@/lib/chatActions";
import { runningAgents } from "@/lib/group";
import { deviceOfProject, deviceOfThread } from "@/lib/deviceRouting";
import { HeaderUsage } from "./HeaderUsage";
import { openFolder } from "@/lib/openFolder";
import { describeStatus, statusMeta, TONE_TEXT } from "@/lib/status";
import { useChat } from "@/stores/chat";
import { useChatDeletion } from "@/stores/chatDeletion";
import { useDevices } from "@/stores/devices";
import { useLive } from "@/stores/live";
import { effectiveEffort } from "@/lib/modelEffort";
import { effortLabel } from "@/lib/models";
import { findModel, useDeviceProviders } from "@/stores/models";
import { useNav } from "@/stores/nav";
import { useUi } from "@/stores/ui";
import { t } from "@/i18n";

/** Sticky bar: full-bleed inside the scroll container, content aligned with the timeline. */
const BAR = `sticky top-0 z-20 -mx-4 border-b px-4 md:-mx-6 md:px-6 ${
  // WebKitGTK repaints the blur at every scroll frame; phones also keep an opaque bar behind the status bar.
  IS_LINUX || IS_PHONE_APP ? "bg-background" : "bg-background/75 backdrop-blur-xl"
}`;

function folderName(path: string): string {
  return path.split(/[\\/]/).filter(Boolean).pop() ?? path;
}

export type ChatViewTab = "chat" | "agents";

interface ThreadHeaderProps {
  threadId: string;
  viewTab?: ChatViewTab;
  onViewTabChange?: (tab: ChatViewTab) => void;
  subagentCount?: number;
  runningSubagents?: number;
  /** Back action shown on the phone app where ThreadHeader replaces the shell's separate top bar. */
  onBack?: () => void;
}

/** Thread identity + live status. Subscribes to the live store itself so chat streaming never re-renders it. */
export const ThreadHeader = memo(function ThreadHeader({
  threadId,
  viewTab = "chat",
  onViewTabChange,
  subagentCount = 0,
  runningSubagents = 0,
  onBack,
}: ThreadHeaderProps) {
  const live = useLive((s) => s.threads[threadId]);
  // Its height (`--chat-header-h`): the scrollbar's track beside it carries the same bottom line / tint.
  const headerRef = useScrollerHeightVar("--chat-header-h");
  const ownNodeId = useDevices((s) => s.status?.nodeId ?? null);
  const navProjects = useNav((s) => s.projects);
  const [editing, setEditing] = useState(false);
  const [contextOpen, setContextOpen] = useState(false);
  const [draft, setDraft] = useState("");
  const inputRef = useRef<HTMLInputElement>(null);
  /** Set once the current edit session is committed or cancelled (blur after Enter/Esc must be a no-op). */
  const settledRef = useRef(false);
  const titleRef = useRef(live?.title ?? "");
  titleRef.current = live?.title ?? "";
  const hasLiveRef = useRef(Boolean(live));
  hasLiveRef.current = Boolean(live);

  useEffect(() => {
    setEditing(false);
    setContextOpen(false);
  }, [threadId]);

  useEffect(() => {
    const handler = (e: Event) => {
      if (!hasLiveRef.current) return;
      if ((e as CustomEvent<string>).detail !== threadId) return;
      settledRef.current = false;
      setDraft(titleRef.current);
      setEditing(true);
    };
    window.addEventListener(RENAME_CHAT_EVENT, handler);
    return () => window.removeEventListener(RENAME_CHAT_EVENT, handler);
  }, [threadId]);

  useEffect(() => {
    if (editing && inputRef.current) {
      inputRef.current.focus();
      inputRef.current.select();
    }
  }, [editing]);

  if (!live) {
    if (IS_PHONE_APP) {
      return (
        <header ref={headerRef} data-surface="bar" className={cn(BAR, "mobile-top px-2")} aria-busy="true">
          <div className="flex min-h-12 items-center gap-2 py-1.5">
            {onBack && (
              <Button type="button" variant="ghost" size="icon-sm" className="size-8 shrink-0" onClick={onBack} aria-label={t("mobile.back")}>
                <ChevronLeft className="size-5" aria-hidden />
              </Button>
            )}
            <Skeleton className="size-7 shrink-0 rounded-md" />
            <div className="flex min-w-0 flex-1 flex-col gap-1">
              <Skeleton className="h-3.5 w-40 max-w-full" />
              <Skeleton className="h-3 w-28 max-w-full" />
            </div>
          </div>
        </header>
      );
    }
    return (
      <header ref={headerRef} data-surface="bar" className={BAR} aria-busy="true">
        <div className="mx-auto flex w-full max-w-3xl lg:max-w-5xl 2xl:max-w-6xl flex-col gap-2 py-2.5 sm:flex-row sm:items-center sm:gap-3 sm:py-3">
          <div className="flex min-w-0 flex-1 items-center gap-3 sm:min-w-48">
            <Skeleton className="size-9 shrink-0 rounded-lg" />
            <div className="flex min-w-0 flex-1 flex-col gap-1.5">
              <Skeleton className="h-4 w-48 max-w-full" />
              <Skeleton className="h-3 w-64 max-w-full" />
            </div>
          </div>
          <div className="flex shrink-0 items-center justify-end sm:justify-start">
            <Skeleton className="h-6 w-28 rounded-full" />
          </div>
        </div>
      </header>
    );
  }

  const displayTitle = live.title;
  const currentStatus = statusMeta(live.status);
  const currentAgent = agentMeta(live.agent);
  const device = deviceOfThread(threadId);
  const group = live.group;
  const working = runningAgents(group);
  const statusText =
    working && live.status !== "awaiting_approval"
      ? t("chat.groupWorking", { n: working })
      : describeStatus(live.status, live.detail);
  const workspace = live.workspace;
  const localFolderPath =
    workspace !== null
      ? workspace.deviceId === ownNodeId
        ? workspace.cwd
        : null
      : !device
        ? live.cwd
        : null;
  const linkedProjectId =
    live.projectId ??
    (workspace?.projectId && navProjects.some((p) => p.id === workspace.projectId) ? workspace.projectId : null);

  const startEdit = () => {
    settledRef.current = false;
    setDraft(displayTitle);
    setEditing(true);
  };

  const commit = async () => {
    if (settledRef.current) return;
    settledRef.current = true;
    const trimmed = draft.trim();
    setEditing(false);
    if (!trimmed || trimmed === displayTitle) return;
    await renameChat(threadId, trimmed);
  };

  const onInputKeyDown = (e: KeyboardEvent<HTMLInputElement>) => {
    if (e.key === "Enter") {
      e.preventDefault();
      void commit();
    } else if (e.key === "Escape") {
      e.preventDefault();
      settledRef.current = true;
      setEditing(false);
    }
  };

  const actionsMenu = (
    <DropdownMenu>
      <DropdownMenuTrigger asChild>
        <Button
          variant="ghost"
          size="icon-sm"
          className={cn("text-muted-foreground", IS_PHONE_APP && "size-8")}
          aria-label={t("chat.chatActions")}
        >
          <MoreHorizontal className={IS_PHONE_APP ? "size-4" : undefined} />
        </Button>
      </DropdownMenuTrigger>
      {/* No focus back to the trigger on close: it would blur the rename field right away (= commit). */}
      <DropdownMenuContent align="end" className="w-52" onCloseAutoFocus={(e) => e.preventDefault()}>
        <DropdownMenuItem onClick={startEdit}>
          <Pencil />
          {t("chat.rename")}
        </DropdownMenuItem>
        <DropdownMenuItem onClick={() => void setChatPinned(threadId, live.pinnedAt === null)}>
          {live.pinnedAt !== null ? <PinOff /> : <Pin />}
          {t(live.pinnedAt !== null ? "chat.unpin" : "chat.pin")}
        </DropdownMenuItem>
        <DropdownMenuItem onClick={() => void setChatArchived(threadId, live.archivedAt === null)}>
          {live.archivedAt !== null ? <ArchiveRestore /> : <Archive />}
          {t(live.archivedAt !== null ? "chat.unarchive" : "chat.archive")}
        </DropdownMenuItem>
        {workspace === null && (
          <ThreadMoveSubmenu
            threadId={threadId}
            currentProjectId={live.projectId}
            device={device ?? deviceOfProject(live.projectId)}
          />
        )}
        {IS_PHONE_APP && live.hasContext && (
          <DropdownMenuItem onSelect={() => setContextOpen(true)}>
            <Layers />
            {t("project.ctxTitle")}
          </DropdownMenuItem>
        )}
        {!IS_PHONE_APP && localFolderPath && (
          <DropdownMenuItem onClick={() => void openFolder(localFolderPath)}>
            <FolderOpen />
            {t("common.openFolder")}
          </DropdownMenuItem>
        )}
        {!IS_PHONE_APP && linkedProjectId && (
          <DropdownMenuItem onClick={() => useUi.getState().openProject(linkedProjectId)}>
            <FolderKanban />
            {t("chat.openProject")}
          </DropdownMenuItem>
        )}
        <DropdownMenuSeparator />
        <DropdownMenuItem variant="destructive" onClick={() => useChatDeletion.getState().request(threadId)}>
          <Trash2 />
          {t("chat.deleteChat")}
        </DropdownMenuItem>
      </DropdownMenuContent>
    </DropdownMenu>
  );

  if (IS_PHONE_APP) {
    return (
      <>
        <header ref={headerRef} data-surface="bar" className={cn(BAR, "mobile-top px-1.5")}>
          <div className="flex min-h-12 items-center gap-1 py-1.5">
            {onBack && (
              <Button
                type="button"
                variant="ghost"
                size="icon-sm"
                onClick={onBack}
                aria-label={t("mobile.back")}
                className="size-7 shrink-0 text-foreground"
              >
                <ChevronLeft className="size-5" aria-hidden />
              </Button>
            )}

            <div className="relative mr-0.5 flex h-6.5 min-w-6.5 shrink-0 items-center justify-center rounded-md border bg-card px-1">
              <ChatLogo agent={live.agent} group={group} size={14} />
              {currentStatus.active && working ? (
                <StatusDot status={live.status} count={working} className="absolute -top-1.5 -right-1.5 ring-2 ring-background" />
              ) : currentStatus.active && (
                <span className="absolute -right-0.5 -top-0.5 flex size-2 animate-in fade-in-0 zoom-in-50 duration-200" aria-hidden>
                  <span className="absolute inset-0 animate-ping rounded-full bg-live/70" />
                  <span className="relative size-2 rounded-full bg-live ring-2 ring-background" />
                </span>
              )}
              {live.status === "error" && (
                <span className="absolute -right-0.5 -top-0.5 size-2 rounded-full bg-destructive ring-2 ring-background" aria-hidden />
              )}
            </div>

            <div className="flex min-w-0 flex-1 flex-col">
              {editing ? (
                <Input
                  ref={inputRef}
                  type="text"
                  value={draft}
                  onChange={(e) => setDraft(e.target.value)}
                  onKeyDown={onInputKeyDown}
                  onBlur={() => void commit()}
                  aria-label={t("chat.chatName")}
                  className="h-7 rounded-md bg-transparent px-1.5 text-sm font-semibold dark:bg-transparent"
                />
              ) : (
                <h1 className="truncate text-sm font-semibold leading-tight text-foreground">
                  {displayTitle || t("common.untitledChat")}
                </h1>
              )}
              <MobileHeaderSubline
                cwd={workspace ? workspace.cwd : live.cwd}
                device={device}
                workspace={workspace}
                active={currentStatus.active}
                runStartedAt={live.runStartedAt}
                backgroundTasks={live.backgroundTasks}
                isError={live.status === "error"}
                statusText={statusText}
              />
            </div>

            <div className="flex shrink-0 items-center gap-0.5">
              {subagentCount > 0 && onViewTabChange && (
                <Button
                  type="button"
                  variant="ghost"
                  size="icon-sm"
                  aria-pressed={viewTab === "agents"}
                  aria-label={viewTab === "agents" ? t("chat.tabConversation") : `${t("chat.tabAgents")} (${subagentCount})`}
                  onClick={() => onViewTabChange(viewTab === "agents" ? "chat" : "agents")}
                  className={cn(
                    "relative size-8",
                    viewTab === "agents" ? "bg-accent text-foreground" : "text-muted-foreground",
                  )}
                >
                  <Network className="size-4" aria-hidden />
                  {runningSubagents > 0 ? (
                    <span className="absolute top-1.5 right-1.5 size-1.5 rounded-full bg-live" aria-hidden />
                  ) : (
                    <span className="absolute top-0.5 right-0.5 flex h-3.5 min-w-3.5 items-center justify-center rounded-full bg-muted px-0.5 font-mono text-[9px] leading-none tabular-nums text-foreground">
                      {subagentCount}
                    </span>
                  )}
                </Button>
              )}
              <HeaderUsage agent={live.agent} model={live.model} members={group?.members} tokens={live.tokens} costUsd={live.costUsd} device={device} compact />
              {!group && (
                <ExtensionsIndicator
                  threadId={threadId}
                  agent={live.agent}
                  projectId={linkedProjectId}
                  device={device}
                  compact
                />
              )}
              {actionsMenu}
            </div>
          </div>
        </header>

        {live.hasContext && (
          <ThreadContextSheet threadId={threadId} open={contextOpen} onOpenChange={setContextOpen} />
        )}
      </>
    );
  }

  return (
    <header ref={headerRef} data-surface="bar" className={BAR}>
      <div className="mx-auto flex w-full max-w-3xl lg:max-w-5xl 2xl:max-w-6xl flex-col gap-2 py-2.5 sm:flex-row sm:items-center sm:gap-3 sm:py-3">
        <div className="flex min-w-0 flex-1 items-center gap-3 sm:min-w-48">
          <div className="relative flex h-9 min-w-9 shrink-0 items-center justify-center rounded-lg border bg-card px-1.5 shadow-xs">
            <ChatLogo agent={live.agent} group={group} size={18} />
            {currentStatus.active && working ? (
              <StatusDot status={live.status} count={working} className="absolute -top-1.5 -right-1.5 ring-2 ring-background" />
            ) : currentStatus.active && (
              <span className="absolute -right-0.5 -top-0.5 flex size-2.5 animate-in fade-in-0 zoom-in-50 duration-200" aria-hidden>
                <span className="absolute inset-0 animate-ping rounded-full bg-live/70" />
                <span className="relative size-2.5 rounded-full bg-live ring-2 ring-background" />
              </span>
            )}
          </div>

          <div className="flex min-w-0 flex-1 flex-col">
            {editing ? (
              <Input
                ref={inputRef}
                type="text"
                value={draft}
                onChange={(e) => setDraft(e.target.value)}
                onKeyDown={onInputKeyDown}
                onBlur={() => void commit()}
                aria-label={t("chat.chatName")}
                className="h-7 max-w-[480px] rounded-md bg-transparent px-1.5 text-sm font-semibold md:text-sm dark:bg-transparent"
              />
            ) : (
              <button
                type="button"
                title={t("chat.rename")}
                onClick={startEdit}
                className="group flex min-w-0 max-w-full items-center gap-1.5 rounded-md text-left outline-none focus-visible:ring-3 focus-visible:ring-ring/50"
              >
                <span className="truncate text-sm font-semibold text-foreground">{displayTitle || t("common.untitledChat")}</span>
                <Pencil className="size-3 shrink-0 text-muted-foreground opacity-0 transition-opacity group-hover:opacity-100 group-focus-visible:opacity-100" />
              </button>
            )}
            <HeaderMeta
              agentLabel={currentAgent.label}
              participants={group ? group.members.map((m) => m.handle).join(" · ") : null}
              agent={live.agent}
              model={live.model}
              effort={live.effort}
              cwd={workspace ? workspace.cwd : live.cwd}
              device={device}
              workspace={workspace}
              canOpenLocalFolder={Boolean(localFolderPath)}
            />
          </div>
          {/* Conversation / Agents: two icons on the title's line (labels in the tooltips), the header keeps its
              height whether the chat has sub-agents or not. */}
          {subagentCount > 0 && onViewTabChange && (
            <Tabs
              value={viewTab}
              onValueChange={(v) => {
                if (v === "chat" || v === "agents") onViewTabChange(v);
              }}
              className="shrink-0"
            >
              <TabsList className="group-data-horizontal/tabs:h-7 p-0.5">
                <TabsTrigger
                  value="chat"
                  className="size-6 px-0"
                  aria-label={t("chat.tabConversation")}
                  title={t("chat.tabConversation")}
                >
                  <MessageSquare className="size-3.5" aria-hidden />
                </TabsTrigger>
                <TabsTrigger
                  value="agents"
                  className="relative size-6 px-0"
                  aria-label={`${t("chat.tabAgents")} (${subagentCount})`}
                  title={`${t("chat.tabAgents")} (${subagentCount})`}
                >
                  <Network className="size-3.5" aria-hidden />
                  {runningSubagents > 0 && (
                    <span className="absolute top-0.5 right-0.5 size-1.5 rounded-full bg-live" aria-hidden />
                  )}
                </TabsTrigger>
              </TabsList>
            </Tabs>
          )}
        </div>

        <div className="flex min-w-0 flex-wrap items-center justify-end gap-1.5">
          {/* Status only while it says something: working, waiting for an approval, failed (not « Terminé »). */}
          {(currentStatus.active || live.status === "error") && (
            <Badge
              variant="outline"
              className={cn("hidden max-w-44 gap-1.5 bg-card sm:inline-flex lg:max-w-60", TONE_TEXT[currentStatus.tone])}
            >
              <StatusDot status={live.status} />
              <span className="truncate">{statusText}</span>
              {currentStatus.active && <LiveTimer startedAt={live.runStartedAt} className="font-sans text-muted-foreground" />}
            </Badge>
          )}
          {!currentStatus.active && live.backgroundTasks > 0 && (
            <Badge
              variant="outline"
              className="inline-flex max-w-60 gap-1.5 border-live/30 bg-card text-live"
            >
              <span className="size-1.5 shrink-0 rounded-full bg-live animate-pulse" aria-hidden />
              <span className="truncate">{t("chat.backgroundTaskCount", { n: live.backgroundTasks })}</span>
            </Badge>
          )}
          <HeaderUsage agent={live.agent} model={live.model} members={group?.members} tokens={live.tokens} costUsd={live.costUsd} device={device} />
          {!group && (
            <ExtensionsIndicator
              threadId={threadId}
              agent={live.agent}
              projectId={linkedProjectId}
              device={device}
            />
          )}
          {currentStatus.active && (
            <Button
              variant="outline"
              size="sm"
              className="animate-in fade-in-0 zoom-in-95 duration-150 active:scale-[0.97]"
              onClick={() => void useChat.getState().stop(threadId)}
            >
              <Square className="fill-current" />
              {t("chat.stop")}
            </Button>
          )}
          {actionsMenu}
        </div>
      </div>
    </header>
  );
});

function ThreadMoveSubmenu({
  threadId,
  currentProjectId,
  device,
}: {
  threadId: string;
  currentProjectId: string | null;
  device: string | null;
}) {
  const projects = useNav((s) => s.projects);
  const sameDeviceProjects = useMemo(
    () => projects.filter((p) => deviceOfProject(p.id) === device),
    [projects, device],
  );

  return (
    <DropdownMenuSub>
      <Tooltip>
        <TooltipTrigger asChild>
          <DropdownMenuSubTrigger>
            <FolderInput />
            <span>{t("chat.moveToProject")}</span>
          </DropdownMenuSubTrigger>
        </TooltipTrigger>
        <TooltipContent side="top" className="max-w-xs">
          {t("chat.moveKeepContext")}
        </TooltipContent>
      </Tooltip>
      <DropdownMenuPortal>
        <DropdownMenuSubContent className="max-h-72 w-52 overflow-y-auto">
          {sameDeviceProjects.map((project) => (
            <DropdownMenuItem
              key={project.id}
              disabled={currentProjectId === project.id}
              onSelect={() => void moveChatToProject(threadId, project.id)}
            >
              <Folder />
              <span className="truncate">{project.name}</span>
            </DropdownMenuItem>
          ))}
          {sameDeviceProjects.length > 0 && <DropdownMenuSeparator />}
          <DropdownMenuItem
            disabled={currentProjectId === null}
            onSelect={() => void moveChatToProject(threadId, null)}
          >
            <FolderMinus />
            <span>{t("chat.noProject")}</span>
          </DropdownMenuItem>
        </DropdownMenuSubContent>
      </DropdownMenuPortal>
    </DropdownMenuSub>
  );
}

/** "Claude Code · Claude Opus 5.5 · Élevé · [PC] · 📁 neuron" */
const HeaderMeta = memo(function HeaderMeta({
  agentLabel,
  participants,
  agent,
  model,
  effort,
  cwd,
  device,
  workspace,
  canOpenLocalFolder,
}: {
  agentLabel: string;
  /** Group chat: its agents, instead of one agent's model. */
  participants: string | null;
  agent: Parameters<typeof findModel>[1];
  model: string | null;
  effort: string | null;
  cwd: string | null;
  device: string | null;
  workspace: WorkspaceTarget | null;
  canOpenLocalFolder: boolean;
}) {
  const providers = useDeviceProviders(device);
  const ownNodeId = useDevices((s) => s.status?.nodeId ?? null);
  const aiHostName = useDevices((s) =>
    device ? (s.devices?.hosts.find((h) => h.nodeId === device)?.name ?? null) : null,
  );
  const aiLabel = device ? (aiHostName ?? t("shell.unknownDevice")) : t("chat.thisPc");
  const modelInfo = findModel(providers, agent, model);
  // Antigravity families: the level is the selected variant's; models without reasoning control show none.
  const level = effectiveEffort(providers, agent, model, effort);
  const parts = [agentLabel, modelInfo?.label ?? model ?? t("chat.defaultModel"), level ? effortLabel(level) : null].filter(
    (p): p is string => Boolean(p),
  );
  const workspaceLabel = workspace
    ? workspace.deviceId === ownNodeId
      ? t("chat.thisPc")
      : workspace.deviceName || t("shell.unknownDevice")
    : null;
  return (
    <div className="flex min-w-0 items-center gap-1.5 text-xs text-muted-foreground max-sm:flex-wrap max-sm:gap-y-1">
      <span className="truncate">{participants ?? parts.join(" · ")}</span>
      {workspace ? (
        <span
          className="inline-flex shrink-0 items-center gap-1 rounded-md border border-border px-1.5 py-0.5 text-xs leading-none text-muted-foreground"
          title={t("chat.crossDeviceSummary", {
            ai: aiLabel,
            workspace: workspaceLabel ?? t("shell.unknownDevice"),
          })}
        >
          <Monitor className="size-3 shrink-0" aria-hidden />
          <span className="max-w-24 truncate">{aiLabel}</span>
          <ArrowRight className="size-3 shrink-0 opacity-60" aria-hidden />
          <span className="max-w-24 truncate text-foreground">{workspaceLabel}</span>
        </span>
      ) : (
        <DeviceBadge device={device} className="max-sm:shrink-0" />
      )}
      {cwd && (
        <TooltipProvider delayDuration={300}>
          <Tooltip>
            <TooltipTrigger asChild>
              {!canOpenLocalFolder ? (
                <span
                  tabIndex={0}
                  className="inline-flex min-w-0 shrink items-center gap-1 rounded-sm outline-none focus-visible:ring-2 focus-visible:ring-ring/50"
                >
                  <span aria-hidden>·</span>
                  <FolderOpen className="size-3 shrink-0" />
                  <span className="truncate font-mono">{folderName(cwd)}</span>
                </span>
              ) : (
                <button
                  type="button"
                  onClick={() => void openFolder(cwd)}
                  aria-label={t("chat.openFolderOf", { path: cwd })}
                  className="inline-flex min-w-0 shrink items-center gap-1 rounded-sm outline-none transition-colors duration-150 hover:text-foreground focus-visible:ring-2 focus-visible:ring-ring/50"
                >
                  <span aria-hidden>·</span>
                  <FolderOpen className="size-3 shrink-0" />
                  <span className="truncate font-mono">{folderName(cwd)}</span>
                </button>
              )}
            </TooltipTrigger>
            <TooltipContent className="max-w-md flex-col items-start gap-0.5 break-all">
              <span className="font-mono">{cwd}</span>
              {canOpenLocalFolder && <span className="block opacity-70">{t("common.openFolder")}</span>}
            </TooltipContent>
          </Tooltip>
        </TooltipProvider>
      )}
    </div>
  );
});

/** Single-line subtitle for the unified phone header: device · folder (+ live timer / error when relevant). */
const MobileHeaderSubline = memo(function MobileHeaderSubline({
  cwd,
  device,
  workspace,
  active,
  runStartedAt,
  backgroundTasks,
  isError,
  statusText,
}: {
  cwd: string | null;
  device: string | null;
  workspace: WorkspaceTarget | null;
  active: boolean;
  runStartedAt: number | null;
  backgroundTasks: number;
  isError: boolean;
  statusText: string;
}) {
  const ownNodeId = useDevices((s) => s.status?.nodeId ?? null);
  const aiHostName = useDevices((s) =>
    device ? (s.devices?.hosts.find((h) => h.nodeId === device)?.name ?? null) : null,
  );
  const aiLabel = device ? (aiHostName ?? t("shell.unknownDevice")) : null;
  const workspaceLabel = workspace
    ? workspace.deviceId === ownNodeId
      ? t("chat.thisPc")
      : workspace.deviceName || t("shell.unknownDevice")
    : null;
  const deviceText = workspace
    ? `${aiLabel ?? t("chat.thisPc")} → ${workspaceLabel ?? t("shell.unknownDevice")}`
    : aiLabel;
  const folder = cwd ? folderName(cwd) : null;

  return (
    <div className="flex min-w-0 items-center gap-1 text-[11px] leading-tight text-muted-foreground">
      {deviceText && <span className="max-w-28 shrink-0 truncate">{deviceText}</span>}
      {folder && (
        <span className="inline-flex min-w-0 items-center gap-0.5">
          {deviceText && <span aria-hidden>·</span>}
          <FolderOpen className="size-2.5 shrink-0" aria-hidden />
          <span className="truncate font-mono">{folder}</span>
        </span>
      )}
      {active && runStartedAt !== null && (
        <span className="inline-flex shrink-0 items-center gap-1 text-live">
          {(deviceText || folder) && <span aria-hidden>·</span>}
          <LiveTimer startedAt={runStartedAt} className="font-sans text-live" />
        </span>
      )}
      {!active && backgroundTasks > 0 && (
        <span
          className="inline-flex shrink-0 items-center gap-1 text-live"
          title={t("chat.backgroundTaskCount", { n: backgroundTasks })}
          aria-label={t("chat.backgroundTaskCount", { n: backgroundTasks })}
        >
          {(deviceText || folder) && <span aria-hidden>·</span>}
          <span className="size-1.5 shrink-0 rounded-full bg-live" aria-hidden />
          <span aria-hidden>{backgroundTasks}</span>
        </span>
      )}
      {isError && (
        <span className="inline-flex min-w-0 shrink items-center gap-1 text-destructive">
          {(deviceText || folder) && <span aria-hidden>·</span>}
          <span className="truncate">{statusText}</span>
        </span>
      )}
    </div>
  );
});
