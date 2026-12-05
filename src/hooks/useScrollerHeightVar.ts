import { useCallback } from "react";

/**
 * Ref that publishes the element's height as the CSS variable `name`, kept up to date (ResizeObserver), on the main
 * area (`sidebar-inset`, else the page's scroll container). The chat's sticky bars use it so the scrollbar's track,
 * which lies outside the content, is painted like them (`styles/index.css`), and the Threads live header (beside the
 * content, in the same main area) is as tall as the chat header.
 */
export function useScrollerHeightVar(name: `--${string}`): (el: HTMLElement | null) => (() => void) | undefined {
  return useCallback(
    (el: HTMLElement | null) => {
      const host =
        el?.closest<HTMLElement>('[data-slot="sidebar-inset"]') ?? el?.closest<HTMLElement>('[data-surface="main"]');
      if (!el || !host) return undefined;
      const observer = new ResizeObserver(() => host.style.setProperty(name, `${el.offsetHeight}px`));
      // Border box: switching themes may only add or drop a border (the chat header's bottom line).
      observer.observe(el, { box: "border-box" });
      return () => {
        observer.disconnect();
        host.style.removeProperty(name);
      };
    },
    [name],
  );
}
