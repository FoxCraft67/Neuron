import { memo, useEffect, useLayoutEffect, useRef, useState } from "react";
import { cn } from "cn";
import { Activity, ListX, X } from "lucide-react";
import { useShallow } from "zustand/react/shallow";
import { Badge } from "@/components/ui/badge";
import { Button } from "@/components/ui/button";
import { Separator } from "@/components/ui/separator";
import { Sheet, SheetContent, SheetDescription, SheetTitle } from "@/components/ui/sheet";
import { useIsMobile } from "@/hooks/use-mobile";
import { useNow } from "@/hooks/useNow";
import { t } from "@/i18n";
import { STATUS } from "@/lib/status";
import { dockMaxWidth, useLayout } from "@/stores/layout";
import { selectDockIds, useLive } from "@/stores/live";
import { useUi } from "@/stores/ui";
import { DockResizer } from "./DockResizer";
import { DockCard } from "./dock/DockCard";

/** Ids of dock threads, optionally filtered by the selected project. */
function useDockIds(): string[] {
  const now = useNow(30_000);
  const projectId = useUi((s) => s.selectedProjectId);
  return useLive(
    useShallow((s) =>
      selectDockIds(s, now).filter(
        (id) =>
          projectId === null || (s.threads[id]?.projectId ?? s.threads[id]?.workspace?.projectId) === projectId,
      ),
    ),
  );
}

/** Right-hand live panel (inline below the header on desktop, right Sheet below md). */
export function LiveDock() {
  const open = useUi((s) => s.dockOpen);
  const isMobile = useIsMobile();
  const dockWidth = useLayout((s) => s.dockWidth);
  const [resizing, setResizing] = useState(false);
  const [rendered, setRendered] = useState(open);
  const [containerWidth, setContainerWidth] = useState<number | null>(null);
  const containerRef = useRef<HTMLDivElement>(null);

  if (open && !rendered) setRendered(true);
  if ((!open || isMobile) && resizing) setResizing(false);

  useEffect(() => {
    if (open) return;
    const timer = window.setTimeout(() => setRendered(false), 240);
    return () => window.clearTimeout(timer);
  }, [open]);

  useLayoutEffect(() => {
    if (isMobile) return;
    const parent = containerRef.current?.parentElement;
    if (!parent) return;
    const measure = () => {
      const next = Math.round(parent.clientWidth);
      if (next > 0) setContainerWidth((prev) => (prev === next ? prev : next));
    };
    measure();
    if (typeof ResizeObserver === "undefined") return;
    const observer = new ResizeObserver(measure);
    observer.observe(parent);
    return () => observer.disconnect();
  }, [isMobile]);

  if (isMobile) {
    return (
      <Sheet open={open} onOpenChange={(next) => useUi.getState().setDockOpen(next)}>
        <SheetContent
          side="right"
          showCloseButton={false}
          className="w-[min(368px,92vw)] gap-0 bg-sidebar p-0 text-sidebar-foreground sm:max-w-none"
        >
          <SheetTitle className="sr-only">{t("shell.liveThreads")}</SheetTitle>
          <SheetDescription className="sr-only">{t("shell.dockEmptyBody")}</SheetDescription>
          <DockInner />
        </SheetContent>
      </Sheet>
    );
  }

  const maxWidth = dockMaxWidth(containerWidth ?? undefined);
  const effectiveWidth = Math.min(dockWidth, maxWidth);

  return (
    <div
      ref={containerRef}
      aria-hidden={!open}
      inert={!open}
      data-slot="dock-container"
      className={cn(
        "relative flex shrink-0",
        !resizing && "transition-[width] duration-200 ease-snappy",
      )}
      style={{ width: open ? effectiveWidth : 0 }}
    >
      {open && (
        <DockResizer
          width={effectiveWidth}
          maxWidth={maxWidth}
          resizing={resizing}
          onResizingChange={setResizing}
        />
      )}
      <div className="flex min-w-0 flex-1 overflow-hidden">
        {rendered && (
          <aside
            data-slot="dock-panel"
            data-surface="panel"
            className={cn(
              "flex h-full shrink-0 flex-col overflow-hidden border-l bg-sidebar text-sidebar-foreground",
              !resizing && "transition-[width,opacity,transform] duration-200 ease-snappy",
              open ? "translate-x-0 opacity-100" : "translate-x-3 opacity-0",
            )}
            style={{ width: effectiveWidth }}
            aria-label={t("shell.liveThreads")}
          >
            <DockInner />
          </aside>
        )}
      </div>
    </div>
  );
}

