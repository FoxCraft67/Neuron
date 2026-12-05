/**
 * Interface theme: `data-theme` on <html> (styles at the end of `styles/index.css`), same layout for every theme.
 *
 * - Desktop: the setting `appearance.theme` is the source of truth; the backend paints the main window's native
 *   backdrop (Acrylic on Windows 11, `desktop.rs`) and `windowBackdrop()` says whether the page must stay transparent.
 * - Phone: stored on the device only (localStorage).
 * The last theme used is cached so the next start paints it before the settings answer (no flash).
 */
import { create } from "zustand";
import type { Theme } from "@/bindings/Theme";
import { ipc } from "@/lib/ipc";

const THEME_KEY = "neuron.theme";
const BACKDROP_KEY = "neuron.backdrop";

/** Every theme, in the order of the picker. */
export const THEMES: readonly Theme[] = ["default", "glass"];

function isTheme(value: unknown): value is Theme {
  return value === "default" || value === "glass";
}

function read(key: string): string | null {
  try {
    return localStorage.getItem(key);
  } catch {
    return null;
  }
}

function write(key: string, value: string): void {
  try {
    localStorage.setItem(key, value);
  } catch {
    // not cached: the setting still applies once read
  }
}

interface ThemeState {
  theme: Theme;
  /** The window shows the OS blur behind a transparent page (desktop, « Verre » on Windows 11). */
  nativeBackdrop: boolean;
}

export const useTheme = create<ThemeState>(() => {
  const cached = read(THEME_KEY);
  return { theme: isTheme(cached) ? cached : "default", nativeBackdrop: read(BACKDROP_KEY) === "native" };
});

/** Paints the theme on the document and remembers it for the next start. */
export function applyTheme(theme: Theme, nativeBackdrop = false): void {
  const root = document.documentElement;
  root.dataset.theme = theme;
  if (nativeBackdrop) root.dataset.backdrop = "native";
  else delete root.dataset.backdrop;
  write(THEME_KEY, theme);
  write(BACKDROP_KEY, nativeBackdrop ? "native" : "none");
  useTheme.setState({ theme, nativeBackdrop });
}

/** Startup, before the first render: the last theme used. */
export function applyCachedTheme(): void {
  const { theme, nativeBackdrop } = useTheme.getState();
  applyTheme(theme, nativeBackdrop);
}

/** Desktop main window: the theme of the settings, once the backend has applied (or not) the native backdrop. */
export async function syncDesktopTheme(theme: Theme): Promise<void> {
  const native = theme === "default" ? false : await ipc.windowBackdrop().catch(() => false);
  applyTheme(theme, native);
}
