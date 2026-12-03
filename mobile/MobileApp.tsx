import { lazy, Suspense, useEffect, useState } from "react";
import { ChevronLeft, MessagesSquare, Monitor, Settings } from "lucide-react";
import { cn } from "cn";
import { ScrollRootContext } from "@/components/shell/ScrollRoot";
import { Button } from "@/components/ui/button";
import { Toaster } from "@/components/ui/sonner";
import { TooltipProvider } from "@/components/ui/tooltip";
import { useAgentEventBridge } from "@/hooks/useAgentEventBridge";
import { useRemoteDevices } from "@/hooks/useRemoteDevices";
import { t } from "@/i18n";
import { ipc, isTauri, notify, remote } from "@/lib/ipc";
import { useDevices } from "@/stores/devices";
import { useLive } from "@/stores/live";
import { useUi } from "@/stores/ui";
import { ChatsScreen } from "./screens/ChatsScreen";
import { DevicesScreen } from "./screens/DevicesScreen";
import { SettingsScreen } from "./screens/SettingsScreen";
import { useMobileUpdateCheck } from "./mobileUpdate";

const ChatView = lazy(() => import("@/views/chat/ChatView").then((m) => ({ default: m.ChatView })));
const DraftChat = lazy(() => import("@/views/chat/DraftChat").then((m) => ({ default: m.DraftChat })));

type Tab = "chats" | "devices" | "settings";
const EMPTY: never[] = [];

/** The open chat's summary in the live store (title, agent, device…). */
function useHydrateOpenThread(threadId: string | null): void {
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

/**
 * Only the open chat's text streams to the phone: the hosts drop the other chats' token deltas (statuses, approvals
 * and ends of turn still arrive). Sent again when the open chat or the connected hosts change.
 */
function useEventFocus(threadId: string | null): void {
  const hosts = useDevices((s) => s.devices?.hosts ?? EMPTY);
  const connected = hosts
    .filter((h) => h.connected)
    .map((h) => h.nodeId)
    .join(",");
  useEffect(() => {
    if (!connected) return;
    const focus = threadId ? [threadId] : [];
    for (const device of connected.split(",")) {
      void remote.subscribeEvents(device, "summary", focus).catch(() => undefined);
    }
  }, [connected, threadId]);
}

/** Back on screen: the connections may have dropped while the phone slept. */
function useResume(): void {
  useEffect(() => {
    const onVisible = () => {
      if (document.visibilityState !== "visible") return;
      void remote
        .reconnect()
        .catch(() => undefined)
        .finally(() => void useDevices.getState().load().catch(() => undefined));
    };
    document.addEventListener("visibilitychange", onVisible);
    return () => document.removeEventListener("visibilitychange", onVisible);
  }, []);
}

/** Android's back button goes back in the webview's history: a chat is one step above the tabs. */
function useBackButton(inChat: boolean): void {
  useEffect(() => {
    if (!inChat) return;
    window.history.pushState({ neuronChat: true }, "");
    const onPop = () => useUi.getState().navigate({ kind: "home" });
    window.addEventListener("popstate", onPop);
    return () => window.removeEventListener("popstate", onPop);
  }, [inChat]);
}

const TABS: { id: Tab; icon: typeof MessagesSquare; label: () => string }[] = [
  { id: "chats", icon: MessagesSquare, label: () => t("mobile.tabChats") },
  { id: "devices", icon: Monitor, label: () => t("mobile.tabDevices") },
  { id: "settings", icon: Settings, label: () => t("mobile.tabSettings") },
];

/** Phone app: chats of the paired computers, their pairing, and this phone's settings. */
export function MobileApp() {
  const [tab, setTab] = useState<Tab>("chats");
  const view = useUi((s) => s.view);
  const [scrollRoot, setScrollRoot] = useState<HTMLElement | null>(null);
  const threadId = view.kind === "thread" ? view.id : null;
  const inChat = view.kind === "thread" || view.kind === "draft";
  const title = useLive((s) => (threadId ? s.threads[threadId]?.title : undefined));

  useAgentEventBridge();
  useRemoteDevices();
  useHydrateOpenThread(threadId);
  useEventFocus(threadId);
  useResume();
  useBackButton(inChat);
  useMobileUpdateCheck();

  // Android 13+: notifications (chat waiting for approval, done, failed) need the user's permission.
  useEffect(() => {
    void notify.ensurePermission().catch(() => undefined);
  }, []);

  if (!isTauri()) {
    return <main className="flex h-full items-center justify-center p-8 text-muted-foreground">{t("shell.notInTauri")}</main>;
  }

  const goBack = () => window.history.back();
  const heading = inChat ? (view.kind === "draft" ? t("mobile.newChat") : (title ?? "")) : TABS.find((x) => x.id === tab)?.label();

  return (
    <TooltipProvider delayDuration={300}>
      <div className="flex h-full min-h-0 flex-col bg-background text-foreground">
        <header className="mobile-top shrink-0 border-b border-border">
          <div className="flex h-12 items-center gap-1 px-2">
            {inChat && (
              <Button type="button" variant="ghost" size="icon" onClick={goBack} aria-label={t("mobile.back")}>
                <ChevronLeft className="size-5" aria-hidden />
              </Button>
            )}
            <h1 className={cn("min-w-0 truncate text-base font-medium", !inChat && "px-2")}>{heading}</h1>
          </div>
        </header>

        <ScrollRootContext.Provider value={scrollRoot}>
          <main ref={setScrollRoot} className="min-h-0 flex-1 overflow-x-hidden overflow-y-auto">
            <div className="flex min-h-full min-w-0 flex-col *:flex-1">
              <Suspense fallback={null}>
                {view.kind === "thread" && <ChatView key={view.id} threadId={view.id} />}
                {view.kind === "draft" && (
                  <DraftChat
                    key={`draft-${view.projectId ?? view.device ?? ""}`}
                    projectId={view.projectId}
                    agent={view.agent}
                    device={view.device}
                  />
                )}
                {!inChat && tab === "chats" && <ChatsScreen onPair={() => setTab("devices")} />}
                {!inChat && tab === "devices" && <DevicesScreen />}
                {!inChat && tab === "settings" && <SettingsScreen />}
              </Suspense>
            </div>
          </main>
        </ScrollRootContext.Provider>

        {/* In a chat the tab bar is gone: keep the composer above Android's navigation bar. */}
        {inChat && <div className="mobile-bottom shrink-0 bg-background" aria-hidden />}

        {!inChat && (
          <nav className="mobile-bottom shrink-0 border-t border-border">
            <div className="grid h-16 grid-cols-3">
              {TABS.map(({ id, icon: Icon, label }) => (
                <button
                  key={id}
                  type="button"
                  onClick={() => setTab(id)}
                  aria-current={tab === id ? "page" : undefined}
                  className={cn(
                    "flex flex-col items-center justify-center gap-1 text-xs",
                    tab === id ? "text-foreground" : "text-muted-foreground",
                  )}
                >
                  <Icon className="size-5" aria-hidden />
                  <span>{label()}</span>
                </button>
              ))}
            </div>
          </nav>
        )}
      </div>
      <Toaster theme="dark" position="top-center" richColors={false} />
    </TooltipProvider>
  );
}
