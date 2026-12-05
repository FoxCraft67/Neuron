import { useMemo } from "react";
import { ChevronRight } from "lucide-react";
import { t } from "@/i18n";
import { deviceOfProject } from "@/lib/deviceRouting";
import { useDevices } from "@/stores/devices";
import { useNav } from "@/stores/nav";
import { useUi } from "@/stores/ui";

const EMPTY: never[] = [];

/** A new chat starts on a connected computer, in one of its projects or outside any (its default folder): the phone
 *  runs no agent. Projects come from the nav store (already loaded with the chats). */
export function NewChatScreen({ onPicked }: { onPicked: () => void }) {
  const projects = useNav((s) => s.projects);
  const loaded = useNav((s) => s.loaded);
  const hosts = useDevices((s) => s.devices?.hosts ?? EMPTY);
  const hostName = useMemo(() => new Map(hosts.map((h) => [h.nodeId, h.name])), [hosts]);
  // Most recently opened first: that's where the next chat usually goes.
  const sorted = useMemo(
    () => [...projects].sort((a, b) => (b.lastOpenedAt ?? b.createdAt) - (a.lastOpenedAt ?? a.createdAt)),
    [projects],
  );

  const start = (projectId: string | null, device?: string) => {
    onPicked();
    useUi.getState().startChat(projectId, undefined, device);
  };

  return (
    <div className="flex flex-col gap-6 px-4 pt-4 pb-6">
      <section className="flex flex-col gap-2">
        <h2 className="px-1 text-xs font-medium text-muted-foreground uppercase">{t("mobile.noProject")}</h2>
        <ul className="flex flex-col divide-y divide-border overflow-hidden rounded-xl border border-border bg-card">
          {hosts.map((host) => (
            <li key={host.nodeId}>
              <button
                type="button"
                disabled={!host.connected}
                onClick={() => start(null, host.nodeId)}
                className="flex min-h-14 w-full items-center gap-3 px-4 py-2.5 text-left active:bg-muted disabled:opacity-50"
              >
                <span className="flex min-w-0 flex-1 flex-col">
                  <span className="truncate text-sm text-foreground">{t("mobile.chatOn", { name: host.name })}</span>
                  <span className="truncate text-xs text-muted-foreground">
                    {host.connected ? t("mobile.chatOnHint") : t("mobile.offline")}
                  </span>
                </span>
                <ChevronRight className="size-4 shrink-0 text-muted-foreground" aria-hidden />
              </button>
            </li>
          ))}
        </ul>
      </section>

      <section className="flex flex-col gap-2">
        <h2 className="px-1 text-xs font-medium text-muted-foreground uppercase">{t("mobile.projects")}</h2>
        {sorted.length === 0 ? (
          loaded && <p className="px-4 py-8 text-center text-sm text-muted-foreground">{t("mobile.noProjects")}</p>
        ) : (
          <ul className="flex flex-col divide-y divide-border overflow-hidden rounded-xl border border-border bg-card">
            {sorted.map((project) => {
              const device = deviceOfProject(project.id);
              return (
                <li key={project.id}>
                  <button
                    type="button"
                    onClick={() => start(project.id)}
                    className="flex min-h-14 w-full items-center gap-3 px-4 py-2.5 text-left active:bg-muted"
                  >
                    <span className="flex min-w-0 flex-1 flex-col">
                      <span className="truncate text-sm text-foreground">{project.name}</span>
                      <span className="truncate text-xs text-muted-foreground">
                        {[device ? hostName.get(device) : undefined, project.path].filter(Boolean).join(" · ")}
                      </span>
                    </span>
                    <ChevronRight className="size-4 shrink-0 text-muted-foreground" aria-hidden />
                  </button>
                </li>
              );
            })}
          </ul>
        )}
      </section>
    </div>
  );
}
