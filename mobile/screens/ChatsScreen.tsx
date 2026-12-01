import { useCallback, useEffect, useMemo, useState } from "react";
import { MessageSquarePlus } from "lucide-react";
import { cn } from "cn";
import type { ProjectSummary } from "@/bindings/ProjectSummary";
import type { ThreadSummary } from "@/bindings/ThreadSummary";
import { AgentLogo } from "@/components/ui/AgentLogo";
import { Button } from "@/components/ui/button";
import { StatusDot } from "@/components/ui/StatusDot";
import { useNow } from "@/hooks/useNow";
import { t } from "@/i18n";
import { deviceOfProject, deviceOfThread } from "@/lib/deviceRouting";
import { formatRelative } from "@/lib/format";
import { events, ipc } from "@/lib/ipc";
import { STATUS } from "@/lib/status";
import { useDevices } from "@/stores/devices";
import { useLive } from "@/stores/live";
import { useUi } from "@/stores/ui";

type Filter = "all" | "attention" | "running";
const REFRESH_MS = 20_000;
const LIMIT = 100;
const EMPTY: never[] = [];

/** Chats of every connected computer, most recent first; « À traiter » = waiting for approval, done or failed. */
export function ChatsScreen({ onPair }: { onPair: () => void }) {
  const [threads, setThreads] = useState<ThreadSummary[] | null>(null);
  const [filter, setFilter] = useState<Filter>("all");
  const [picking, setPicking] = useState(false);
  const live = useLive((s) => s.threads);
  const attention = useLive((s) => s.attention);
  const hosts = useDevices((s) => s.devices?.hosts ?? EMPTY);
  const now = useNow(60_000);

  const load = useCallback(() => {
    void ipc
      .listThreads(LIMIT)
      .then((list) => {
        setThreads(list);
        useLive.getState().hydrate(list);
      })
      .catch(() => setThreads((current) => current ?? []));
  }, []);

  useEffect(() => {
    load();
    const timer = window.setInterval(load, REFRESH_MS);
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
  }, [load]);

  const hostName = useMemo(() => new Map(hosts.map((h) => [h.nodeId, h.name])), [hosts]);
  const rows = useMemo(() => {
    const list = (threads ?? []).map((thread) => ({ ...thread, status: live[thread.id]?.status ?? thread.status }));
    if (filter === "attention") return list.filter((x) => attention[x.id] !== undefined);
    if (filter === "running") return list.filter((x) => STATUS[x.status].active);
    return list;
  }, [threads, live, attention, filter]);

  if (hosts.length === 0) {
    return (
      <div className="flex flex-col items-center justify-center gap-4 p-8 text-center">
        <p className="text-sm text-muted-foreground">{t("mobile.noComputer")}</p>
        <Button type="button" onClick={onPair}>
          {t("mobile.pairComputer")}
        </Button>
      </div>
    );
  }

  if (picking) return <ProjectPicker onClose={() => setPicking(false)} />;

  return (
    <div className="flex flex-col">
      <div className="flex gap-2 px-4 py-3">
        {(["all", "attention", "running"] as const).map((f) => (
          <button
            key={f}
            type="button"
            onClick={() => setFilter(f)}
            className={cn(
              "h-8 rounded-full border px-3 text-xs",
              filter === f ? "border-transparent bg-primary text-primary-foreground" : "border-border text-muted-foreground",
            )}
          >
            {f === "all" ? t("mobile.filterAll") : f === "attention" ? t("mobile.filterAttention") : t("mobile.filterRunning")}
          </button>
        ))}
      </div>

      {threads !== null && rows.length === 0 && (
        <p className="px-4 py-8 text-center text-sm text-muted-foreground">
          {filter === "all" ? t("mobile.noChats") : t("mobile.noChatsFiltered")}
        </p>
      )}

      <ul className="flex flex-col">
        {rows.map((thread) => {
          const device = deviceOfThread(thread.id);
          return (
            <li key={thread.id}>
              <button
                type="button"
                onClick={() => useUi.getState().focusThread(thread.id)}
                className="flex min-h-14 w-full items-center gap-3 px-4 py-2.5 text-left active:bg-muted"
              >
                <AgentLogo agent={thread.agent} size={18} className="shrink-0" />
                <span className="flex min-w-0 flex-1 flex-col">
                  <span className="truncate text-sm text-foreground">{thread.title}</span>
                  <span className="flex min-w-0 items-center gap-1.5 text-xs text-muted-foreground">
                    <StatusDot status={thread.status} />
                    <span className="truncate">
                      {STATUS[thread.status].label}
                      {device ? ` · ${hostName.get(device) ?? ""}` : ""} · {formatRelative(thread.updatedAt, now)}
                    </span>
                  </span>
                </span>
                {attention[thread.id] !== undefined && <span className="size-2 shrink-0 rounded-full bg-primary" aria-hidden />}
              </button>
            </li>
          );
        })}
      </ul>

      <div className="mobile-bottom sticky bottom-0 mt-auto flex justify-end p-4">
        <Button type="button" size="lg" className="rounded-full shadow-lg" onClick={() => setPicking(true)}>
          <MessageSquarePlus className="size-4" aria-hidden />
          <span>{t("mobile.newChat")}</span>
        </Button>
      </div>
    </div>
  );
}

