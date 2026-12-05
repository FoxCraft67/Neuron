import { useRef, type KeyboardEvent } from "react";
import { cn } from "cn";
import { Check } from "lucide-react";
import type { Theme } from "@/bindings/Theme";
import { t, type MessageKey } from "@/i18n";
import { THEMES } from "@/stores/theme";

const LABELS: Record<Theme, MessageKey> = {
  default: "settings.themeDefault",
  glass: "settings.themeGlass",
};

interface ThemePickerProps {
  value: Theme;
  onChange: (theme: Theme) => void;
  /** Phone: larger touch targets. */
  touch?: boolean;
  className?: string;
}

/** One tile per theme with a miniature of the app (sidebar + two cards), as a radio group. */
export function ThemePicker({ value, onChange, touch = false, className }: ThemePickerProps) {
  const refs = useRef<Array<HTMLButtonElement | null>>([]);

  const onKeyDown = (index: number, e: KeyboardEvent<HTMLButtonElement>) => {
    const step = e.key === "ArrowRight" || e.key === "ArrowDown" ? 1 : e.key === "ArrowLeft" || e.key === "ArrowUp" ? -1 : 0;
    if (step === 0) return;
    e.preventDefault();
    const next = (index + step + THEMES.length) % THEMES.length;
    const theme = THEMES[next];
    if (!theme) return;
    refs.current[next]?.focus();
    onChange(theme);
  };

  return (
    <div role="radiogroup" aria-label={t("settings.theme")} className={cn("grid grid-cols-2 gap-3", className)}>
      {THEMES.map((theme, index) => {
        const checked = theme === value;
        return (
          <button
            key={theme}
            ref={(el) => {
              refs.current[index] = el;
            }}
            type="button"
            role="radio"
            aria-checked={checked}
            tabIndex={checked ? 0 : -1}
            onClick={() => onChange(theme)}
            onKeyDown={(e) => onKeyDown(index, e)}
            className={cn(
              "group flex min-w-0 cursor-pointer flex-col gap-2 rounded-xl border p-2 text-left transition-colors duration-150 outline-none focus-visible:ring-3 focus-visible:ring-ring/50",
              checked ? "border-ring bg-accent/60" : "hover:bg-accent/40",
            )}
          >
            <span className={cn("theme-preview", `theme-preview-${theme}`, touch ? "h-24" : "h-20")} aria-hidden>
              <span className="theme-preview-panel theme-preview-sidebar" />
              <span className="theme-preview-panel theme-preview-card" />
              <span className="theme-preview-panel theme-preview-card theme-preview-card-2" />
            </span>
            <span className={cn("flex items-center justify-between gap-2 px-0.5", touch ? "min-h-8 text-sm" : "text-xs")}>
              <span className={cn("truncate font-medium", checked ? "text-foreground" : "text-muted-foreground")}>
                {t(LABELS[theme])}
              </span>
              {checked && <Check className="size-3.5 shrink-0 text-foreground" aria-hidden />}
            </span>
          </button>
        );
      })}
    </div>
  );
}
