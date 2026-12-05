/**
 * Interface theme: `data-theme` on <html> (styles at the end of `styles/index.css`), same layout for every theme.
 *
 * « Verre liquide »: clear glass panes over
 * - what is behind the window, blurred by Windows 11 (`data-backdrop="native"`, Acrylic set by `desktop.rs`);
 * - or the user's image (`data-wallpaper`, `--glass-wallpaper`), which the panes refract (SVG filter `#neuron-liquid`
 *   in `backdrop-filter`, Chromium: WebView2 / Android);
 * - otherwise (Windows 10, Linux, phone) painted color lights.
 *
 * Desktop: the settings (`appearance`) are the source of truth; `windowBackdrop()` says whether the native backdrop is
 * on. Phone: stored on the device (localStorage). The last look is cached so the next start paints it at once.
 */
import { create } from "zustand";
import type { AppearanceSettings } from "@/bindings/AppearanceSettings";
import type { Theme } from "@/bindings/Theme";
import { assetUrl, ipc } from "@/lib/ipc";

const LOOK_KEY = "neuron.look";

/** Every theme, in the order of the picker. */
export const THEMES: readonly Theme[] = ["default", "glass"];

export interface Look {
  theme: Theme;
  /** Path of the user's image, shown instead of the window's backdrop. */
  wallpaper: string | null;
  /** The window shows what is behind it, blurred by Windows, behind a transparent page. */
  nativeBackdrop: boolean;
}

const DEFAULT_LOOK: Look = { theme: "default", wallpaper: null, nativeBackdrop: false };

function isTheme(value: unknown): value is Theme {
  return value === "default" || value === "glass";
}

function cachedLook(): Look {
  try {
    const raw: unknown = JSON.parse(localStorage.getItem(LOOK_KEY) ?? "null");
    if (raw === null || typeof raw !== "object") return DEFAULT_LOOK;
    const r = raw as Record<string, unknown>; // parsed JSON: every field is checked below
    return {
      theme: isTheme(r.theme) ? r.theme : DEFAULT_LOOK.theme,
      wallpaper: typeof r.wallpaper === "string" ? r.wallpaper : null,
      nativeBackdrop: r.nativeBackdrop === true,
    };
  } catch {
    return DEFAULT_LOOK;
  }
}

export const useTheme = create<Look>(() => cachedLook());

/**
 * Refraction of the glass panes: a smooth noise field displaces what is behind them (the « liquid » warp), applied
 * through `backdrop-filter: url(#neuron-liquid)`. Injected once, only when the glass theme is used.
 */
function ensureLiquidFilter(): void {
  if (document.getElementById("neuron-liquid-defs")) return;
  const ns = "http://www.w3.org/2000/svg";
  const svg = document.createElementNS(ns, "svg");
  svg.id = "neuron-liquid-defs";
  svg.setAttribute("aria-hidden", "true");
  svg.setAttribute("width", "0");
  svg.setAttribute("height", "0");
  svg.style.position = "absolute";
  svg.style.pointerEvents = "none";
  svg.innerHTML = `
    <filter id="neuron-liquid" x="0%" y="0%" width="100%" height="100%" color-interpolation-filters="sRGB">
      <feTurbulence type="fractalNoise" baseFrequency="0.0045 0.009" numOctaves="2" seed="7" result="noise" />
      <feGaussianBlur in="noise" stdDeviation="2.5" result="field" />
      <feDisplacementMap in="SourceGraphic" in2="field" scale="46" xChannelSelector="R" yChannelSelector="G" />
    </filter>`;
  document.body.appendChild(svg);
}

/** Paints the look on the document and remembers it for the next start. */
export function applyLook(look: Look): void {
  const root = document.documentElement;
  root.dataset.theme = look.theme;
  const glass = look.theme === "glass";
  if (glass && look.nativeBackdrop) root.dataset.backdrop = "native";
  else delete root.dataset.backdrop;
  if (glass && look.wallpaper) {
    root.dataset.wallpaper = "image";
    root.style.setProperty("--glass-wallpaper", `url("${assetUrl(look.wallpaper)}")`);
  } else {
    delete root.dataset.wallpaper;
    root.style.removeProperty("--glass-wallpaper");
  }
  if (glass) ensureLiquidFilter();
  try {
    localStorage.setItem(LOOK_KEY, JSON.stringify(look));
  } catch {
    // not cached: the setting still applies once read
  }
  useTheme.setState(look);
}

/** Startup, before the first render: the last look used. */
export function applyCachedLook(): void {
  applyLook(useTheme.getState());
}

/** Phone: change the theme (kept on the device). */
export function setLocalTheme(theme: Theme): void {
  applyLook({ theme, wallpaper: null, nativeBackdrop: false });
}

/** Desktop main window: the look of the settings, once the backend has applied (or not) the native backdrop. */
export async function syncDesktopLook(appearance: AppearanceSettings): Promise<void> {
  const image = appearance.useWallpaper ? appearance.wallpaper : null;
  const native =
    appearance.theme === "glass" && !image ? await ipc.windowBackdrop().then((b) => b.active).catch(() => false) : false;
  applyLook({ theme: appearance.theme, wallpaper: image, nativeBackdrop: native });
}
