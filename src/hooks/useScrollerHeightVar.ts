import { useCallback } from "react";

/**
 * Ref that publishes the element's height as the CSS variable `name`, kept up to date (ResizeObserver), on the main
 * area (`sidebar-inset`, else the page's scroll container). The chat's sticky bars use it so the scrollbar's track,
 * which lies outside the content, is painted like them (`styles/index.css`), and the Threads live header (beside the
 * content, in the same main area) is as tall as the chat header.
 */
export function useScrollerHeightVar(
  name: `--${string}`,
  enabled = true,
  hostSelector?: string,
): (el: HTMLElement | null) => (() => void) | undefined {
  return useCallback(
    (el: HTMLElement | null) => {
      if (!enabled) return undefined;
      const host = hostSelector
        ? el?.closest<HTMLElement>(hostSelector)
        : (el?.closest<HTMLElement>('[data-slot="sidebar-inset"]') ?? el?.closest<HTMLElement>('[data-surface="main"]'));
      if (!el || !host) return undefined;
      let last = -1;
      let raf: number | null = null;
      const observer = new ResizeObserver((entries) => {
        const block = entries[0]?.borderBoxSize?.[0]?.blockSize;
        const next = Math.round(block ?? el.offsetHeight);
        if (next === last) return;
        last = next;
        // Defer outside ResizeObserver: updating an inherited custom property on an ancestor synchronously can
        // trigger heavy style recalculation or layout loops in WebKitGTK.
        if (raf !== null) cancelAnimationFrame(raf);
        raf = requestAnimationFrame(() => {
          raf = null;
          host.style.setProperty(name, `${next}px`);
        });
      });
      // Border box: switching themes may only add or drop a border (the chat header's bottom line).
      observer.observe(el, { box: "border-box" });
      return () => {
        observer.disconnect();
        if (raf !== null) cancelAnimationFrame(raf);
        host.style.removeProperty(name);
      };
    },
    [name, enabled, hostSelector],
  );
}
