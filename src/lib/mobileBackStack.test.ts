import { describe, it } from "node:test";
import assert from "node:assert/strict";
import {
  type BackHistoryState,
  createMobileBackStack,
  DISMISSIBLE_OVERLAY_SELECTOR,
} from "./mobileBackStack.ts";

interface MockHistory {
  entries: (BackHistoryState | null)[];
  index: number;
  overlayOpen: boolean;
  dismissCount: number;
  pendingPops: (() => void)[];
  pushState: (data: BackHistoryState) => void;
  go: (delta: number) => void;
  flush: () => void;
}

function makeMock(onPop: (state: BackHistoryState | null) => void): MockHistory {
  const mock: MockHistory = {
    entries: [null],
    index: 0,
    overlayOpen: false,
    dismissCount: 0,
    pendingPops: [],
    pushState(data) {
      mock.entries = mock.entries.slice(0, mock.index + 1);
      mock.entries.push(data);
      mock.index = mock.entries.length - 1;
    },
    go(delta) {
      const nextIndex = Math.max(0, Math.min(mock.entries.length - 1, mock.index + delta));
      if (nextIndex === mock.index) return;
      mock.index = nextIndex;
      const state = mock.entries[mock.index] ?? null;
      mock.pendingPops.push(() => onPop(state));
    },
    flush() {
      while (mock.pendingPops.length > 0) {
        const fn = mock.pendingPops.shift()!;
        fn();
      }
    },
  };
  return mock;
}

describe("DISMISSIBLE_OVERLAY_SELECTOR", () => {
  it("does not match bare role=listbox (inline chip bars like AgentsGraphView)", () => {
    assert.equal(DISMISSIBLE_OVERLAY_SELECTOR.includes('role="listbox"'), false);
    assert.equal(DISMISSIBLE_OVERLAY_SELECTOR.includes('[role="dialog"]'), true);
    assert.equal(DISMISSIBLE_OVERLAY_SELECTOR.includes('[role="alertdialog"]'), true);
    assert.equal(DISMISSIBLE_OVERLAY_SELECTOR.includes('[role="menu"]'), true);
    assert.equal(DISMISSIBLE_OVERLAY_SELECTOR.includes("[data-radix-popper-content-wrapper]"), true);
  });
});

