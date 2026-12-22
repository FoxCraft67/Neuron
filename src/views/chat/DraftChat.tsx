import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import { DraftContextPreview } from "@/components/context/DraftContextPreview";
import type { AgentKind } from "@/bindings/AgentKind";
import type { Attachment } from "@/bindings/Attachment";
import type { RemoteHost } from "@/bindings/RemoteHost";
import { AlertTriangle, ArrowRightLeft, FolderGit2, FolderOpen, MessageSquarePlus } from "lucide-react";
import { AgentAccessNotice } from "@/components/chat/AgentAccessNotice";
import { ChatSettingsBar } from "@/components/chat/ChatSettingsBar";
import { DevicePicker } from "@/components/chat/DevicePicker";
import { Button } from "@/components/ui/button";
import { DeviceBadge } from "@/components/ui/DeviceBadge";
import { Tooltip, TooltipContent, TooltipTrigger } from "@/components/ui/tooltip";
import { startChatWithDevices, validateCrossDevice } from "@/lib/crossDevice";
import { deviceOfProject } from "@/lib/deviceRouting";
import { IS_PHONE_APP } from "@/lib/platform";
import { ipc, ipcErrorMessage } from "@/lib/ipc";
import { readChatDefaults, saveChatDefaults } from "@/lib/chatDefaults";
import { sanitizeEffort } from "@/lib/modelEffort";
import type { ChatSettings } from "@/lib/models";
import { useDashboard } from "@/stores/dashboard";
import { useFreshCapabilities } from "@/hooks/useFreshCapabilities";
import { useDevices } from "@/stores/devices";
import { useLive } from "@/stores/live";
import { findModel, useDeviceProviders, useModels } from "@/stores/models";
import { useNav } from "@/stores/nav";
import { toast } from "@/stores/toast";
import { useUi } from "@/stores/ui";
import { Composer } from "./Composer";
import { t } from "@/i18n";

const EMPTY_HOSTS: readonly RemoteHost[] = [];

function folderName(path: string): string {
  return path.split(/[\\/]/).filter(Boolean).pop() ?? path;
}

