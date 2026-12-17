import { useEffect, useRef, useState } from "react";
import { Clock, X } from "lucide-react";
import type { ContextBundle } from "@/bindings/ContextBundle";
import { Button } from "@/components/ui/button";
import {
  Sheet,
  SheetClose,
  SheetContent,
  SheetDescription,
  SheetTitle,
} from "@/components/ui/sheet";
import { Skeleton } from "@/components/ui/skeleton";
import { t } from "@/i18n";
import { ipc } from "@/lib/ipc";
import { ContextBundleView } from "./ContextBundleView";

interface ThreadContextSheetProps {
  threadId: string;
  open: boolean;
  onOpenChange: (open: boolean) => void;
}

type LoadState =
  | { threadId: string; status: "loading" }
  | { threadId: string; status: "ok"; bundle: ContextBundle | null }
  | { threadId: string; status: "error" };

/**
 * Full-width bottom sheet showing a chat's frozen injected context on phones (opened from the header's `···` menu).
 * Fetches lazily on open and lets the sheet body scroll natively without a nested scroll trap.
 */
export function ThreadContextSheet({ threadId, open, onOpenChange }: ThreadContextSheetProps) {
  const [state, setState] = useState<LoadState | null>(null);
  const loadedThreadRef = useRef<string | null>(null);

  useEffect(() => {
    if (!open || loadedThreadRef.current === threadId) return;
    let cancelled = false;
    setState({ threadId, status: "loading" });

    ipc
      .threadContext(threadId)
      .then((bundle) => {
        if (!cancelled) {
          loadedThreadRef.current = threadId;
          setState({ threadId, status: "ok", bundle });
        }
      })
      .catch(() => {
        if (!cancelled) setState({ threadId, status: "error" });
      });

    return () => {
      cancelled = true;
    };
  }, [open, threadId]);

  const current = state?.threadId === threadId ? state : null;
  const bundle = current?.status === "ok" ? current.bundle : null;
  const isEmpty =
    !bundle || (bundle.sources.length === 0 && bundle.markdown.trim().length === 0);

  return (
    <Sheet open={open} onOpenChange={onOpenChange}>
      <SheetContent
        side="bottom"
        showCloseButton={false}
        onOpenAutoFocus={(e) => e.preventDefault()}
        className="mobile-bottom flex max-h-[82vh] flex-col gap-0 rounded-t-2xl p-0"
      >
        <div className="mx-auto mt-2 h-1 w-9 shrink-0 rounded-full bg-muted-foreground/30" aria-hidden />

        <div className="flex items-start justify-between gap-2 border-b px-4 pt-2.5 pb-3">
          <div className="min-w-0 flex-1">
            <SheetTitle className="text-sm font-semibold">{t("project.ctxTitle")}</SheetTitle>
            <SheetDescription className="mt-0.5 flex items-center gap-1.5 text-xs">
              <Clock className="size-3 shrink-0" aria-hidden />
              <span>{t("project.ctxFrozen")}</span>
            </SheetDescription>
          </div>
          <SheetClose asChild>
            <Button type="button" variant="ghost" size="icon-sm" aria-label={t("common.close")}>
              <X className="size-4" />
            </Button>
          </SheetClose>
        </div>

        <div className="min-h-0 flex-1 overflow-y-auto px-4 py-3">
          {!current || current.status === "loading" ? (
            <div className="flex flex-col gap-2.5 py-2">
              <div className="flex gap-2">
                <Skeleton className="h-5 w-20 rounded-full" />
                <Skeleton className="h-5 w-24 rounded-full" />
              </div>
              <Skeleton className="h-32 w-full rounded-lg" />
            </div>
          ) : current.status === "error" ? (
            <p className="py-6 text-center text-xs text-muted-foreground">{t("project.ctxUnavailable")}</p>
          ) : isEmpty ? (
            <p className="py-6 text-center text-xs text-muted-foreground">{t("project.ctxEmpty")}</p>
          ) : (
            <ContextBundleView bundle={bundle} size="xs" />
          )}
        </div>
      </SheetContent>
    </Sheet>
  );
}
