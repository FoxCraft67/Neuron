import { useCallback, useEffect, useLayoutEffect, useRef, useState } from "react";
import { IS_LINUX } from "@/lib/platform";

const BOTTOM_THRESHOLD_PX = 120;

function isNearBottom(el: HTMLElement): boolean {
  return el.scrollHeight - el.scrollTop - el.clientHeight < BOTTOM_THRESHOLD_PX;
}

export interface StickToBottom {
  showPill: boolean;
  scrollToBottom: (smooth?: boolean) => void;
}

/**
 * Keeps a scroll container pinned to the bottom while content grows,
 * pausing auto-scroll when the user scrolls up and exposing a "new messages" pill trigger.
 *
 * `hidden`: the content stays mounted but another view uses the scroll container. Its scrolling is then ignored, and
 * the content comes back where it was left (or at the bottom when it was followed) before the first paint.
 */
export function useStickToBottom(
  root: HTMLElement | null,
  content: HTMLElement | null,
  hidden = false,
): StickToBottom {
  const [showPill, setShowPill] = useState(false);
  const atBottomRef = useRef(true);
  const rafRef = useRef<number | null>(null);
  const hiddenRef = useRef(hidden);
  /** Last scroll position of the content itself. */
  const topRef = useRef(0);

  useLayoutEffect(() => {
    if (!root || hiddenRef.current === hidden) return;
    hiddenRef.current = hidden;
    root.scrollTop = hidden ? 0 : atBottomRef.current ? root.scrollHeight : topRef.current;
  }, [root, hidden]);

  useEffect(() => {
    if (!root) return;

    // Only an UPWARD scroll can unstick: content growth and our own (smooth) scroll-to-bottom move
    // scrollTop down or not at all, so their intermediate scroll events never pause auto-follow.
    let lastTop = root.scrollTop;
    const onScroll = () => {
      if (hiddenRef.current) return;
      const top = root.scrollTop;
      topRef.current = top;
      const movedUp = top < lastTop - 1;
      lastTop = top;
      if (isNearBottom(root)) {
        atBottomRef.current = true;
        setShowPill(false);
      } else if (movedUp) {
        atBottomRef.current = false;
      }
    };

    root.addEventListener("scroll", onScroll, { passive: true });

    let observer: ResizeObserver | null = null;
    if (content) {
      let prevHeight = content.getBoundingClientRect().height;
      observer = new ResizeObserver((entries) => {
        // Not a change of the conversation: keep the last real height to compare with on return.
        if (hiddenRef.current) return;
        const nextHeight = entries[0]?.contentRect.height ?? content.getBoundingClientRect().height;
        const grew = nextHeight > prevHeight;
        prevHeight = nextHeight;

        if (root.dataset.timelinePrepending === "1") return;
        if (!atBottomRef.current && !grew) return;

        if (rafRef.current !== null) cancelAnimationFrame(rafRef.current);
        rafRef.current = requestAnimationFrame(() => {
          rafRef.current = null;
          if (hiddenRef.current) return;
          if (atBottomRef.current) {
            root.scrollTop = root.scrollHeight;
          } else if (grew && !isNearBottom(root)) {
            setShowPill(true);
          }
        });
      });
      observer.observe(content);
    }

    return () => {
      root.removeEventListener("scroll", onScroll);
      observer?.disconnect();
      if (rafRef.current !== null) {
        cancelAnimationFrame(rafRef.current);
        rafRef.current = null;
      }
    };
  }, [root, content]);

  const scrollToBottom = useCallback(
    (smooth = false) => {
      if (!root) return;
      atBottomRef.current = true;
      setShowPill(false);
      if (rafRef.current !== null) cancelAnimationFrame(rafRef.current);
      rafRef.current = requestAnimationFrame(() => {
        rafRef.current = null;
        if (hiddenRef.current) return; // done on return
        root.scrollTo({
          top: root.scrollHeight,
          // WebKitGTK's smooth scroll fights the follow-on-growth above while the answer arrives: jump on Linux.
          behavior: smooth && !IS_LINUX ? "smooth" : "auto",
        });
      });
    },
    [root],
  );

  return { showPill, scrollToBottom };
}
