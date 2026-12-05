import { useRef, type KeyboardEvent } from "react";
import { cn } from "cn";
import { AppWindow, Check, ImagePlus } from "lucide-react";
import { t } from "@/i18n";

interface BackdropPickerProps {
  /** The glass shows the user's image (else what is behind the window). */
  useImage: boolean;
  /** URL of the user's image, when there is one. */
  imageUrl: string | null;
  onChange: (useImage: boolean) => void;
  /** Choose (or change) the image. */
  onPickImage: () => void;
  /** What « behind the window » means here: Windows' blur, or painted lights where Windows can't. */
  windowLabel: string;
  className?: string;
}

/** Backdrop of the glass: what is behind the window, or the user's image (picked on first use). */
export function BackdropPicker({ useImage, imageUrl, onChange, onPickImage, windowLabel, className }: BackdropPickerProps) {
  const refs = useRef<Array<HTMLButtonElement | null>>([]);

  const select = (image: boolean) => {
    if (image && !imageUrl) onPickImage();
    else if (image !== useImage) onChange(image);
  };

  const onKeyDown = (index: number, e: KeyboardEvent<HTMLButtonElement>) => {
    if (!["ArrowRight", "ArrowDown", "ArrowLeft", "ArrowUp"].includes(e.key)) return;
    e.preventDefault();
    const next = index === 0 ? 1 : 0;
    refs.current[next]?.focus();
    select(next === 1);
  };

  const tile =
    "relative flex h-20 cursor-pointer flex-col items-center justify-center gap-1.5 overflow-hidden rounded-lg border bg-cover bg-center text-xs outline-none transition-[opacity,box-shadow,background-color] duration-150 focus-visible:ring-3 focus-visible:ring-ring/50";

  return (
    <div className={cn("flex flex-col gap-2", className)}>
      <div role="radiogroup" aria-label={t("settings.backdrop")} className="grid max-w-md grid-cols-2 gap-3">
        <button
          ref={(el) => {
            refs.current[0] = el;
          }}
          type="button"
          role="radio"
          aria-checked={!useImage}
          tabIndex={useImage ? -1 : 0}
          onClick={() => select(false)}
          onKeyDown={(e) => onKeyDown(0, e)}
          className={cn(tile, "backdrop-preview-window", !useImage ? "ring-2 ring-foreground/80" : "hover:bg-accent/40")}
        >
          <AppWindow className="size-4 text-foreground" aria-hidden />
          <span className="font-medium text-foreground">{windowLabel}</span>
          {!useImage && <Selected />}
        </button>
        <button
          ref={(el) => {
            refs.current[1] = el;
          }}
          type="button"
          role="radio"
          aria-checked={useImage}
          tabIndex={useImage ? 0 : -1}
          onClick={() => select(true)}
          onKeyDown={(e) => onKeyDown(1, e)}
          className={cn(
            tile,
            imageUrl ? "" : "border-dashed text-muted-foreground hover:bg-accent/40 hover:text-foreground",
            useImage ? "ring-2 ring-foreground/80" : imageUrl && "opacity-80 hover:opacity-100",
          )}
          style={imageUrl ? { backgroundImage: `url("${imageUrl}")` } : undefined}
        >
          {imageUrl ? (
            <span className="absolute inset-x-0 bottom-0 truncate bg-linear-to-t from-black/60 to-transparent px-2 pt-3 pb-1 text-left text-[11px] font-medium text-white">
              {t("settings.wallpaperCustom")}
            </span>
          ) : (
            <>
              <ImagePlus className="size-4" aria-hidden />
              <span>{t("settings.wallpaperPick")}</span>
            </>
          )}
          {useImage && <Selected />}
        </button>
      </div>
      {imageUrl && (
        <button
          type="button"
          onClick={onPickImage}
          className="self-start cursor-pointer rounded-md text-xs text-muted-foreground underline-offset-4 outline-none transition-colors duration-150 hover:text-foreground hover:underline focus-visible:ring-3 focus-visible:ring-ring/50"
        >
          {t("settings.wallpaperChange")}
        </button>
      )}
    </div>
  );
}

function Selected() {
  return (
    <span className="absolute top-1.5 right-1.5 flex size-5 items-center justify-center rounded-full bg-foreground text-background">
      <Check className="size-3" aria-hidden />
    </span>
  );
}