/** Empty chat: pick model / reasoning / permissions, type, and the chat is created on send. */
export function DraftChat({
  projectId,
  agent,
  device,
}: {
  projectId: string | null;
  agent?: AgentKind;
  /** Paired computer preselected for a chat outside any project. */
  device?: string;
}) {
  const view = useUi((s) => s.view);
  const project = useNav((s) => (projectId ? s.projects.find((p) => p.id === projectId) : undefined));
  const projectDevice = deviceOfProject(projectId);
  const hosts = useDevices((s) => s.devices?.hosts) ?? EMPTY_HOSTS;
  const capabilities = useDevices((s) => s.capabilities);
  const [pickedWorkspaceDevice, setPickedWorkspaceDevice] = useState<string | null>(device ?? null);
  // The phone runs nothing itself: without a choice, a chat outside a project goes to a connected computer.
  const phoneHost = IS_PHONE_APP ? (hosts.find((h) => h.connected) ?? hosts[0])?.nodeId ?? null : null;
  const [pickedAiDevice, setPickedAiDevice] = useState<string | null | undefined>(undefined);
  const [splitDevices, setSplitDevices] = useState(false);
  const workspaceDevice = projectId ? projectDevice : (pickedWorkspaceDevice ?? phoneHost);
  // By default AI runs on the same device as the workspace; split mode lets the user pick a separate AI host.
  const aiDevice = splitDevices && pickedAiDevice !== undefined ? pickedAiDevice : workspaceDevice;
  const isCrossDevice = aiDevice !== workspaceDevice;
  const canSplitDevices = hosts.length > 0 && (!IS_PHONE_APP || hosts.length > 1);

  // Reset manual AI override when switching projects.
  useEffect(() => {
    setPickedAiDevice(undefined);
    setSplitDevices(false);
  }, [projectId]);

  const deviceNameOf = useCallback(
    (id: string | null) =>
      id ? (hosts.find((h) => h.nodeId === id)?.name ?? t("shell.unknownDevice")) : t("chat.thisPc"),
    [hosts],
  );
  const [settings, setSettings] = useState<ChatSettings>(() => {
    const defaults = readChatDefaults();
    if (!agent || defaults.agent === agent) return defaults;
    return { ...defaults, agent, model: null, effort: null };
  });
  const [cwd, setCwd] = useState<string>("");
  const manualCwdRef = useRef(false);

  // Sync the draft's agent when started with an explicit agent (e.g. from Ctrl+K) while DraftChat is already mounted.
  useEffect(() => {
    if (view.kind !== "draft" || !view.agent) return;
    const target = view.agent;
    setSettings((cur) => (cur.agent === target ? cur : { ...cur, agent: target, model: null, effort: null }));
  }, [view]);

  // Keep the chosen model & effort valid once the AI device's catalog is loaded (and when switching device).
  const deviceProviders = useDeviceProviders(aiDevice);
  const providersLoaded = useModels((s) => (aiDevice ? Boolean(s.remoteLoaded[aiDevice]) : s.loaded));
  const lastCheckedDeviceRef = useRef<string | null | undefined>(undefined);
  useEffect(() => {
    if (lastCheckedDeviceRef.current === aiDevice) return;
    if (!providersLoaded || deviceProviders.length === 0) return;
    lastCheckedDeviceRef.current = aiDevice;
    let sanitizedLocal: ChatSettings | null = null;
    setSettings((cur) => {
      if (cur.model !== null && !findModel(deviceProviders, cur.agent, cur.model)) {
        return { ...cur, model: null, effort: null };
      }
      const nextEffort = sanitizeEffort(deviceProviders, cur.agent, cur.model, cur.effort);
      if (nextEffort !== cur.effort) {
        const next = { ...cur, effort: nextEffort };
        if (aiDevice === null) sanitizedLocal = next;
        return next;
      }
      return cur;
    });
    if (sanitizedLocal) saveChatDefaults(sanitizedLocal);
  }, [aiDevice, deviceProviders, providersLoaded]);

  useEffect(() => {
    if (projectId) return;
    let cancelled = false;
    manualCwdRef.current = false;
    setCwd("");
    ipc
      .defaultCwd(workspaceDevice)
      .then((dir) => {
        if (!cancelled && !manualCwdRef.current) setCwd(dir);
      })
      .catch(() => undefined);
    return () => {
      cancelled = true;
    };
  }, [projectId, workspaceDevice]);

  const onSettings = useCallback((next: ChatSettings) => {
    setSettings(next);
    saveChatDefaults(next);
  }, []);

  const browse = useCallback(async () => {
    try {
      const picked = await ipc.pickDirectory(cwd || undefined);
      if (picked) {
        manualCwdRef.current = true;
        setCwd(picked);
      }
    } catch (err) {
      toast({ tone: "danger", title: t("chat.folderUnavailable"), description: ipcErrorMessage(err) });
    }
  }, [cwd]);

  useFreshCapabilities(workspaceDevice === aiDevice ? null : workspaceDevice);
  const crossCheck = useMemo(
    () => validateCrossDevice(settings.agent, aiDevice, workspaceDevice, capabilities, (id) => deviceNameOf(id)),
    [settings.agent, aiDevice, workspaceDevice, capabilities, deviceNameOf],
  );

  const submit = useCallback(
    async (text: string, attachments: Attachment[]) => {
      if (!crossCheck.ok) {
        toast({
          tone: "danger",
          title: t("chat.startChatFailed"),
          description: crossCheck.reason ?? undefined,
        });
        return false;
      }
      try {
        const wantedPlanBypass = settings.permissionMode === "plan" && Boolean(settings.planAutoApprove);
        const chat = await startChatWithDevices({
          input: {
            agent: settings.agent,
            cwd: projectId || workspaceDevice ? null : cwd || null,
            model: settings.model,
            effort: sanitizeEffort(deviceProviders, settings.agent, settings.model, settings.effort),
            permissionMode: settings.permissionMode,
            planAutoApprove: wantedPlanBypass,
            title: null,
            projectId,
            prompt: text,
            attachments,
          },
          aiDevice,
          workspaceDevice,
          project: project ?? null,
          workspaceCwd: cwd || null,
        });
        useLive.getState().hydrate([chat]);
        if (wantedPlanBypass && chat.planAutoApprove !== true) {
          toast({
            tone: "warn",
            title: t("chat.planBypassUnsupportedTitle"),
            description: t("chat.planBypassUnsupportedDesc"),
          });
        }
        useUi.getState().focusThread(chat.id);
        void useNav.getState().load();
        useDashboard.getState().scheduleRefresh();
        return true;
      } catch (err) {
        toast({ tone: "danger", title: t("chat.startChatFailed"), description: ipcErrorMessage(err) });
        return false;
      }
    },
    [aiDevice, crossCheck.ok, crossCheck.reason, cwd, deviceProviders, project, projectId, settings, workspaceDevice],
  );

  const remoteName = deviceNameOf(workspaceDevice);

  const toggleSplit = useCallback(() => {
    setSplitDevices((prev) => {
      if (prev) {
        setPickedAiDevice(undefined);
        return false;
      }
      setPickedAiDevice(workspaceDevice);
      return true;
    });
  }, [workspaceDevice]);

  const toolbar = useMemo(
    () => (
      <>
        <ChatSettingsBar value={settings} onChange={onSettings} device={aiDevice} />
        {projectId ? (
          <>
            {splitDevices && (
              <DevicePicker labelMode="ai" value={aiDevice} onChange={setPickedAiDevice} />
            )}
            {canSplitDevices && (
              <Button
                type="button"
                variant="ghost"
                size="sm"
                onClick={toggleSplit}
                className="h-7 gap-1 px-2 text-xs font-normal text-muted-foreground hover:text-foreground"
              >
                <ArrowRightLeft className="size-3 shrink-0" aria-hidden />
                <span>{t(splitDevices ? "chat.mergeAiFiles" : "chat.splitAiFiles")}</span>
              </Button>
            )}
          </>
        ) : (
          <>
            {splitDevices ? (
              <>
                <DevicePicker
                  labelMode="ai"
                  value={aiDevice}
                  onChange={(next) => setPickedAiDevice(next)}
                />
                <DevicePicker
                  labelMode="workspace"
                  value={workspaceDevice}
                  onChange={(next) => setPickedWorkspaceDevice(next)}
                />
              </>
            ) : (
              <DevicePicker
                labelMode="run"
                value={workspaceDevice}
                onChange={(next) => {
                  setPickedWorkspaceDevice(next);
                  setPickedAiDevice(undefined);
                }}
              />
            )}
            {canSplitDevices && (
              <Button
                type="button"
                variant="ghost"
                size="sm"
                onClick={toggleSplit}
                className="h-7 gap-1 px-2 text-xs font-normal text-muted-foreground hover:text-foreground"
              >
                <ArrowRightLeft className="size-3 shrink-0" aria-hidden />
                <span>{t(splitDevices ? "chat.mergeAiFiles" : "chat.splitAiFiles")}</span>
              </Button>
            )}
            {workspaceDevice ? (
              <Tooltip>
                <TooltipTrigger asChild>
                  <span
                    tabIndex={0}
                    className="inline-flex h-7 max-w-48 items-center gap-1 rounded-md px-2 text-xs text-muted-foreground outline-none focus-visible:ring-2 focus-visible:ring-ring/50"
                  >
                    <FolderOpen className="size-3.5 shrink-0" aria-hidden />
                    <span className="truncate">{cwd ? folderName(cwd) : t("chat.folderButton")}</span>
                  </span>
                </TooltipTrigger>
                <TooltipContent className="max-w-md flex-col items-start gap-0.5 break-all">
                  <span>{t("chat.remoteDefaultFolder", { device: remoteName })}</span>
                  {cwd && <span className="font-mono opacity-70">{cwd}</span>}
                </TooltipContent>
              </Tooltip>
            ) : (
              <Tooltip>
                <TooltipTrigger asChild>
                  <Button
                    variant="ghost"
                    size="sm"
                    className="h-7 max-w-48 gap-1 px-2 text-xs text-muted-foreground"
                    onClick={() => void browse()}
                  >
                    <FolderOpen className="size-3.5" />
                    <span className="truncate">{cwd ? folderName(cwd) : t("chat.folderButton")}</span>
                  </Button>
                </TooltipTrigger>
                <TooltipContent className="font-mono">{cwd || t("chat.pickWorkDir")}</TooltipContent>
              </Tooltip>
            )}
          </>
        )}
      </>
    ),
    [aiDevice, browse, canSplitDevices, cwd, onSettings, projectId, remoteName, settings, splitDevices, toggleSplit, workspaceDevice],
  );

  return (
    <div className="flex min-h-full flex-col px-4 md:px-6">
      <div className="mx-auto flex w-full max-w-3xl flex-1 flex-col items-center justify-center gap-3 py-12 text-center">
        <div className="flex size-11 items-center justify-center rounded-xl border bg-card animate-in fade-in-0 slide-in-from-bottom-2 fill-mode-backwards duration-300 ease-snappy">
          <MessageSquarePlus className="size-5 text-muted-foreground" />
        </div>
        <h2
          className="text-2xl font-semibold tracking-tight animate-in fade-in-0 slide-in-from-bottom-2 fill-mode-backwards duration-300 ease-snappy"
          style={{ animationDelay: "40ms" }}
        >
          {t("chat.newChat")}
        </h2>
        <p
          className="max-w-md text-sm text-muted-foreground animate-in fade-in-0 slide-in-from-bottom-2 fill-mode-backwards duration-300 ease-snappy"
          style={{ animationDelay: "80ms" }}
        >
          {project ? (
            <span className="inline-flex flex-wrap items-center justify-center gap-1.5">
              <FolderGit2 className="size-4" />
              {t("chat.inProject")} <span className="font-medium text-foreground">{project.name}</span>
              <DeviceBadge device={workspaceDevice} />
            </span>
          ) : (
            t("chat.draftHint")
          )}
        </p>
        {projectId && <DraftContextPreview projectId={projectId} />}
      </div>
      {isCrossDevice && (
        <div className="mx-auto mb-2 flex w-full max-w-3xl items-center gap-2 rounded-lg border bg-card px-3 py-2 text-xs">
          {crossCheck.ok ? (
            <>
              <ArrowRightLeft className="size-3.5 shrink-0 text-muted-foreground" aria-hidden />
              <span className="text-muted-foreground">
                {t("chat.crossDeviceSummary", {
                  ai: deviceNameOf(aiDevice),
                  workspace: deviceNameOf(workspaceDevice),
                })}
              </span>
            </>
          ) : (
            <>
              <AlertTriangle className="size-3.5 shrink-0 text-warn" aria-hidden />
              <span className="text-warn">{crossCheck.reason}</span>
            </>
          )}
        </div>
      )}
      {aiDevice === null && <AgentAccessNotice agent={settings.agent} />}
      <Composer
        threadId={null}
        projectId={projectId}
        slashAgent={settings.agent}
        slashCwd={project ? project.path : cwd || null}
        slashDevice={aiDevice}
        submit={submit}
        toolbar={toolbar}
        placeholder={t(IS_PHONE_APP ? "chat.draftPlaceholderMobile" : "chat.draftPlaceholder")}
        active={false}
        onSent={noop}
        showPill={false}
        onPillClick={noop}
      />
    </div>
  );
}

function noop() {}
