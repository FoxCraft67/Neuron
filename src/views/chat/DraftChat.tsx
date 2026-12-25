import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import { DraftContextPreview } from "@/components/context/DraftContextPreview";
import type { AgentKind } from "@/bindings/AgentKind";
import type { Attachment } from "@/bindings/Attachment";
import type { GroupMemberInput } from "@/bindings/GroupMemberInput";
import type { RemoteHost } from "@/bindings/RemoteHost";
import { FolderGit2, MessageSquarePlus } from "lucide-react";
import { AgentAccessNotice } from "@/components/chat/AgentAccessNotice";
import { ChatSettingsBar } from "@/components/chat/ChatSettingsBar";
import { DeviceBadge } from "@/components/ui/DeviceBadge";
import { startChatWithDevices, validateCrossDevice } from "@/lib/crossDevice";
import { GROUP_AGENTS, groupHandles } from "@/lib/group";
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
import { DraftLaunchOptions } from "./DraftLaunchOptions";
import { DraftParticipants } from "./DraftParticipants";
import { t } from "@/i18n";

const EMPTY_HOSTS: readonly RemoteHost[] = [];
const NO_GUESTS: GroupMemberInput[] = [];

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
  // The other agents of a group chat (the first one is the draft's own agent): all on the computer that has the files.
  const [addedGuests, setGuests] = useState<GroupMemberInput[]>(NO_GUESTS);
  const sameDevice = aiDevice === workspaceDevice && (aiDevice !== null || !IS_PHONE_APP);
  const hostCaps = aiDevice === null ? undefined : capabilities[aiDevice];
  const canGroup =
    sameDevice && GROUP_AGENTS.includes(settings.agent) && (aiDevice === null || hostCaps?.groupChats === true);
  // Known (not still loading), and too old to start one.
  const groupNeedsUpdate = sameDevice && hostCaps !== undefined && !hostCaps?.groupChats;
  const guests = canGroup ? addedGuests : NO_GUESTS;
  const isGroup = guests.length > 0;
  const members = useMemo<GroupMemberInput[]>(
    () => [{ agent: settings.agent, model: settings.model, effort: settings.effort }, ...guests],
    [guests, settings.agent, settings.effort, settings.model],
  );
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
    setGuests((cur) =>
      cur.some((m) => m.model !== null && !findModel(deviceProviders, m.agent, m.model))
        ? cur.map((m) => (findModel(deviceProviders, m.agent, m.model) ? m : { ...m, model: null, effort: null }))
        : cur,
    );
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
        const chat = isGroup
          ? await ipc.createGroupChat(
              {
                members: members.map((m) => ({ ...m, effort: sanitizeEffort(deviceProviders, m.agent, m.model, m.effort) })),
                // Another computer picks its own default folder.
                cwd: projectId || workspaceDevice ? null : cwd || null,
                projectId,
                permissionMode: settings.permissionMode,
                planAutoApprove: wantedPlanBypass,
                prompt: text,
                attachments,
              },
              aiDevice,
            )
          : await startChatWithDevices({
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
    [aiDevice, crossCheck.ok, crossCheck.reason, cwd, deviceProviders, isGroup, members, project, projectId, settings, workspaceDevice],
  );

  const onMembers = useCallback(
    ([first, ...rest]: GroupMemberInput[]) => {
      if (first) onSettings({ ...settings, agent: first.agent, model: first.model, effort: first.effort });
      setGuests(rest);
    },
    [onSettings, settings],
  );
  const mentionable = useMemo(() => {
    if (!isGroup) return undefined;
    const handles = groupHandles(members, deviceProviders);
    return members.map((m, i) => ({ handle: handles[i] ?? "", agent: m.agent }));
  }, [deviceProviders, isGroup, members]);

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

  const onWorkspaceDevice = useCallback(
    (next: string | null) => {
      setPickedWorkspaceDevice(next);
      // Not split: the AI follows the files.
      if (!splitDevices) setPickedAiDevice(undefined);
    },
    [splitDevices],
  );

  const toolbar = useMemo(
    () => <ChatSettingsBar value={settings} onChange={onSettings} device={aiDevice} permissionsOnly={isGroup} />,
    [aiDevice, isGroup, onSettings, settings],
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
        {canGroup && <DraftParticipants members={members} onChange={onMembers} device={aiDevice} />}
        {groupNeedsUpdate && (
          <p className="text-xs text-muted-foreground">{t("chat.groupOldHost", { device: deviceNameOf(aiDevice) })}</p>
        )}
        <DraftLaunchOptions
          inProject={projectId !== null}
          aiDevice={aiDevice}
          workspaceDevice={workspaceDevice}
          deviceNameOf={deviceNameOf}
          split={splitDevices}
          canSplit={canSplitDevices}
          onToggleSplit={toggleSplit}
          onAiDevice={setPickedAiDevice}
          onWorkspaceDevice={onWorkspaceDevice}
          cwd={cwd}
          onBrowse={() => void browse()}
          crossError={crossCheck.ok ? null : (crossCheck.reason ?? null)}
        />
      </div>
      {aiDevice === null &&
        [...new Set(members.map((m) => m.agent))].map((a) => <AgentAccessNotice key={a} agent={a} />)}
      <Composer
        threadId={null}
        projectId={projectId}
        slashAgent={settings.agent}
        slashCwd={project ? project.path : cwd || null}
        slashDevice={aiDevice}
        submit={submit}
        toolbar={toolbar}
        participants={mentionable}
        placeholder={t(
          isGroup ? "chat.groupPlaceholder" : IS_PHONE_APP ? "chat.draftPlaceholderMobile" : "chat.draftPlaceholder",
        )}
        active={false}
        onSent={noop}
        showPill={false}
        onPillClick={noop}
      />
    </div>
  );
}

function noop() {}