/** A new chat starts on a connected computer, in one of its projects or outside any (its default folder): the phone
 *  runs no agent. */
function ProjectPicker({ onClose }: { onClose: () => void }) {
  const [projects, setProjects] = useState<ProjectSummary[] | null>(null);
  const hosts = useDevices((s) => s.devices?.hosts ?? EMPTY);
  const hostName = useMemo(() => new Map(hosts.map((h) => [h.nodeId, h.name])), [hosts]);

  useEffect(() => {
    void ipc
      .listProjects()
      .then(setProjects)
      .catch(() => setProjects([]));
  }, []);

  return (
    <div className="flex flex-col">
      <div className="flex items-center justify-between px-4 py-3">
        <h2 className="text-sm font-medium">{t("mobile.pickProject")}</h2>
        <Button type="button" variant="ghost" size="sm" onClick={onClose}>
          {t("common.cancel")}
        </Button>
      </div>
      <h3 className="px-4 pt-2 pb-1 text-xs font-medium text-muted-foreground uppercase">{t("mobile.noProject")}</h3>
      <ul className="flex flex-col">
        {hosts.map((host) => (
          <li key={host.nodeId}>
            <button
              type="button"
              disabled={!host.connected}
              onClick={() => useUi.getState().startChat(null, undefined, host.nodeId)}
              className="flex min-h-14 w-full flex-col justify-center px-4 py-2.5 text-left active:bg-muted disabled:opacity-50"
            >
              <span className="truncate text-sm text-foreground">{t("mobile.chatOn", { name: host.name })}</span>
              <span className="truncate text-xs text-muted-foreground">
                {host.connected ? t("mobile.chatOnHint") : t("mobile.offline")}
              </span>
            </button>
          </li>
        ))}
      </ul>
      <h3 className="px-4 pt-4 pb-1 text-xs font-medium text-muted-foreground uppercase">{t("mobile.projects")}</h3>
      {projects !== null && projects.length === 0 && (
        <p className="px-4 py-8 text-center text-sm text-muted-foreground">{t("mobile.noProjects")}</p>
      )}
      <ul className="flex flex-col">
        {(projects ?? []).map((project) => {
          const device = deviceOfProject(project.id);
          return (
            <li key={project.id}>
              <button
                type="button"
                onClick={() => useUi.getState().startChat(project.id)}
                className="flex min-h-14 w-full flex-col justify-center px-4 py-2.5 text-left active:bg-muted"
              >
                <span className="truncate text-sm text-foreground">{project.name}</span>
                <span className="truncate text-xs text-muted-foreground">
                  {device ? hostName.get(device) : ""} · {project.path}
                </span>
              </button>
            </li>
          );
        })}
      </ul>
    </div>
  );
}
