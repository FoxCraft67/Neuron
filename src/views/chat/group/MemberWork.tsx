import { memo, useState } from "react";
import { ChevronRight } from "lucide-react";
import { cn } from "cn";
import type { ChatItem } from "@/bindings/ChatItem";
import type { GroupAuthor } from "@/bindings/GroupAuthor";
import type { GroupWork } from "@/bindings/GroupWork";
import { Skeleton } from "@/components/ui/skeleton";
import { t } from "@/i18n";
import { ipc, ipcErrorMessage } from "@/lib/ipc";
import { Timeline } from "../Timeline";

/** « 12 actions · 3 fichiers modifiés »: the steps behind a message, read when it is first opened. */
export const MemberWork = memo(function MemberWork({ author, work }: { author: GroupAuthor; work: GroupWork }) {
  const [open, setOpen] = useState(false);
  const [items, setItems] = useState<ChatItem[] | null>(null);
  const [error, setError] = useState<string | null>(null);

  const toggle = () => {
    setOpen(!open);
    if (open || items) return;
    setError(null);
    ipc
      .groupWork(author.threadId, work.fromSeq, work.toSeq)
      .then(setItems)
      .catch((err: unknown) => setError(ipcErrorMessage(err)));
  };

  return (
    <div className="flex min-w-0 flex-col gap-2 pt-1">
      <button
        type="button"
        aria-expanded={open}
        onClick={toggle}
        className="-ml-1 inline-flex w-fit max-w-full items-center gap-1 rounded-md px-1 py-0.5 text-xs text-muted-foreground outline-none transition-colors duration-150 hover:text-foreground focus-visible:ring-2 focus-visible:ring-ring/50"
      >
        <ChevronRight className={cn("size-3.5 shrink-0 transition-transform duration-150", open && "rotate-90")} aria-hidden />
        <span className="truncate">
          {t("chat.groupActions", { n: work.tools })}
          {work.files > 0 && ` · ${t("chat.groupFiles", { n: work.files })}`}
        </span>
      </button>
      {open && (
        <div className="flex min-w-0 flex-col gap-3 border-l pl-3">
          {error ? (
            <p className="text-xs text-destructive">{error}</p>
          ) : items ? (
            <Timeline items={items} threadId={author.threadId} agent={author.agent} active={false} embedded />
          ) : (
            <Skeleton className="h-8 w-full rounded-lg" />
          )}
        </div>
      )}
    </div>
  );
});
