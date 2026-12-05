import { useRef, type KeyboardEvent } from "react";
import { cn } from "cn";
import { AppWindow, Check, ImagePlus, ScanEye, Sparkles, type LucideIcon } from "lucide-react";
import { t, type MessageKey } from "@/i18n";

/** Backdrop of the glass: what is behind the window (blurred by Windows, or as is), painted lights, or an image. */
export type BackdropChoice = "blur" | "clear" | "painted" | "image";

const META: Record<Exclude<BackdropChoice, "image">, { label: MessageKey; icon: LucideIcon; preview: string }> = {
  blur: { label: "settings.backdropWindow", icon: AppWindow, preview: "backdrop-preview-blur" },
  clear: { label: "settings.backdropClear", icon: ScanEye, preview: "backdrop-preview-clear" },
  painted: { label: "settings.backdropPainted", icon: Sparkles, preview: "backdrop-preview-blur" },
};

interface BackdropPickerProps {
  value: BackdropChoice;
  /** Choices this system offers, in order (`image` always last). */
  choices: readonly BackdropChoice[];
  /** URL of the user's image, when there is one. */
  imageUrl: string | null;
  onChange: (choice: BackdropChoice) => void;
  /** Choose (or change) the image. */
  onPickImage: () => void;
  className?: string;
}

export function BackdropPicker({ value, choices, imageUrl, onChange, onPickImage, className }: BackdropPickerProps) {
  const refs = useRef<Array<HTMLButtonElement | null>>([]);

  const select = (choice: BackdropChoice) => {
    if (choice === "image" && !imageUrl) onPickImage();
    else if (choice !== value) onChange(choice);
  };

  const onKeyDown = (index: number, e: KeyboardEvent<HTMLButtonElement>) => {
    const step = e.key === "ArrowRight" || e.key === "ArrowDown" ? 1 : e.key === "ArrowLeft" || e.key === "ArrowUp" ? -1 : 0;
    if (step === 0) return;
    e.preventDefault();
    const next = (index + step + choices.length) % choices.length;
    const choice = choices[next];
    if (!choice) return;
    refs.current[next]?.focus();
    select(choice);
  };

  const tile =
    "relative flex h-20 min-w-0 cursor-pointer flex-col items-center justify-center gap-1.5 overflow-hidden rounded-lg border bg-cover bg-center px-2 text-xs outline-none transition-[opacity,box-shadow,background-color] duration-150 focus-visible:ring-3 focus-visible:ring-ring/50";

  return (
    <div className={cn("flex flex-col gap-2", className)}>
      <div
        role="radiogroup"
        aria-label={t("settings.backdrop")}
        className="grid max-w-lg gap-3"
        style={{ gridTemplateColumns: `repeat(${choices.length}, minmax(0, 1fr))` }}
      >
        {choices.map((choice, index) => {
          const checked = choice === value;
          const ref = (el: HTMLButtonElement | null) => {
            refs.current[index] = el;
          };
          const common = {
            ref,
            type: "button" as const,
            role: "radio",
            "aria-checked": checked,
            tabIndex: checked ? 0 : -1,
            onClick: () => select(choice),
            onKeyDown: (e: KeyboardEvent<HTMLButtonElement>) => onKeyDown(index, e),
          };
          if (choice === "image") {
            return (
              <button
                key={choice}
                {...common}
                className={cn(
                  tile,
                  imageUrl ? "" : "border-dashed text-muted-foreground hover:bg-accent/40 hover:text-foreground",
                  checked ? "ring-2 ring-foreground/80" : imageUrl && "opacity-80 hover:opacity-100",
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
                    <span className="truncate">{t("settings.wallpaperPick")}</span>
                  </>
                )}
                {checked && <Selected />}
              </button>
            );
          }
          const meta = META[choice];
          const Icon = meta.icon;
          return (
            <button
              key={choice}
              {...common}
              className={cn(tile, meta.preview, checked ? "ring-2 ring-foreground/80" : "hover:bg-accent/40")}
            >
              <Icon className="size-4 text-foreground" aria-hidden />
              <span className="truncate font-medium text-foreground">{t(meta.label)}</span>
              {checked && <Selected />}
            </button>
          );
        })}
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
