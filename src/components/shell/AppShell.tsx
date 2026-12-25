import { whenIdle } from "@/lib/idle";
import { type CSSProperties, Suspense, lazy, useEffect, useLayoutEffect, useMemo, useState } from "react";
import { cn } from "cn";
import { DeleteChatDialog } from "@/components/chat/DeleteChatDialog";
import { NewProjectDialog } from "@/components/projects/NewProjectDialog";
import { RemoveProjectDialog } from "@/components/projects/RemoveProjectDialog";
import { CommandPalette } from "@/components/palette/CommandPalette";
import { ShortcutsDialog } from "@/components/shortcuts/ShortcutsDialog";
import { SidebarInset, SidebarProvider } from "@/components/ui/sidebar";
import { Toaster } from "@/components/ui/sonner";
import { TooltipProvider } from "@/components/ui/tooltip";
import type { RemoteHost } from "@/bindings/RemoteHost";
import { useAgentEventBridge } from "@/hooks/useAgentEventBridge";
import { useHotkey } from "@/hooks/useHotkey";
import { usePauseWhenHidden } from "@/hooks/usePauseWhenHidden";
import { useRemoteDevices } from "@/hooks/useRemoteDevices";
import { useUpdates } from "@/hooks/useUpdates";
import { useCliUpdates } from "@/hooks/useCliUpdates";
import { useStartupDiagnostics } from "@/hooks/useDiagnostics";
import { ipc } from "@/lib/ipc";
import { useDashboard } from "@/stores/dashboard";
import { useDevices } from "@/stores/devices";
import { useLayout } from "@/stores/layout";
import { useLive } from "@/stores/live";
import { getSidebarChatIds, useNav } from "@/stores/nav";
import { useUi } from "@/stores/ui";
import { AppSidebar } from "./AppSidebar";
import { ErrorBoundary } from "./ErrorBoundary";
import { LiveDock } from "./LiveDock";
import { ScrollRootContext } from "./ScrollRoot";
import { SiteHeader } from "./SiteHeader";

// Heavy views (markdown + syntax highlighting, editors) load on demand, then are warmed up when idle so
// opening a chat never waits on the network-free but still non-trivial module evaluation.
const loadChat = () => import("@/views/chat/ChatView");
const loadDraft = () => import("@/views/chat/DraftChat");
const loadProject = () => import("@/views/project/ProjectView");
const loadMemory = () => import("@/views/memory/MemoryView");
const loadExtensions = () => import("@/views/extensions/ExtensionsView");
const loadHome = () => import("@/views/home/MissionControl");
const loadSettings = () => import("@/views/settings/SettingsView");
const ChatView = lazy(() => loadChat().then((m) => ({ default: m.ChatView })));
const DraftChat = lazy(() => loadDraft().then((m) => ({ default: m.DraftChat })));
const ProjectView = lazy(() => loadProject().then((m) => ({ default: m.ProjectView })));
const MemoryView = lazy(() => loadMemory().then((m) => ({ default: m.MemoryView })));
const ExtensionsView = lazy(() => loadExtensions().then((m) => ({ default: m.ExtensionsView })));
const MissionControl = lazy(() => loadHome().then((m) => ({ default: m.MissionControl })));
const SettingsView = lazy(() => loadSettings().then((m) => ({ default: m.SettingsView })));

function usePrefetchViews(): void {
  useEffect(() => {
    const warm = () => {
      for (const load of [loadHome, loadChat, loadDraft, loadProject, loadMemory]) void load().catch(() => undefined);
    };
    // The timeout only bounds how long the warm-up may wait (fallback without requestIdleCallback: WebKitGTK).
    return whenIdle(warm, 2000);
  }, []);
}

const EMPTY_HOSTS: readonly RemoteHost[] = [];

/** Alt+↑ / Alt+↓: previous / next chat in the sidebar display order (pinned first, folders as shown, archived excluded). */
function stepChat(delta: 1 | -1): void {
  const { projects, chats } = useNav.getState();
  const hosts = useDevices.getState().devices?.hosts ?? EMPTY_HOSTS;
  const ids = getSidebarChatIds(projects, chats, hosts);
  if (ids.length === 0) return;
  const view = useUi.getState().view;
  const index = view.kind === "thread" ? ids.indexOf(view.id) : -1;
  const next = index < 0 ? 0 : Math.min(ids.length - 1, Math.max(0, index + delta));
  const target = ids[next];
  if (target && (index < 0 || next !== index)) useUi.getState().focusThread(target);
}

/** Make sure the opened thread's summary is in the live store (title, agent, cwd…). */
function useHydrateOpenThread(): void {
  const threadId = useUi((s) => (s.view.kind === "thread" ? s.view.id : null));
  useEffect(() => {
    if (!threadId) return;
    useLive.getState().markSeen(threadId);
    if (useLive.getState().threads[threadId]) return;
    ipc
      .getThread(threadId)
      .then((summary) => useLive.getState().hydrate([summary]))
      .catch(() => undefined);
  }, [threadId]);
}