describe("createMobileBackStack", () => {
  it("steps back from Agents tab (depth 2) to Conversation (depth 1) and then tabs (depth 0)", () => {
    let uiDepth = 0;
    const stepBack = () => {
      uiDepth = Math.max(0, uiDepth - 1);
      stack.sync(uiDepth);
    };
    const mock = makeMock((state) => stack.handlePopState(state, stepBack));
    const stack = createMobileBackStack({
      pushState: mock.pushState,
      go: mock.go,
      hasOpenOverlay: () => mock.overlayOpen,
      dismissOverlay: () => {
        mock.dismissCount += 1;
        mock.overlayOpen = false;
      },
    });

    // Open chat -> depth 1
    uiDepth = 1;
    stack.sync(uiDepth);
    assert.equal(mock.index, 1);
    assert.equal(stack.depth(), 1);

    // Open Agents tab -> depth 2
    uiDepth = 2;
    stack.sync(uiDepth);
    assert.equal(mock.index, 2);
    assert.equal(stack.depth(), 2);

    // First back (app arrow or Android back) -> returns to Conversation (depth 1)
    stack.requestBack(stepBack);
    mock.flush();
    assert.equal(uiDepth, 1);
    assert.equal(mock.index, 1);
    assert.equal(stack.depth(), 1);

    // Second back -> leaves chat to tabs (depth 0)
    mock.go(-1); // simulate Android hardware/gesture back
    mock.flush();
    assert.equal(uiDepth, 0);
    assert.equal(mock.index, 0);
    assert.equal(stack.depth(), 0);
  });

  it("dismisses an open overlay before stepping back from Agents tab", () => {
    let uiDepth = 2;
    const stepBack = () => {
      uiDepth = Math.max(0, uiDepth - 1);
      stack.sync(uiDepth);
    };
    const mock = makeMock((state) => stack.handlePopState(state, stepBack));
    const stack = createMobileBackStack({
      pushState: mock.pushState,
      go: mock.go,
      hasOpenOverlay: () => mock.overlayOpen,
      dismissOverlay: () => {
        mock.dismissCount += 1;
        mock.overlayOpen = false;
      },
    });

    stack.sync(2);
    mock.overlayOpen = true;

    // First back dismisses overlay, stays on Agents tab
    mock.go(-1);
    mock.flush();
    assert.equal(mock.dismissCount, 1);
    assert.equal(uiDepth, 2);
    assert.equal(mock.index, 2);
    assert.equal(stack.depth(), 2);

    // Second back returns to Conversation
    mock.go(-1);
    mock.flush();
    assert.equal(uiDepth, 1);
    assert.equal(mock.index, 1);

    // Third back leaves chat
    mock.go(-1);
    mock.flush();
    assert.equal(uiDepth, 0);
    assert.equal(mock.index, 0);
  });

  it("cleans up synthetic entry when manually toggling Agents -> Conversation without triggering stepBack", () => {
    let stepCalls = 0;
    let uiDepth = 0;
    const stepBack = () => {
      stepCalls += 1;
      uiDepth = Math.max(0, uiDepth - 1);
      stack.sync(uiDepth);
    };
    const mock = makeMock((state) => stack.handlePopState(state, stepBack));
    const stack = createMobileBackStack({
      pushState: mock.pushState,
      go: mock.go,
      hasOpenOverlay: () => mock.overlayOpen,
      dismissOverlay: () => {
        mock.overlayOpen = false;
      },
    });

    uiDepth = 1;
    stack.sync(1);
    uiDepth = 2;
    stack.sync(2);
    // Manual tap back to Conversation tab
    uiDepth = 1;
    stack.sync(1);
    mock.flush();

    assert.equal(stepCalls, 0);
    assert.equal(mock.index, 1);
    assert.equal(stack.depth(), 1);

    // Next back leaves the chat cleanly
    stack.requestBack(stepBack);
    mock.flush();
    assert.equal(stepCalls, 1);
    assert.equal(uiDepth, 0);
    assert.equal(mock.index, 0);
  });

  it("handles rapid manual Agents -> Conversation followed immediately by Back before async popstate fires", () => {
    let uiDepth = 1;
    const stepBack = () => {
      uiDepth = Math.max(0, uiDepth - 1);
      stack.sync(uiDepth);
    };
    const mock = makeMock((state) => stack.handlePopState(state, stepBack));
    const stack = createMobileBackStack({
      pushState: mock.pushState,
      go: mock.go,
      hasOpenOverlay: () => false,
      dismissOverlay: () => undefined,
    });

    stack.sync(1);
    uiDepth = 2;
    stack.sync(2);

    // Manual toggle back to Conversation (queues go(-1)), then user immediately taps Back (queues another go(-1))
    uiDepth = 1;
    stack.sync(1);
    stack.requestBack(stepBack);
    mock.flush();

    assert.equal(uiDepth, 0);
    assert.equal(mock.index, 0);
    assert.equal(stack.depth(), 0);
  });

  it("pops both synthetic entries on programmatic close from depth 2 (e.g. chat deleted)", () => {
    let stepCalls = 0;
    const stepBack = () => {
      stepCalls += 1;
    };
    const mock = makeMock((state) => stack.handlePopState(state, stepBack));
    const stack = createMobileBackStack({
      pushState: mock.pushState,
      go: mock.go,
      hasOpenOverlay: () => false,
      dismissOverlay: () => undefined,
    });

    stack.sync(1);
    stack.sync(2);
    // Chat deleted programmatically -> back to depth 0
    stack.sync(0);
    mock.flush();

    assert.equal(stepCalls, 0);
    assert.equal(mock.index, 0);
    assert.equal(stack.depth(), 0);
  });

  it("falls back to direct stepBack if requestBack is called with empty history", () => {
    let stepped = false;
    const mock = makeMock(() => undefined);
    const stack = createMobileBackStack({
      pushState: mock.pushState,
      go: mock.go,
      hasOpenOverlay: () => false,
      dismissOverlay: () => undefined,
    });

    stack.requestBack(() => {
      stepped = true;
    });
    assert.equal(stepped, true);
  });

  it("re-syncs depth cleanly if browser skipped an entry during back navigation", () => {
    let uiDepth = 2;
    const stepBack = () => {
      uiDepth = Math.max(0, uiDepth - 1);
      stack.sync(uiDepth);
    };
    const mock = makeMock((state) => stack.handlePopState(state, stepBack));
    const stack = createMobileBackStack({
      pushState: mock.pushState,
      go: mock.go,
      hasOpenOverlay: () => false,
      dismissOverlay: () => undefined,
    });

    stack.sync(2);
    // Simulate WebView skipping entry 1 straight to base entry 0
    mock.go(-2);
    mock.flush();

    assert.equal(uiDepth, 1);
    assert.equal(mock.index, 1);
    assert.equal(stack.depth(), 1);
  });
});
