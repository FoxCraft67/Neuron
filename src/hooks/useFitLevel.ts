import { type RefCallback, useCallback } from "react";

/** 5: menu arrows hidden, remaining texts cut with an ellipsis. 6: even the icons don't fit, the row scrolls sideways. */
const MAX_LEVEL = 6;

/**
 * Keeps a `flex-nowrap` row on one line: writes the reduction levels it needs in `data-fit` ("1 2 3"), and its
 * children hide their text level by level with `in-[[data-fit~='N']]:hidden` (5 = `in-[[data-fit~='5']]:shrink`).
 * The row's own width must not depend on its content (`min-w-0 flex-1`), and its children must not shrink before
 * level 5. Written straight to the DOM, before paint: no render, no flicker.
 */
export function useFitLevel(): RefCallback<HTMLElement> {
  return useCallback((el: HTMLElement | null) => {
    if (!el) return undefined;
    let disposed = false;
    const fit = () => {
      // Hidden view (chat kept mounted under another tab): measured when it is shown again.
      if (disposed || el.clientWidth === 0) return;
      let levels = "";
      el.dataset.fit = levels;
      for (let level = 1; level <= MAX_LEVEL && el.scrollWidth > el.clientWidth; level += 1) {
        levels = levels ? `${levels} ${level}` : `${level}`;
        el.dataset.fit = levels;
      }
    };
    fit();
    const resize = new ResizeObserver(fit);
    resize.observe(el);
    // Texts and children only: attributes (`data-fit` included) never trigger a new measure.
    const mutations = new MutationObserver(fit);
    mutations.observe(el, { childList: true, characterData: true, subtree: true });
    void document.fonts.ready.then(fit);
    return () => {
      disposed = true;
      resize.disconnect();
      mutations.disconnect();
    };
  }, []);
}