/** shadcn "dashboard-01" frame: inset sidebar · header + scrolling view · live dock, plus overlays. */
export function AppShell() {
  const view = useUi((s) => s.view);
  const sidebarWidth = useLayout((s) => s.sidebarWidth);
  const providerStyle = useMemo(
    () =>
      ({
        "--sidebar-width": `${sidebarWidth}px`,
        "--header-height": "calc(var(--spacing) * 12)",
      }) as CSSProperties,
    [sidebarWidth],
  );
  const [scrollRoot, setScrollRoot] = useState<HTMLElement | null>(null);
  useAgentEventBridge();
  useRemoteDevices();
  useUpdates();
  useCliUpdates();
  useStartupDiagnostics();
  usePauseWhenHidden();
  useHydrateOpenThread();
  usePrefetchViews();

  useEffect(() => {
    void useDashboard.getState().load();
  }, []);

  useHotkey("mod+k", () => useUi.getState().togglePalette());
  useHotkey("mod+j", () => useUi.getState().toggleDock());
  useHotkey("mod+n", () => useUi.getState().startChat(null));
  useHotkey("mod+shift+h", () => useUi.getState().navigate({ kind: "home" }));
  useHotkey("mod+shift+m", () => useUi.getState().navigate({ kind: "memory" }));
  useHotkey("mod+,", () => useUi.getState().openSettings());
  useHotkey("mod+/", () => useUi.getState().setShortcutsOpen(!useUi.getState().shortcutsOpen));
  useHotkey("alt+arrowup", () => stepChat(-1), { allowInInputs: true });
  useHotkey("alt+arrowdown", () => stepChat(1), { allowInInputs: true });

  const viewKey =
    view.kind === "thread"
      ? `thread-${view.id}`
      : view.kind === "draft"
        ? `draft-${view.projectId ?? view.device ?? ""}`
        : view.kind === "project"
          ? `project-${view.id}`
          : view.kind;

  // One scroll container is shared by every view: a new view starts at the top (a chat then scrolls itself to
  // its last message), otherwise Accueil opens where the previous chat was scrolled.
  useLayoutEffect(() => {
    if (scrollRoot && view.kind !== "thread") scrollRoot.scrollTop = 0;
  }, [viewKey, scrollRoot, view.kind]);

  return (
    <TooltipProvider delayDuration={300}>
      <SidebarProvider style={providerStyle} className="h-svh min-h-0 overflow-hidden">
        <AppSidebar variant="inset" collapsible="icon" />
        {/* `isolate`: the sticky chat bars' z-index stays inside the main area, so the sidebar's resize rail (which
            reaches over its left edge) stays above them, hover included. */}
        <SidebarInset className="isolate min-w-0 overflow-hidden">
          <SiteHeader />
          <div className="flex min-h-0 flex-1 overflow-hidden">
            <ScrollRootContext.Provider value={scrollRoot}>
              {/* The content's frame: drawn above it (glass theme), so the sticky bars don't cover its edges. */}
              <div data-surface="main-wrap" className="relative flex min-h-0 min-w-0 flex-1 flex-col">
                <div ref={setScrollRoot} data-surface="main" className="min-h-0 flex-1 overflow-x-hidden overflow-y-auto">
                  <div
                    key={viewKey}
                    className={cn(
                      "flex min-h-full min-w-0 flex-col *:flex-1",
                      // Definite height: the project's Context tab fits the window (its other tabs overflow and scroll).
                      view.kind === "project" && "h-full",
                      view.kind === "thread" ? "view-fade" : "view-enter",
                    )}
                  >
                    <ErrorBoundary key={viewKey} compact>
                      <Suspense fallback={null}>
                        {view.kind === "home" && <MissionControl />}
                        {view.kind === "draft" && (
                          <DraftChat
                            key={`draft-${view.projectId ?? view.device ?? ""}`}
                            projectId={view.projectId}
                            agent={view.agent}
                            device={view.device}
                          />
                        )}
                        {view.kind === "thread" && <ChatView key={view.id} threadId={view.id} />}
                        {view.kind === "project" && <ProjectView key={view.id} projectId={view.id} tab={view.tab} />}
                        {view.kind === "memory" && <MemoryView />}
                        {view.kind === "extensions" && <ExtensionsView tab={view.tab} />}
                        {view.kind === "settings" && <SettingsView section={view.section} />}
                      </Suspense>
                    </ErrorBoundary>
                  </div>
                </div>
                <div aria-hidden data-surface="main-frame" className="pointer-events-none absolute inset-0 hidden" />
              </div>
            </ScrollRootContext.Provider>
            <ErrorBoundary compact>
              <LiveDock />
            </ErrorBoundary>
          </div>
        </SidebarInset>
      </SidebarProvider>
      <CommandPalette />
      <ShortcutsDialog />
      <DeleteChatDialog />
      <RemoveProjectDialog />
      <NewProjectDialog />
      <Toaster theme="dark" position="bottom-right" richColors={false} />
    </TooltipProvider>
  );
}
