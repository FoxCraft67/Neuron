import { memo } from "react";
import { cn } from "cn";
import { AlertCircle, CheckCircle2, CircleSlash } from "lucide-react";
import type { ChatItem } from "@/bindings/ChatItem";
import { t } from "@/i18n";

type TaskNotificationItem = Extract<ChatItem, { kind: "task_notification" }>;

/** Compact system line rendered when a background task finishes (replaces the CLI's injected user turn). */
export const TaskNotificationLine = memo(function TaskNotificationLine({ item }: { item: TaskNotificationItem }) {
  const summary = item.summary.trim();
  const isError = item.status === "error";
  const isStopped = item.status === "cancelled" || item.status === "denied";

  const Icon = isError ? AlertCircle : isStopped ? CircleSlash : CheckCircle2;
  const iconClass = isError ? "text-destructive" : isStopped ? "text-muted-foreground" : "text-ok";
  const label = isError
    ? summary
      ? t("chat.taskNotificationFailedWithSummary", { summary })
      : t("chat.taskNotificationFailed")
    : isStopped
      ? summary
        ? t("chat.taskNotificationStoppedWithSummary", { summary })
        : t("chat.taskNotificationStopped")
      : summary
        ? t("chat.taskNotificationDoneWithSummary", { summary })
        : t("chat.taskNotificationDone");

  return (
    <div className="flex items-start gap-2 py-1 text-xs text-muted-foreground">
      <Icon className={cn("mt-0.5 size-3.5 shrink-0", iconClass)} aria-hidden />
      <span className="min-w-0 wrap-anywhere select-text">{label}</span>
    </div>
  );
});