const DockInner = memo(function DockInner() {
  const ids = useDockIds();
  const activeCount = useLive((s) => Object.values(s.threads).filter((t) => STATUS[t.status].active).length);
  const finishedIds = useLive(
    useShallow((s) => ids.filter((id) => s.threads[id] && !STATUS[s.threads[id].status].active)),
  );
  const projectId = useUi((s) => s.selectedProjectId);

  return (
    <>
      {/* As tall as the chat header (its height, bottom line included, published by ThreadHeader; with the
          Conversation / Agents tabs it is taller): their bottom lines meet across the window. Else the header's
          usual 61px. */}
      <header className="flex h-[calc(var(--chat-header-h,61px)-1px)] shrink-0 select-none items-center gap-2 pl-4 pr-2">
        <Activity className="size-4 shrink-0 text-muted-foreground" aria-hidden />
        <h2 className="min-w-0 truncate text-sm font-medium">{t("shell.liveThreads")}</h2>
        {activeCount > 0 && (
          <Badge variant="secondary" className="shrink-0 font-mono tabular-nums animate-in zoom-in-75 fade-in-0 duration-150">
            {activeCount}
          </Badge>
        )}
        <div className="ml-auto flex shrink-0 items-center gap-0.5">
          {finishedIds.length > 0 && (
            <Button
              variant="ghost"
              size="icon"
              className="size-7 text-muted-foreground hover:text-foreground"
              onClick={() => useLive.getState().dismissFinishedFromDock(finishedIds)}
              aria-label={t("shell.dockClearFinished")}
              title={t("shell.dockClearFinished")}
            >
              <ListX className="size-4" />
            </Button>
          )}
        </div>
      </header>
      <Separator />

      {projectId && <ProjectFilterNote />}

      {/* Plain scroller on purpose: Radix ScrollArea wraps content in a `display: table` box that grows with
          the text, which defeats `truncate` and makes long titles overflow to the right. */}
      <div className="min-h-0 min-w-0 flex-1 overflow-y-auto overflow-x-hidden">
        <div className="min-w-0 p-2">
          {ids.length === 0 ? (
            <div className="flex flex-col items-center gap-1 px-6 py-12 text-center animate-in fade-in-0 duration-150">
              <p className="text-sm font-medium">{t("shell.dockEmptyTitle")}</p>
              <p className="text-xs text-muted-foreground">
                {t("shell.dockEmptyBody")}
              </p>
            </div>
          ) : (
            <ul className="flex flex-col gap-2">
              {ids.map((id, i) => (
                <li
                  key={id}
                  className="min-w-0 animate-in fade-in-0 slide-in-from-right-2 duration-200 fill-mode-both"
                  style={{ animationDelay: `${Math.min(i, 8) * 30}ms` }}
                >
                  <DockCard id={id} />
                </li>
              ))}
            </ul>
          )}
        </div>
      </div>
    </>
  );
});

function ProjectFilterNote() {
  const projectId = useUi((s) => s.selectedProjectId);
  const name = useLive((s) => Object.values(s.threads).find((t) => t.projectId === projectId)?.projectName);
  return (
    <div className="mx-2 mt-2 flex items-center gap-2 rounded-md bg-muted px-3 py-1.5 text-xs text-muted-foreground animate-in fade-in-0 slide-in-from-top-1 duration-150">
      <span className="min-w-0 flex-1 truncate">
        {t("shell.dockProjectFilter")} <span className="font-medium text-foreground">{name ?? t("shell.dockProjectSelected")}</span>
      </span>
      <Button
        variant="ghost"
        size="icon"
        className="size-5 shrink-0"
        onClick={() => useUi.getState().selectProject(null)}
        aria-label={t("shell.dockClearFilter")}
      >
        <X className="size-3" />
      </Button>
    </div>
  );
}
