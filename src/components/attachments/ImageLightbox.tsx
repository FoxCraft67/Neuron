import { memo, useCallback, type KeyboardEvent } from "react";
import { ChevronLeft, ChevronRight, X } from "lucide-react";
import type { Attachment } from "@/bindings/Attachment";
import { assetUrl } from "@/lib/ipc";
import { Button } from "@/components/ui/button";
import {
  Dialog,
  DialogClose,
  DialogContent,
  DialogDescription,
  DialogTitle,
} from "@/components/ui/dialog";
import { fileTypeLabel, formatSize } from "./fileMeta";
import { t } from "@/i18n";

interface ImageLightboxProps {
  images: readonly Attachment[];
  index: number | null;
  open: boolean;
  onOpenChange: (open: boolean) => void;
  onIndexChange: (index: number) => void;
  onBroken?: (id: string) => void;
}

/** Shared full-size preview dialog for attached images (composer tray and sent messages). */
export const ImageLightbox = memo(function ImageLightbox({
  images,
  index,
  open,
  onOpenChange,
  onIndexChange,
  onBroken,
}: ImageLightboxProps) {
  const imageCount = images.length;
  const safeIndex =
    index !== null && imageCount > 0 ? Math.min(index, imageCount - 1) : null;
  const activeImage = safeIndex !== null ? (images[safeIndex] ?? null) : null;

  const goPrev = useCallback(() => {
    if (imageCount <= 1 || safeIndex === null) return;
    onIndexChange((safeIndex - 1 + imageCount) % imageCount);
  }, [imageCount, safeIndex, onIndexChange]);

  const goNext = useCallback(() => {
    if (imageCount <= 1 || safeIndex === null) return;
    onIndexChange((safeIndex + 1) % imageCount);
  }, [imageCount, safeIndex, onIndexChange]);

  const handleKeyDown = useCallback(
    (event: KeyboardEvent<HTMLDivElement>) => {
      if (imageCount <= 1) return;
      if (event.key === "ArrowLeft") {
        event.preventDefault();
        goPrev();
      } else if (event.key === "ArrowRight") {
        event.preventDefault();
        goNext();
      }
    },
    [imageCount, goPrev, goNext],
  );

  return (
    <Dialog open={open && activeImage !== null} onOpenChange={onOpenChange}>
      <DialogContent
        showCloseButton={false}
        onKeyDown={handleKeyDown}
        className="flex w-auto max-w-[90vw] min-w-[min(20rem,90vw)] flex-col gap-0 overflow-hidden bg-popover p-0 sm:max-w-[90vw]"
      >
        {activeImage && (
          <>
            <img
              src={assetUrl(activeImage.path)}
              alt={activeImage.name}
              draggable={false}
              onError={() => onBroken?.(activeImage.id)}
              className="mx-auto block h-auto max-h-[85vh] w-auto max-w-[90vw] object-contain"
            />
            <div className="flex w-0 min-w-full items-center gap-3 border-t py-2 pr-2 pl-4 text-sm">
              <DialogTitle className="min-w-0 flex-1 truncate text-sm font-medium">
                {activeImage.name}
              </DialogTitle>
              <DialogDescription className="shrink-0 text-xs text-muted-foreground tabular-nums">
                {fileTypeLabel(activeImage.name, activeImage.mime)} ·{" "}
                {formatSize(activeImage.size)}
              </DialogDescription>
              <div className="flex shrink-0 items-center gap-1">
                {imageCount > 1 && safeIndex !== null && (
                  <>
                    <span className="px-1.5 font-mono text-xs text-muted-foreground tabular-nums">
                      {safeIndex + 1} / {imageCount}
                    </span>
                    <Button
                      type="button"
                      variant="ghost"
                      size="icon-sm"
                      onClick={goPrev}
                      aria-label={t("chat.previousImage")}
                    >
                      <ChevronLeft className="size-4" aria-hidden="true" />
                    </Button>
                    <Button
                      type="button"
                      variant="ghost"
                      size="icon-sm"
                      onClick={goNext}
                      aria-label={t("chat.nextImage")}
                    >
                      <ChevronRight className="size-4" aria-hidden="true" />
                    </Button>
                  </>
                )}
                <DialogClose asChild>
                  <Button
                    type="button"
                    variant="ghost"
                    size="icon-sm"
                    aria-label={t("common.close")}
                  >
                    <X className="size-4" aria-hidden="true" />
                  </Button>
                </DialogClose>
              </div>
            </div>
          </>
        )}
      </DialogContent>
    </Dialog>
  );
});
