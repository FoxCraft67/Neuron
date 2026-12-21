import { memo, useCallback, useMemo, useState } from "react";
import { X } from "lucide-react";
import type { Attachment } from "@/bindings/Attachment";
import { assetUrl } from "@/lib/ipc";
import { Skeleton } from "@/components/ui/skeleton";
import {
  Tooltip,
  TooltipContent,
  TooltipTrigger,
} from "@/components/ui/tooltip";
import { fileIcon, fileTypeLabel, formatSize } from "./fileMeta";
import { ImageLightbox } from "./ImageLightbox";
import { t } from "@/i18n";

interface AttachmentTrayProps {
  items: Attachment[];
  pending: number;
  onRemove: (id: string) => void;
}

const AttachmentTile = memo(function AttachmentTile({
  item,
  imageIndex,
  onOpenImage,
  onBroken,
  onRemove,
}: {
  item: Attachment;
  imageIndex: number | null;
  onOpenImage: (index: number) => void;
  onBroken: (id: string) => void;
  onRemove: (id: string) => void;
}) {
  const showImage = imageIndex !== null;
  const size = formatSize(item.size);

  if (showImage) {
    return (
      <div
        role="listitem"
        className="group relative size-14 shrink-0 overflow-hidden rounded-lg border bg-muted animate-in fade-in-0 zoom-in-95 duration-150"
      >
        <Tooltip>
          <TooltipTrigger asChild>
            <button
              type="button"
              onClick={() => onOpenImage(imageIndex)}
              aria-label={t("chat.enlargeImage", { name: item.name })}
              className="block size-full cursor-pointer outline-none transition-opacity duration-150 hover:opacity-90 focus-visible:ring-2 focus-visible:ring-inset focus-visible:ring-ring"
            >
              <img
                src={assetUrl(item.path)}
                alt={item.name}
                draggable={false}
                onError={() => onBroken(item.id)}
                className="size-full object-cover"
              />
            </button>
          </TooltipTrigger>
          <TooltipContent className="max-w-xs">
            <div className="flex flex-col gap-0.5">
              <span className="break-all font-medium">{item.name}</span>
              <span className="text-background/70 tabular-nums">{size}</span>
            </div>
          </TooltipContent>
        </Tooltip>
        <button
          type="button"
          onClick={() => onRemove(item.id)}
          aria-label={t("chat.removeAttachment", { name: item.name })}
          className="absolute top-1 right-1 grid size-5 cursor-pointer place-items-center rounded-full border bg-background/80 text-foreground opacity-0 transition-opacity duration-150 outline-none hover:bg-background group-hover:opacity-100 group-focus-within:opacity-100 focus-visible:opacity-100 focus-visible:ring-2 focus-visible:ring-ring [@media(hover:none)]:opacity-100"
        >
          <X className="size-3" aria-hidden="true" />
        </button>
      </div>
    );
  }

  const Icon = fileIcon(item.name, item.mime);
  const label = fileTypeLabel(item.name, item.mime);

  return (
    <div
      role="listitem"
      className="group relative flex h-14 max-w-60 min-w-0 items-center gap-2 rounded-lg border bg-card pr-1.5 pl-2.5 animate-in fade-in-0 zoom-in-95 duration-150"
    >
      <div
        className="grid size-8 shrink-0 place-items-center rounded-md bg-muted text-muted-foreground"
        aria-hidden="true"
      >
        <Icon className="size-4" />
      </div>
      <div className="min-w-0 flex-1">
        <Tooltip>
          <TooltipTrigger asChild>
            <span className="block max-w-[160px] truncate text-xs font-medium text-foreground">
              {item.name}
            </span>
          </TooltipTrigger>
          <TooltipContent className="max-w-xs break-all">
            {item.name}
          </TooltipContent>
        </Tooltip>
        <span className="block truncate text-[11px] text-muted-foreground tabular-nums">
          {label} · {size}
        </span>
      </div>
      <button
        type="button"
        onClick={() => onRemove(item.id)}
        aria-label={t("chat.removeAttachment", { name: item.name })}
        className="grid size-6 shrink-0 cursor-pointer place-items-center rounded-md text-muted-foreground transition-colors duration-150 outline-none hover:bg-accent hover:text-foreground focus-visible:ring-2 focus-visible:ring-ring"
      >
        <X className="size-3" aria-hidden="true" />
      </button>
    </div>
  );
});

export const AttachmentTray = memo(function AttachmentTray({
  items,
  pending,
  onRemove,
}: AttachmentTrayProps) {
  const [brokenIds, setBrokenIds] = useState<ReadonlySet<string>>(
    () => new Set(),
  );
  // Index survives closing so the exit animation keeps showing the image.
  const [lightboxIndex, setLightboxIndex] = useState<number | null>(null);
  const [lightboxOpen, setLightboxOpen] = useState(false);

  const { images, imageIndexById } = useMemo(() => {
    const imgs: Attachment[] = [];
    const byId = new Map<string, number>();
    for (const item of items) {
      if (item.isImage && !brokenIds.has(item.id)) {
        byId.set(item.id, imgs.length);
        imgs.push(item);
      }
    }
    return { images: imgs, imageIndexById: byId };
  }, [items, brokenIds]);

  const markBroken = useCallback(
    (id: string) => {
      setBrokenIds((prev) => {
        if (prev.has(id)) return prev;
        const next = new Set(prev);
        next.add(id);
        return next;
      });
      if (images.length <= 1 && images[0]?.id === id) {
        setLightboxOpen(false);
      }
    },
    [images],
  );

  const openLightbox = useCallback((index: number) => {
    setLightboxIndex(index);
    setLightboxOpen(true);
  }, []);

  const handleOpenChange = useCallback((open: boolean) => {
    if (!open) setLightboxOpen(false);
  }, []);

  const pendingCount = Math.max(0, pending);
  if (items.length === 0 && pendingCount === 0) return null;

  return (
    <>
      <div
        role="list"
        aria-label={t("chat.attachments")}
        className="flex flex-wrap items-center gap-2 px-3 pt-3"
      >
        {items.map((item) => (
          <AttachmentTile
            key={item.id}
            item={item}
            imageIndex={imageIndexById.get(item.id) ?? null}
            onOpenImage={openLightbox}
            onBroken={markBroken}
            onRemove={onRemove}
          />
        ))}
        {Array.from({ length: pendingCount }, (_, index) => (
          <Skeleton
            key={`pending-${index}`}
            className="size-14 shrink-0 rounded-lg"
            aria-hidden="true"
          />
        ))}
      </div>
      {/* Outside the list (only listitems allowed there); stays mounted so changes are announced. */}
      <span className="sr-only" role="status">
        {pendingCount === 0
          ? ""
          : pendingCount === 1
            ? t("chat.importingOne")
            : t("chat.importingMany", { n: pendingCount })}
      </span>
      <ImageLightbox
        images={images}
        index={lightboxIndex}
        open={lightboxOpen}
        onOpenChange={handleOpenChange}
        onIndexChange={setLightboxIndex}
        onBroken={markBroken}
      />
    </>
  );
});
