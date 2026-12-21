import { memo, useEffect, useRef, useState } from "react";
import { cn } from "cn";
import { ChevronRight } from "lucide-react";
import type { ChatItem } from "@/bindings/ChatItem";
import { Badge } from "@/components/ui/badge";
import { Collapsible, CollapsibleContent, CollapsibleTrigger } from "@/components/ui/collapsible";
import { LiveTimer } from "@/components/ui/LiveTimer";
import { ToolBody } from "./ToolBody";
import { toolIcon, toolStatusMeta } from "./toolMeta";
import { t } from "@/i18n";

type ToolItem = Extract<ChatItem, { kind: "tool" }>;

export const ToolBlock = memo(function ToolBlock({
  item,
  defaultOpen = false,
  expandSeq = 0,
  fresh = false,
}: {
  item: ToolItem;
  defaultOpen?: boolean;
  expandSeq?: number;
  fresh?: boolean;
}) {
  const [manual, setManual] = useState<boolean | null>(null);
  const prevExpandSeq = useRef(expandSeq);
  useEffect(() => {
    if (expandSeq > 0 && expandSeq !== prevExpandSeq.current) {
      setManual(true);
    }
    prevExpandSeq.current = expandSeq;
  }, [expandSeq]);
  const open = manual ?? (defaultOpen || item.status === "error");
  const statusMeta = toolStatusMeta(item.status);
  const isLive = item.status === "running" || item.status === "background";
  const Icon = toolIcon(item.name);

  return (
    <Collapsible
      open={open}
      onOpenChange={setManual}
      className={cn(
        "rounded-xl border bg-card",
        fresh && "animate-in fade-in-0 slide-in-from-bottom-2 duration-200",
      )}
    >
      <CollapsibleTrigger asChild>
        <button
          type="button"
          className={cn(
            "flex w-full cursor-pointer items-center gap-3 rounded-xl px-3 py-2 text-left text-sm outline-none transition-colors duration-150 hover:bg-muted/50 focus-visible:ring-2 focus-visible:ring-ring/50",
            open && "rounded-b-none",
          )}
        >
          <Icon
            className={cn(
              "size-4 shrink-0 text-muted-foreground",
              isLive && "chat-pulse text-live",
            )}
          />
          <span className="max-w-[50%] shrink-0 truncate font-medium text-foreground" title={item.name}>
            {item.name}
          </span>
          <span
            className="min-w-0 flex-1 truncate font-mono text-xs text-muted-foreground"
            title={item.activity ?? undefined}
          >
            {item.activity ?? ""}
          </span>
          {/* A settled tool without endedAt (denied, interrupted) must not tick forever. */}
          {(isLive || item.endedAt != null) && (
            <LiveTimer
              startedAt={item.startedAt}
              endedAt={item.endedAt}
              className="shrink-0 text-xs text-muted-foreground"
            />
          )}
          <Badge variant="outline" className={cn("shrink-0", statusMeta.text, statusMeta.border)}>
            {isLive && (
              <span className="size-1.5 rounded-full bg-live animate-pulse" aria-hidden />
            )}
            {t(statusMeta.label)}
          </Badge>
          <ChevronRight
            className={cn(
              "size-4 shrink-0 text-muted-foreground transition-transform duration-150 ease-snappy",
              open && "rotate-90",
            )}
          />
        </button>
      </CollapsibleTrigger>
      <CollapsibleContent className="overflow-hidden data-[state=closed]:animate-collapsible-up data-[state=open]:animate-collapsible-down">
        <div className="border-t px-3 py-3 animate-in fade-in-0 duration-300">
          <ToolBody
            name={item.name}
            input={item.input}
            output={item.output}
            outputTone={item.status === "error" ? "danger" : "default"}
          />
        </div>
      </CollapsibleContent>
    </Collapsible>
  );
});
