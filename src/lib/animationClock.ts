/** Endless status animations (styles/index.css, chat.css), all stepped on the same 100 ms tick. */
const CLOCKED = new Set([
  "status-ping",
  "status-pulse",
  "chat-pulse",
  "chat-dot-bounce",
  "chat-breathe",
  "chat-halo",
  "chat-text-paint",
  "chat-dot-paint",
]);

function align(animations: Animation[]): void {
  // Paused while the window is hidden: setting a start time would play them.
  if (document.documentElement.dataset.hidden !== undefined) return;
  for (const animation of animations) {
    if (animation instanceof CSSAnimation && CLOCKED.has(animation.animationName) && animation.startTime !== 0) {
      animation.startTime = 0;
    }
  }
}

/** After a pause (`html[data-hidden]` removed): back on the shared clock. */
export function realignStatusAnimations(): void {
  align(document.getAnimations());
}

/**
 * Puts every endless status animation on one shared clock, whenever its element appeared: they then change in the
 * same frames (10 per second at most) instead of each adding its own.
 */
export function syncStatusAnimations(): void {
  document.addEventListener("animationstart", (e) => {
    if (CLOCKED.has(e.animationName) && e.target instanceof Element) align(e.target.getAnimations({ subtree: true }));
  });
}
