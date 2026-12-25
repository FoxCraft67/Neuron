import { Circle, CircleCheck, CircleDot } from "lucide-react";
import { cn } from "cn";
import type { GroupTask } from "@/bindings/GroupTask";
import type { GroupTaskStatus } from "@/bindings/GroupTaskStatus";
import { type MessageKey, t } from "@/i18n";

const LOOK: Record<GroupTaskStatus, { icon: typeof Circle; className: string; label: MessageKey }> = {
  open: { icon: Circle, className: "text-muted-foreground", label: "chat.groupTaskOpen" },
  doing: { icon: CircleDot, className: "text-live", label: "chat.groupTaskDoing" },
  done: { icon: CircleCheck, className: "text-ok", label: "chat.groupTaskDone" },
};

/** The agents' shared task board: who does what, on which files. */
export function GroupTasksPanel({ tasks }: { tasks: readonly GroupTask[] }) {
  if (tasks.length === 0) {
    return <p className="px-1 py-2 text-sm text-muted-foreground">{t("chat.groupNoTasks")}</p>;
  }
  return (
    <ul className="flex max-h-80 flex-col gap-2.5 overflow-y-auto">
      {tasks.map((task) => {
        const { icon: Icon, className, label } = LOOK[task.status];
        return (
          <li key={task.n} className="flex min-w-0 items-start gap-2">
            <Icon className={cn("mt-0.5 size-4 shrink-0", className)} aria-label={t(label)} />
            <div className="flex min-w-0 flex-1 flex-col gap-0.5">
              <span className={cn("text-sm wrap-anywhere", task.status === "done" ? "text-muted-foreground" : "text-foreground")}>
                {task.title}
              </span>
              <span className="text-xs text-muted-foreground">
                {task.owner ?? t("chat.groupTaskNobody")}
                {task.files.length > 0 && (
                  <span className="font-mono wrap-anywhere"> · {task.files.join(", ")}</span>
                )}
              </span>
            </div>
          </li>
        );
      })}
    </ul>
  );
}
