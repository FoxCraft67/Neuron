import { lazy, Suspense, useEffect, useLayoutEffect, useRef, useState } from "react";
import { ChevronLeft, House, MessagesSquare, Monitor, Settings } from "lucide-react";
import { cn } from "cn";
import { ScrollRootContext } from "@/components/shell/ScrollRoot";
import { Button } from "@/components/ui/button";
import { Toaster } from "@/components/ui/sonner";
import { TooltipProvider } from "@/components/ui/tooltip";
import { useAgentEventBridge } from "@/hooks/useAgentEventBridge";
import { useRemoteDevices } from "@/hooks/useRemoteDevices";
import { t } from "@/i18n";
import { events, ipc, isTauri, notify, remote } from "@/lib/ipc";
import { useDevices } from "@/stores/devices";
import { useLive } from "@/stores/live";
import { setNavChatLimit, useNav } from "@/stores/nav";
import { useUi } from "@/stores/ui";
import { ChatsScreen } from "./screens/ChatsScreen";
import { DevicesScreen } from "./screens/DevicesScreen";
import { HomeScreen } from "./screens/HomeScreen";
import { NewChatScreen } from "./screens/NewChatScreen";
import { SettingsScreen } from "./screens/SettingsScreen";
import { useMobileUpdateCheck } from "./mobileUpdate";

const ChatView = lazy(() => import("@/views/chat/ChatView").then((m) => ({ default: m.ChatView })));
const DraftChat = lazy(() => import("@/views/chat/DraftChat").then((m) => ({ default: m.DraftChat })));

type Tab = "home" | "chats" | "devices" | "settings";
const EMPTY: never[] = [];
const CHATS_REFRESH_MS = 20_000;

// Every refresh crosses the network to each computer: the phone keeps the most recent chats only.
setNavChatLimit(150);

/**
 * Chats and projects live in the nav store, loaded here once for the whole app: the tabs and the way back from a chat
 * show them at once instead of reloading. Refreshed in the background (timer, paired computers' changes, a computer
 * that connects, phases of the chats through `useAgentEventBridge`).
 */
function useChatSync(): void {
  const connected = useDevices((s) =>
    (s.devices?.hosts ?? EMPTY)
      .filter((h) => h.connected)
      .map((h) => h.nodeId)
      .join(","),
  );
  useEffect(() => {
    void useNav.getState().load();
  }, [connected]);
  useEffect(() => {
    const load = () => void useNav.getState().load();
    const timer = window.setInterval(load, CHATS_REFRESH_MS);
    let unlisten: (() => void) | null = null;
    let disposed = false;
    void events
      .onRemoteChanged(load)
      .then((fn) => {
        if (disposed) fn();
        else unlisten = fn;
      })
      .catch(() => undefined);
    return () => {
      disposed = true;
      window.clearInterval(timer);
      unlisten?.();
    };
  }, []);
}

/** Each tab finds its list where it was left (the screens share one scroll container). */
function useScrollMemory(root: HTMLElement | null, key: string): void {
  const positions = useRef<Record<string, number>>({});
  const current = useRef(key);
  useLayoutEffect(() => {
    current.current = key;
    if (root && key !== "chat") root.scrollTop = positions.current[key] ?? 0;
  }, [root, key]);
  useEffect(() => {
    if (!root) return;
    const onScroll = () => {
      positions.current[current.current] = root.scrollTop;
    };
    root.addEventListener("scroll", onScroll, { passive: true });
    return () => root.removeEventListener("scroll", onScroll);
  }, [root]);
}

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
        .finally(() => {
          void useDevices.getState().load().catch(() => undefined);
          void useNav.getState().load();
        });
    };
    document.addEventListener("visibilitychange", onVisible);
    return () => document.removeEventListener("visibilitychange", onVisible);
  }, []);
}

/** Android's back button goes back in the webview's history: a chat (or the new chat picker, then the chat it opens)
 *  is one step above the tabs. */
function useBackButton(above: boolean, onBack: () => void): void {
  const back = useRef(onBack);
  back.current = onBack;
  useEffect(() => {
    if (!above) return;
    window.history.pushState({ neuronChat: true }, "");
    const onPop = () => back.current();
    window.addEventListener("popstate", onPop);
    return () => window.removeEventListener("popstate", onPop);
  }, [above]);
}

const TABS: { id: Tab; icon: typeof MessagesSquare; label: () => string }[] = [
  { id: "home", icon: House, label: () => t("mobile.tabHome") },
  { id: "chats", icon: MessagesSquare, label: () => t("mobile.tabChats") },
  { id: "devices", icon: Monitor, label: () => t("mobile.tabDevices") },
  { id: "settings", icon: Settings, label: () => t("mobile.tabSettings") },
];

/** Phone app: chats of the paired computers, their pairing, and this phone's settings. */
export function MobileApp() {
  const [tab, setTab] = useState<Tab>("home");
  const [picking, setPicking] = useState(false);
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
  useChatSync();
  useBackButton(inChat || picking, () => {
    setPicking(false);
    if (useUi.getState().view.kind !== "home") useUi.getState().navigate({ kind: "home" });
  });
  useScrollMemory(scrollRoot, inChat ? "chat" : picking ? "picker" : tab);
  useMobileUpdateCheck();

  // Android 13+: notifications (chat waiting for approval, done, failed) need the user's permission.
  useEffect(() => {
    void notify.ensurePermission().catch(() => undefined);
  }, []);

  if (!isTauri()) {
    return <main className="flex h-full items-center justify-center p-8 text-muted-foreground">{t("shell.notInTauri")}</main>;
  }

  const goBack = () => window.history.back();
  const above = inChat || picking;
  const heading = inChat
    ? view.kind === "draft"
      ? t("mobile.newChat")
      : (title ?? "")
    : picking
      ? t("mobile.pickProject")
      : TABS.find((x) => x.id === tab)?.label();

  return (
    <TooltipProvider delayDuration={300}>
      <div data-surface="app" className="flex h-full min-h-0 flex-col bg-background text-foreground">
        <header className="mobile-top shrink-0 border-b border-border">
          <div className="flex h-12 items-center gap-1 px-2">
            {above && (
              <Button type="button" variant="ghost" size="icon" onClick={goBack} aria-label={t("mobile.back")}>
                <ChevronLeft className="size-5" aria-hidden />
              </Button>
            )}
            <h1 className={cn("min-w-0 truncate text-base font-medium", !above && "px-2")}>{heading}</h1>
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
                {!inChat && picking && <NewChatScreen onPicked={() => setPicking(false)} />}
                {!above && tab === "home" && (
                  <HomeScreen
                    onPair={() => setTab("devices")}
                    onNewChat={() => setPicking(true)}
                    onAllChats={() => setTab("chats")}
                    onDevices={() => setTab("devices")}
                  />
                )}
                {!above && tab === "chats" && <ChatsScreen onNewChat={() => setPicking(true)} />}
                {!above && tab === "devices" && <DevicesScreen />}
                {!above && tab === "settings" && <SettingsScreen />}
              </Suspense>
            </div>
          </main>
        </ScrollRootContext.Provider>

        {/* In a chat the tab bar is gone: keep the composer above Android's navigation bar. */}
        {above && <div data-surface="bar" className="mobile-bottom shrink-0 bg-background" aria-hidden />}

        {!above && (
          <nav className="mobile-bottom shrink-0 border-t border-border">
            <div className="grid h-16 grid-cols-4">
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
