import { useCallback } from "react";

/**
 * Ref that publishes the element's height on the page's scroll container (`[data-surface="main"]`) as the CSS
 * variable `name`, kept up to date (ResizeObserver). The chat's sticky bars use it so the scrollbar's track, which
 * lies outside the content, can be painted like them (`styles/index.css`).
 */
export function useScrollerHeightVar(name: `--${string}`): (el: HTMLElement | null) => (() => void) | undefined {
  return useCallback(
    (el: HTMLElement | null) => {
      const scroller = el?.closest<HTMLElement>('[data-surface="main"]');
      if (!el || !scroller) return undefined;
      const observer = new ResizeObserver(() => scroller.style.setProperty(name, `${el.offsetHeight}px`));
      // Border box: switching themes may only add or drop a border (the chat header's bottom line).
      observer.observe(el, { box: "border-box" });
      return () => {
        observer.disconnect();
        scroller.style.removeProperty(name);
      };
    },
    [name],
  );
}
